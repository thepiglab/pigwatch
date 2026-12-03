use std::{
    error::Error,
    io,
    path::Path,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::Context;
use pigwatch::{Project, ProjectInput, ProjectRef, RecordedUpdate, Update};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use serde::Serialize;

#[derive(Clone)]
pub(crate) struct Store(pub(crate) Arc<Mutex<Connection>>);

#[derive(Serialize)]
pub(crate) struct Run {
    id: String,
    name: String,
    project_id: Option<String>,
    project_name: Option<String>,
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
    model: Option<String>,
    reasoning: Option<String>,
    tool: Option<String>,
    thread: Option<String>,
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
           COUNT(CASE WHEN u.status = 'failed' THEN 1 END),
           r.project_id, p.name
    FROM runs r
    JOIN agents a ON a.run_id = r.id
    JOIN updates u ON u.id = a.latest_update_id
    LEFT JOIN projects p ON p.id = r.project_id";

const PROJECTS_QUERY: &str = "
    SELECT p.id, p.name, p.description, p.guide_path, COUNT(r.id)
    FROM projects p LEFT JOIN runs r ON r.project_id = p.id";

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
             );
             CREATE TABLE IF NOT EXISTS projects (
                 id TEXT PRIMARY KEY,
                 name TEXT NOT NULL,
                 description TEXT NOT NULL DEFAULT '',
                 guide_path TEXT,
                 created_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS board_identities (
                 handle TEXT PRIMARY KEY,
                 run_id TEXT,
                 agent_id TEXT,
                 model TEXT,
                 reasoning TEXT,
                 tool TEXT,
                 thread TEXT,
                 joined_at INTEGER NOT NULL
             );
             CREATE UNIQUE INDEX IF NOT EXISTS board_identity_by_agent
                 ON board_identities (run_id, agent_id) WHERE run_id IS NOT NULL;
             CREATE TABLE IF NOT EXISTS board_messages (
                 id INTEGER PRIMARY KEY,
                 channel TEXT NOT NULL,
                 author TEXT NOT NULL REFERENCES board_identities(handle),
                 body TEXT NOT NULL,
                 reply_to INTEGER REFERENCES board_messages(id),
                 created_at INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS board_messages_by_channel
                 ON board_messages (channel, id);",
        )?;
        // Columns added after the first release; older databases gain them in place.
        for (table, column) in [
            ("runs", "project_id"),
            ("agents", "model"),
            ("agents", "reasoning"),
            ("agents", "tool"),
            ("agents", "thread"),
        ] {
            let exists: bool = connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)",
                params![table, column],
                |row| row.get(0),
            )?;
            if !exists {
                connection.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} TEXT"))?;
            }
        }
        connection.execute_batch(
            "CREATE INDEX IF NOT EXISTS runs_by_project ON runs (project_id)",
        )?;
        Ok(Self(Arc::new(Mutex::new(connection))))
    }

    pub(crate) fn record(&self, update: Update) -> Result<RecordedUpdate, WriteError> {
        validate(&update).map_err(WriteError::Invalid)?;
        let mut connection = self.0.lock().map_err(|_| poisoned())?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let received_at = now()?;

        if let Some(project) = &update.project_id {
            let known: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
                [project],
                |row| row.get(0),
            )?;
            if !known {
                return Err(WriteError::Invalid(
                    "unknown project_id; GET /api/projects lists the registered projects",
                ));
            }
            let current: Option<String> = transaction
                .query_row(
                    "SELECT project_id FROM runs WHERE id = ?1",
                    [&update.run_id],
                    |row| row.get(0),
                )
                .optional()?
                .flatten();
            if current.is_some_and(|current| &current != project) {
                return Err(WriteError::Invalid(
                    "this run already belongs to a different project",
                ));
            }
        }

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
            "INSERT INTO runs (id, name, updated_at, last_update_id, project_id)
             VALUES (?1, COALESCE(?2, ?1), ?3, 0, ?4)
             ON CONFLICT(id) DO UPDATE SET name = COALESCE(?2, runs.name), updated_at = ?3,
                 project_id = COALESCE(runs.project_id, ?4)",
            params![update.run_id, update.run_name, received_at, update.project_id],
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
            "INSERT INTO agents (run_id, id, name, parent_agent_id, latest_update_id,
                                 model, reasoning, tool, thread)
             VALUES (?1, ?2, COALESCE(?3, ?2), ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(run_id, id) DO UPDATE SET name = COALESCE(?3, agents.name),
                 parent_agent_id = COALESCE(?4, agents.parent_agent_id), latest_update_id = ?5,
                 model = COALESCE(?6, agents.model), reasoning = COALESCE(?7, agents.reasoning),
                 tool = COALESCE(?8, agents.tool), thread = COALESCE(?9, agents.thread)",
            params![
                update.run_id,
                update.agent_id,
                update.agent_name,
                update.parent_agent_id,
                id,
                update.model,
                update.reasoning,
                update.tool,
                update.thread,
            ],
        )?;
        transaction.execute(
            "UPDATE runs SET last_update_id = ?2 WHERE id = ?1",
            params![update.run_id, id],
        )?;
        let project = transaction
            .query_row(
                "SELECT p.id, p.name, p.guide_path FROM runs r JOIN projects p ON p.id = r.project_id
                 WHERE r.id = ?1",
                [&update.run_id],
                |row| {
                    let id: String = row.get(0)?;
                    let guide_path: Option<String> = row.get(2)?;
                    Ok(ProjectRef {
                        guide_url: guide_path.as_ref().map(|_| guide_url(&id)),
                        id,
                        name: row.get(1)?,
                        guide_path,
                    })
                },
            )
            .optional()?;
        transaction.commit()?;

        Ok(RecordedUpdate {
            id,
            received_at,
            run_id: update.run_id,
            agent_id: update.agent_id,
            status: update.status,
            message: update.message,
            progress: update.progress,
            project,
        })
    }

    pub(crate) fn projects(&self) -> anyhow::Result<Vec<Project>> {
        let connection = self.0.lock().map_err(|_| poisoned())?;
        let sql = format!("{PROJECTS_QUERY} GROUP BY p.id ORDER BY p.name COLLATE NOCASE, p.id");
        let mut statement = connection.prepare(&sql)?;
        Ok(statement
            .query_map([], read_project)?
            .collect::<Result<_, _>>()?)
    }

    pub(crate) fn project(&self, id: &str) -> anyhow::Result<Option<Project>> {
        let connection = self.0.lock().map_err(|_| poisoned())?;
        let sql = format!("{PROJECTS_QUERY} WHERE p.id = ?1 GROUP BY p.id");
        Ok(connection.query_row(&sql, [id], read_project).optional()?)
    }

    /// Creates the project or replaces its name, description and guide path.
    pub(crate) fn put_project(&self, id: &str, input: ProjectInput) -> Result<Project, WriteError> {
        validate_project(id, &input).map_err(WriteError::Invalid)?;
        {
            let connection = self.0.lock().map_err(|_| poisoned())?;
            connection.execute(
                "INSERT INTO projects (id, name, description, guide_path, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(id) DO UPDATE SET name = ?2, description = ?3, guide_path = ?4",
                params![
                    id,
                    input.name.trim(),
                    input.description.trim(),
                    input.guide_path,
                    now()?
                ],
            )?;
        }
        self.project(id)
            .map_err(WriteError::Storage)?
            .ok_or_else(|| WriteError::Storage(anyhow::anyhow!("project vanished after write")))
    }

    /// Deletes the project and detaches its runs. Returns false if it did not exist.
    pub(crate) fn delete_project(&self, id: &str) -> anyhow::Result<bool> {
        let mut connection = self.0.lock().map_err(|_| poisoned())?;
        let transaction = connection.transaction()?;
        transaction.execute("UPDATE runs SET project_id = NULL WHERE project_id = ?1", [id])?;
        let deleted = transaction.execute("DELETE FROM projects WHERE id = ?1", [id])?;
        transaction.commit()?;
        Ok(deleted > 0)
    }

    pub(crate) fn runs(&self) -> anyhow::Result<Vec<Run>> {
        let connection = self.0.lock().map_err(|_| poisoned())?;
        let sql = format!("{RUNS_QUERY} GROUP BY r.id ORDER BY r.last_update_id DESC");
        let mut statement = connection.prepare(&sql)?;
        Ok(statement
            .query_map([], read_run)?
            .collect::<Result<_, _>>()?)
    }

    /// The run with its agents and its 100 most recent updates, newest first.
    /// With `after`, only updates newer than that update ID are returned.
    pub(crate) fn detail(&self, id: &str, after: Option<i64>) -> anyhow::Result<Option<RunDetail>> {
        let mut connection = self.0.lock().map_err(|_| poisoned())?;
        let transaction = connection.transaction()?;
        let sql = format!("{RUNS_QUERY} WHERE r.id = ?1 GROUP BY r.id");
        let Some(run) = transaction.query_row(&sql, [id], read_run).optional()? else {
            return Ok(None);
        };
        let mut agent_query = transaction.prepare(
            "SELECT u.id, u.run_id, u.agent_id, u.status, u.message, u.progress, u.received_at,
                    a.name, a.parent_agent_id, a.model, a.reasoning, a.tool, a.thread
             FROM agents a JOIN updates u ON u.id = a.latest_update_id
             WHERE a.run_id = ?1 ORDER BY a.name COLLATE NOCASE, a.id",
        )?;
        let agents = agent_query
            .query_map([id], |row| {
                Ok(Agent {
                    id: row.get(2)?,
                    name: row.get(7)?,
                    parent_agent_id: row.get(8)?,
                    model: row.get(9)?,
                    reasoning: row.get(10)?,
                    tool: row.get(11)?,
                    thread: row.get(12)?,
                    latest: read_update(row)?,
                })
            })?
            .collect::<Result<_, _>>()?;

        let mut updates_query = transaction.prepare(
            "SELECT id, run_id, agent_id, status, message, progress, received_at
             FROM updates WHERE run_id = ?1 AND id > ?2 ORDER BY id DESC LIMIT 100",
        )?;
        let updates = updates_query
            .query_map(params![id, after.unwrap_or(0)], read_update)?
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
        project_id: row.get(7)?,
        project_name: row.get(8)?,
    })
}

