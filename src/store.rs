use std::{
    error::Error,
    io,
    path::Path,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::Context;
use pigwatch::{RecordedUpdate, Update};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use serde::Serialize;

#[derive(Clone)]
pub(crate) struct Store(Arc<Mutex<Connection>>);

#[derive(Serialize)]
pub(crate) struct Run {
    id: String,
    name: String,
    updated_at: i64,
    agents: i64,
    running: i64,
    completed: i64,
    failed: i64,
}

#[derive(Serialize)]
struct Agent {
    id: String,
    name: String,
    parent_agent_id: Option<String>,
    latest: RecordedUpdate,
}

#[derive(Serialize)]
pub(crate) struct RunDetail {
    pub(crate) run: Run,
    agents: Vec<Agent>,
    updates: Vec<RecordedUpdate>,
}

#[derive(Debug)]
pub(crate) enum WriteError {
    Invalid(&'static str),
    Storage(anyhow::Error),
}

impl From<rusqlite::Error> for WriteError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error.into())
    }
}

const RUNS_QUERY: &str = "
    SELECT r.id, r.name, r.updated_at, COUNT(a.id),
           COUNT(CASE WHEN u.status = 'running' THEN 1 END),
           COUNT(CASE WHEN u.status = 'completed' THEN 1 END),
           COUNT(CASE WHEN u.status = 'failed' THEN 1 END)
    FROM runs r
    JOIN agents a ON a.run_id = r.id
    JOIN updates u ON u.id = a.latest_update_id";

impl Store {
    pub(crate) fn open(path: &Path) -> anyhow::Result<Self> {
        let connection =
            Connection::open(path).with_context(|| format!("could not open {}", path.display()))?;
        connection.execute_batch(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE IF NOT EXISTS runs (
                 id TEXT PRIMARY KEY,
                 name TEXT NOT NULL,
                 updated_at INTEGER NOT NULL,
                 last_update_id INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS updates (
                 id INTEGER PRIMARY KEY,
                 run_id TEXT NOT NULL REFERENCES runs(id),
                 agent_id TEXT NOT NULL,
                 status TEXT NOT NULL,
                 message TEXT NOT NULL,
                 progress INTEGER,
                 received_at INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS updates_by_run ON updates (run_id, id DESC);
             CREATE TABLE IF NOT EXISTS agents (
                 run_id TEXT NOT NULL REFERENCES runs(id),
                 id TEXT NOT NULL,
                 name TEXT NOT NULL,
                 parent_agent_id TEXT,
                 latest_update_id INTEGER NOT NULL REFERENCES updates(id),
                 PRIMARY KEY (run_id, id)
             );",
        )?;
        Ok(Self(Arc::new(Mutex::new(connection))))
    }

    pub(crate) fn record(&self, update: Update) -> Result<RecordedUpdate, WriteError> {
        validate(&update).map_err(WriteError::Invalid)?;
        let mut connection = self.0.lock().map_err(|_| poisoned())?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let received_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| WriteError::Storage(error.into()))?
            .as_millis() as i64;

        if let Some(parent) = &update.parent_agent_id {
            let creates_cycle: bool = transaction.query_row(
                "WITH RECURSIVE ancestors(id) AS (
                     VALUES (?3)
                     UNION
                     SELECT a.parent_agent_id FROM agents a JOIN ancestors p ON a.id = p.id
                     WHERE a.run_id = ?1 AND a.parent_agent_id IS NOT NULL
                 )
                 SELECT EXISTS(SELECT 1 FROM ancestors WHERE id = ?2)",
                params![update.run_id, update.agent_id, parent],
                |row| row.get(0),
            )?;
            if creates_cycle {
                return Err(WriteError::Invalid(
                    "parent_agent_id would create an agent cycle",
                ));
            }
        }

        transaction.execute(
            "INSERT INTO runs (id, name, updated_at, last_update_id)
             VALUES (?1, COALESCE(?2, ?1), ?3, 0)
             ON CONFLICT(id) DO UPDATE SET name = COALESCE(?2, runs.name), updated_at = ?3",
            params![update.run_id, update.run_name, received_at],
        )?;
        let id: i64 = transaction.query_row(
            "INSERT INTO updates (run_id, agent_id, status, message, progress, received_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) RETURNING id",
            params![
                update.run_id,
                update.agent_id,
                update.status.as_str(),
                update.message,
                update.progress,
                received_at
            ],
            |row| row.get(0),
        )?;
        transaction.execute(
            "INSERT INTO agents (run_id, id, name, parent_agent_id, latest_update_id)
             VALUES (?1, ?2, COALESCE(?3, ?2), ?4, ?5)
             ON CONFLICT(run_id, id) DO UPDATE SET name = COALESCE(?3, agents.name),
                 parent_agent_id = COALESCE(?4, agents.parent_agent_id), latest_update_id = ?5",
            params![
                update.run_id,
                update.agent_id,
                update.agent_name,
                update.parent_agent_id,
                id
            ],
        )?;
        transaction.execute(
            "UPDATE runs SET last_update_id = ?2 WHERE id = ?1",
            params![update.run_id, id],
        )?;
        transaction.commit()?;

        Ok(RecordedUpdate {
            id,
            received_at,
            run_id: update.run_id,
            agent_id: update.agent_id,
            status: update.status,
            message: update.message,
            progress: update.progress,
        })
    }