fn read_project(row: &Row<'_>) -> rusqlite::Result<Project> {
    let id: String = row.get(0)?;
    let guide_path: Option<String> = row.get(3)?;
    Ok(Project {
        guide_url: guide_path.as_ref().map(|_| guide_url(&id)),
        id,
        name: row.get(1)?,
        description: row.get(2)?,
        guide_path,
        runs: row.get(4)?,
    })
}

pub(crate) fn guide_url(project_id: &str) -> String {
    format!("/projects/{project_id}/guide.md")
}

pub(crate) fn now() -> Result<i64, WriteError> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| WriteError::Storage(error.into()))?
        .as_millis() as i64)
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
        project: None,
    })
}

pub(crate) fn poisoned() -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(io::Error::other("database lock poisoned")))
}

pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 80
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
        && id != "."
        && id != ".."
}

/// Non-blank, at most `max` characters, and free of control characters.
pub(crate) fn valid_text(text: &str, max: usize) -> bool {
    !text.trim().is_empty() && text.chars().count() <= max && !text.chars().any(char::is_control)
}

pub(crate) const ID_RULE: &str = "IDs must be 1–80 ASCII letters, numbers, dots, dashes, or underscores";

fn validate_project(id: &str, input: &ProjectInput) -> Result<(), &'static str> {
    if !valid_id(id) {
        return Err(ID_RULE);
    }
    if !valid_text(&input.name, 120) {
        return Err("name must contain 1–120 characters");
    }
    if input.description.chars().count() > 1000 {
        return Err("description must contain at most 1000 characters");
    }
    if let Some(path) = &input.guide_path {
        let path = Path::new(path);
        if !path.is_absolute() {
            return Err("guide_path must be an absolute path");
        }
        if !path.is_file() {
            return Err("guide_path must name an existing file the server can read");
        }
    }
    Ok(())
}

fn validate(update: &Update) -> Result<(), &'static str> {
    let valid_name = |name: &String| !name.trim().is_empty() && name.chars().count() <= 120;
    if !valid_id(&update.run_id)
        || !valid_id(&update.agent_id)
        || [&update.parent_agent_id, &update.project_id]
            .into_iter()
            .flatten()
            .any(|id| !valid_id(id))
    {
        return Err(ID_RULE);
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
    if [&update.model, &update.reasoning, &update.tool]
        .into_iter()
        .flatten()
        .any(|text| !valid_text(text, 120))
    {
        return Err("model, reasoning, and tool must contain 1–120 characters");
    }
    if update.thread.as_ref().is_some_and(|thread| !valid_text(thread, 500)) {
        return Err("thread must contain 1–500 characters");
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

        let detail = store.detail("run", None).unwrap().unwrap();
        assert_eq!(detail.run.agents, 2);
        assert_eq!(detail.run.running, 1);
        assert_eq!(detail.run.completed, 1);
        assert_eq!(detail.updates.len(), 3);
        assert_eq!(detail.agents[0].name, "Child agent");
        assert_eq!(detail.agents[0].parent_agent_id.as_deref(), Some("parent"));
        assert_eq!(detail.agents[0].latest.status, Status::Completed);
    }

    fn guide_file() -> (tempdir::Dir, String) {
        let dir = tempdir::Dir::new();
        let path = dir.0.join("guide.md");
        std::fs::write(&path, "# Guide\n").unwrap();
        let path = path.to_string_lossy().into_owned();
        (dir, path)
    }

    /// A throwaway directory removed on drop; avoids a dev-dependency.
    mod tempdir {
        pub struct Dir(pub std::path::PathBuf);
        impl Dir {
            pub fn new() -> Self {
                let unique = format!(
                    "pigwatch-test-{}-{}",
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap()
                        .as_nanos()
                );
                let path = std::env::temp_dir().join(unique);
                std::fs::create_dir(&path).unwrap();
                Self(path)
            }
        }
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    #[test]
    fn agent_details_persist_until_replaced() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let mut first = Update::new("run", "worker", Status::Running, "Started");
        first.model = Some("claude-opus-5-5".into());
        first.reasoning = Some("high".into());
        first.tool = Some("Claude Code".into());
        first.thread = Some("codex://threads/abc".into());
        store.record(first).unwrap();
        let mut second = Update::new("run", "worker", Status::Running, "Milestone");
        second.reasoning = Some("xhigh".into());
        store.record(second).unwrap();

        let detail = store.detail("run", None).unwrap().unwrap();
        let agent = &detail.agents[0];
        assert_eq!(agent.model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(agent.reasoning.as_deref(), Some("xhigh"));
        assert_eq!(agent.tool.as_deref(), Some("Claude Code"));
        assert_eq!(agent.thread.as_deref(), Some("codex://threads/abc"));

        let mut bad = Update::new("run", "worker", Status::Running, "Bad");
        bad.model = Some("line\nbreak".into());
        assert!(matches!(store.record(bad), Err(WriteError::Invalid(_))));
    }

    #[test]
    fn runs_join_registered_projects_once() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let (_dir, guide) = guide_file();
        let input = |guide_path: Option<String>| ProjectInput {
            name: "HiPerGator".into(),
            description: "Work on HPG".into(),
            guide_path,
        };
        assert!(matches!(
            store.put_project("hpg", input(Some("relative.md".into()))),
            Err(WriteError::Invalid(_))
        ));
        assert!(matches!(
            store.put_project("hpg", input(Some("/no/such/guide.md".into()))),
            Err(WriteError::Invalid(_))
        ));
        store.put_project("hpg", input(Some(guide.clone()))).unwrap();
        store.put_project("other", input(None)).unwrap();

        let mut unknown = Update::new("run", "a", Status::Running, "Hi");
        unknown.project_id = Some("missing".into());
        assert!(matches!(store.record(unknown), Err(WriteError::Invalid(_))));

        let mut first = Update::new("run", "a", Status::Running, "Hi");
        first.project_id = Some("hpg".into());
        let recorded = store.record(first).unwrap();
        let project = recorded.project.unwrap();
        assert_eq!(project.guide_path.as_deref(), Some(guide.as_str()));
        assert_eq!(project.guide_url.as_deref(), Some("/projects/hpg/guide.md"));

        // Later reports keep the project without repeating it, and cannot move the run.
        let later = store
            .record(Update::new("run", "b", Status::Running, "Joined"))
            .unwrap();
        assert_eq!(later.project.unwrap().id, "hpg");
        let mut moved = Update::new("run", "a", Status::Running, "Move");
        moved.project_id = Some("other".into());
        assert!(matches!(store.record(moved), Err(WriteError::Invalid(_))));

        assert_eq!(store.projects().unwrap()[0].runs, 1);
        assert!(store.delete_project("hpg").unwrap());
        assert_eq!(store.runs().unwrap()[0].project_id, None);
    }

    #[test]
    fn older_databases_gain_new_columns() {
        let dir = tempdir::Dir::new();
        let path = dir.0.join("old.sqlite3");
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE runs (id TEXT PRIMARY KEY, name TEXT NOT NULL,
                     updated_at INTEGER NOT NULL, last_update_id INTEGER NOT NULL);
                 CREATE TABLE agents (run_id TEXT NOT NULL, id TEXT NOT NULL, name TEXT NOT NULL,
                     parent_agent_id TEXT, latest_update_id INTEGER NOT NULL,
                     PRIMARY KEY (run_id, id));",
            )
            .unwrap();
        let store = Store::open(&path).unwrap();
        let mut update = Update::new("run", "a", Status::Running, "Hi");
        update.model = Some("gpt-5.5".into());
        store.record(update).unwrap();
        assert_eq!(
            store.detail("run", None).unwrap().unwrap().agents[0].model.as_deref(),
            Some("gpt-5.5")
        );
    }
}