    pub(crate) fn runs(&self) -> anyhow::Result<Vec<Run>> {
        let connection = self.0.lock().map_err(|_| poisoned())?;
        let sql = format!("{RUNS_QUERY} GROUP BY r.id ORDER BY r.last_update_id DESC");
        let mut statement = connection.prepare(&sql)?;
        Ok(statement
            .query_map([], read_run)?
            .collect::<Result<_, _>>()?)
    }

    pub(crate) fn detail(&self, id: &str) -> anyhow::Result<Option<RunDetail>> {
        let mut connection = self.0.lock().map_err(|_| poisoned())?;
        let transaction = connection.transaction()?;
        let sql = format!("{RUNS_QUERY} WHERE r.id = ?1 GROUP BY r.id");
        let Some(run) = transaction.query_row(&sql, [id], read_run).optional()? else {
            return Ok(None);
        };
        let mut agent_query = transaction.prepare(
            "SELECT u.id, u.run_id, u.agent_id, u.status, u.message, u.progress, u.received_at,
                    a.name, a.parent_agent_id
             FROM agents a JOIN updates u ON u.id = a.latest_update_id
             WHERE a.run_id = ?1 ORDER BY a.name COLLATE NOCASE, a.id",
        )?;
        let agents = agent_query
            .query_map([id], |row| {
                Ok(Agent {
                    id: row.get(2)?,
                    name: row.get(7)?,
                    parent_agent_id: row.get(8)?,
                    latest: read_update(row)?,
                })
            })?
            .collect::<Result<_, _>>()?;

        let mut updates_query = transaction.prepare(
            "SELECT id, run_id, agent_id, status, message, progress, received_at
             FROM updates WHERE run_id = ?1 ORDER BY id DESC LIMIT 100",
        )?;
        let updates = updates_query
            .query_map([id], read_update)?
            .collect::<Result<_, _>>()?;
        Ok(Some(RunDetail {
            run,
            agents,
            updates,
        }))
    }
}

fn read_run(row: &Row<'_>) -> rusqlite::Result<Run> {
    Ok(Run {
        id: row.get(0)?,
        name: row.get(1)?,
        updated_at: row.get(2)?,
        agents: row.get(3)?,
        running: row.get(4)?,
        completed: row.get(5)?,
        failed: row.get(6)?,
    })
}

fn read_update(row: &Row<'_>) -> rusqlite::Result<RecordedUpdate> {
    let status: String = row.get(3)?;
    let status = status.parse().map_err(|error: &'static str| {
        rusqlite::Error::FromSqlConversionFailure(
            3,
            rusqlite::types::Type::Text,
            Box::<dyn Error + Send + Sync>::from(error),
        )
    })?;
    Ok(RecordedUpdate {
        id: row.get(0)?,
        run_id: row.get(1)?,
        agent_id: row.get(2)?,
        status,
        message: row.get(4)?,
        progress: row.get(5)?,
        received_at: row.get(6)?,
    })
}

fn poisoned() -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(io::Error::other("database lock poisoned")))
}

fn validate(update: &Update) -> Result<(), &'static str> {
    let valid_id = |id: &str| {
        !id.is_empty()
            && id.len() <= 80
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
            && id != "."
            && id != ".."
    };
    let valid_name = |name: &String| !name.trim().is_empty() && name.chars().count() <= 120;
    if !valid_id(&update.run_id)
        || !valid_id(&update.agent_id)
        || update
            .parent_agent_id
            .as_deref()
            .is_some_and(|id| !valid_id(id))
    {
        return Err("IDs must be 1–80 ASCII letters, numbers, dots, dashes, or underscores");
    }
    if update
        .run_name
        .as_ref()
        .is_some_and(|name| !valid_name(name))
        || update
            .agent_name
            .as_ref()
            .is_some_and(|name| !valid_name(name))
    {
        return Err("names must contain 1–120 characters");
    }
    if update.message.trim().is_empty() || update.message.chars().count() > 4000 {
        return Err("message must contain 1–4000 characters");
    }
    if update.progress.is_some_and(|progress| progress > 100) {
        return Err("progress must be between 0 and 100");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pigwatch::Status;

    #[test]
    fn late_parents_resolve_without_accepting_cycles() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let mut child = Update::new("run", "child", Status::Running, "Started work");
        child.agent_name = Some("Child agent".into());
        child.parent_agent_id = Some("parent".into());
        store.record(child).unwrap();

        let mut parent = Update::new("run", "parent", Status::Running, "Started coordinating");
        parent.parent_agent_id = Some("child".into());
        assert!(matches!(
            store.record(parent.clone()),
            Err(WriteError::Invalid(_))
        ));

        parent.parent_agent_id = None;
        store.record(parent).unwrap();
        store
            .record(Update::new("run", "child", Status::Completed, "Finished"))
            .unwrap();

        let detail = store.detail("run").unwrap().unwrap();
        assert_eq!(detail.run.agents, 2);
        assert_eq!(detail.run.running, 1);
        assert_eq!(detail.run.completed, 1);
        assert_eq!(detail.updates.len(), 3);
        assert_eq!(detail.agents[0].name, "Child agent");
        assert_eq!(detail.agents[0].parent_agent_id.as_deref(), Some("parent"));
        assert_eq!(detail.agents[0].latest.status, Status::Completed);
    }
}
