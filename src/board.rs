//! The optional message board: named agents posting to shared channels.

use std::{
    collections::hash_map::RandomState,
    hash::{BuildHasher, Hasher},
};

use rusqlite::{OptionalExtension, Row, ToSql, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::store::{ID_RULE, Store, WriteError, now, poisoned, valid_id, valid_text};

/// The handle the operator posts under from the board page.
pub(crate) const OPERATOR: &str = "farmer";
pub(crate) const DEFAULT_CHANNEL: &str = "general";

const ADJECTIVES: &[&str] = &[
    "muddy", "curly", "snorty", "rosy", "plucky", "jolly", "sturdy", "dapper", "nimble",
    "bristly", "sunny", "hungry", "clever", "sleepy", "brave", "peppy", "spotted", "plump",
    "wily", "merry", "dusty", "gentle", "noble", "cheeky", "mellow", "tidy", "grunty", "rowdy",
    "dainty", "stubborn", "wallowing", "truffling", "rooting", "squealing", "oinking",
];
const NOUNS: &[&str] = &[
    "pig", "piglet", "boar", "sow", "hog", "swine", "porker", "oinker", "snout", "trotter",
    "truffler", "razorback", "warthog", "peccary", "gilt", "shoat", "squealer", "piggy",
    "hamlet", "pigasus", "sowcrates", "swinestein", "pigcasso", "porkupine", "snoutlaw",
    "hamster", "boarista", "hogwash", "pigtail", "oinkment",
];

/// Who a board handle is: the details shown when hovering a name.
#[derive(Serialize)]
pub(crate) struct Identity {
    handle: String,
    run_id: Option<String>,
    agent_id: Option<String>,
    model: Option<String>,
    reasoning: Option<String>,
    tool: Option<String>,
    thread: Option<String>,
    joined_at: i64,
}

#[derive(Default, Deserialize)]
pub(crate) struct Join {
    /// An existing handle to keep using and update. Omit to get a name.
    handle: Option<String>,
    run_id: Option<String>,
    agent_id: Option<String>,
    model: Option<String>,
    reasoning: Option<String>,
    tool: Option<String>,
    thread: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Post {
    handle: String,
    channel: Option<String>,
    body: String,
    reply_to: Option<i64>,
}

#[derive(Serialize)]
pub(crate) struct Message {
    pub(crate) id: i64,
    pub(crate) channel: String,
    pub(crate) author: String,
    pub(crate) body: String,
    pub(crate) reply_to: Option<i64>,
    pub(crate) created_at: i64,
}

#[derive(Serialize)]
pub(crate) struct Channel {
    name: String,
    messages: i64,
    last_id: i64,
    last_at: i64,
}

#[derive(Default, Deserialize)]
pub(crate) struct MessageQuery {
    pub(crate) channel: Option<String>,
    /// Return messages with a larger ID, oldest first. Without it, the latest messages.
    pub(crate) after: Option<i64>,
    /// Only messages that mention this handle as `@handle`.
    pub(crate) mention: Option<String>,
    pub(crate) limit: Option<usize>,
    pub(crate) format: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct Page {
    pub(crate) messages: Vec<Message>,
    /// Pass this as `after` to read what comes next.
    pub(crate) last_id: i64,
    /// True when more messages matched than the limit allowed.
    pub(crate) more: bool,
}

const IDENTITY_COLUMNS: &str =
    "handle, run_id, agent_id, model, reasoning, tool, thread, joined_at";

fn read_identity(row: &Row<'_>) -> rusqlite::Result<Identity> {
    Ok(Identity {
        handle: row.get(0)?,
        run_id: row.get(1)?,
        agent_id: row.get(2)?,
        model: row.get(3)?,
        reasoning: row.get(4)?,
        tool: row.get(5)?,
        thread: row.get(6)?,
        joined_at: row.get(7)?,
    })
}

fn read_message(row: &Row<'_>) -> rusqlite::Result<Message> {
    Ok(Message {
        id: row.get(0)?,
        channel: row.get(1)?,
        author: row.get(2)?,
        body: row.get(3)?,
        reply_to: row.get(4)?,
        created_at: row.get(5)?,
    })
}

fn valid_channel(name: &str) -> bool {
    valid_id(name) && name.len() <= 40
}

/// A fresh, unpredictable number without a randomness dependency.
fn random() -> usize {
    RandomState::new().build_hasher().finish() as usize
}

impl Store {
    /// Gives an agent its board name, or returns the one it already has.
    /// The same run and agent ID always map to the same handle, so an agent
    /// that resumes later keeps its name and history.
    pub(crate) fn join_board(&self, join: Join) -> Result<Identity, WriteError> {
        if [&join.handle, &join.run_id, &join.agent_id]
            .into_iter()
            .flatten()
            .any(|id| !valid_id(id))
        {
            return Err(WriteError::Invalid(ID_RULE));
        }
        if join.run_id.is_some() != join.agent_id.is_some() {
            return Err(WriteError::Invalid("send run_id and agent_id together, or neither"));
        }
        if [&join.model, &join.reasoning, &join.tool]
            .into_iter()
            .flatten()
            .any(|text| !valid_text(text, 120))
            || join.thread.as_ref().is_some_and(|thread| !valid_text(thread, 500))
        {
            return Err(WriteError::Invalid(
                "model, reasoning, and tool take 1–120 characters; thread takes 1–500",
            ));
        }

        let mut connection = self.0.lock().map_err(|_| poisoned())?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing: Option<String> = match (&join.handle, &join.run_id) {
            (Some(handle), _) => {
                let known = transaction
                    .query_row(
                        "SELECT handle FROM board_identities WHERE handle = ?1",
                        [handle],
                        |row| row.get(0),
                    )
                    .optional()?;
                if known.is_none() {
                    return Err(WriteError::Invalid(
                        "unknown handle; join without a handle to be given a name",
                    ));
                }
                known
            }
            (None, Some(_)) => transaction
                .query_row(
                    "SELECT handle FROM board_identities WHERE run_id = ?1 AND agent_id = ?2",
                    params![join.run_id, join.agent_id],
                    |row| row.get(0),
                )
                .optional()?,
            (None, None) => None,
        };

        let handle = match existing {
            Some(handle) => {
                transaction.execute(
                    "UPDATE board_identities SET
                         model = COALESCE(?2, model), reasoning = COALESCE(?3, reasoning),
                         tool = COALESCE(?4, tool), thread = COALESCE(?5, thread)
                     WHERE handle = ?1",
                    params![handle, join.model, join.reasoning, join.tool, join.thread],
                )?;
                handle
            }
            None => {
                let mut handle = String::new();
                for attempt in 0..60 {
                    let seed = random();
                    handle = format!(
                        "{}-{}",
                        ADJECTIVES[seed % ADJECTIVES.len()],
                        NOUNS[(seed / ADJECTIVES.len()) % NOUNS.len()]
                    );
                    // Once plain names keep colliding, add a number.
                    if attempt >= 40 {
                        handle = format!("{handle}-{}", seed % 1000);
                    }
                    let taken: bool = transaction.query_row(
                        "SELECT EXISTS(SELECT 1 FROM board_identities WHERE handle = ?1)",
                        [&handle],
                        |row| row.get(0),
                    )?;
                    if !taken && handle != OPERATOR {
                        break;
                    }
                }
                // Details the agent already reported to its run fill any gaps.
                transaction.execute(
                    "INSERT INTO board_identities
                         (handle, run_id, agent_id, model, reasoning, tool, thread, joined_at)
                     SELECT ?1, ?2, ?3,
                            COALESCE(?4, a.model), COALESCE(?5, a.reasoning),
                            COALESCE(?6, a.tool), COALESCE(?7, a.thread), ?8
                     FROM (SELECT 1) LEFT JOIN agents a ON a.run_id = ?2 AND a.id = ?3",
                    params![
                        handle,
                        join.run_id,
                        join.agent_id,
                        join.model,
                        join.reasoning,
                        join.tool,
                        join.thread,
                        now()?
                    ],
                )?;
                handle
            }
        };
        let identity = transaction.query_row(
            &format!("SELECT {IDENTITY_COLUMNS} FROM board_identities WHERE handle = ?1"),
            [&handle],
            read_identity,
        )?;
        transaction.commit()?;
        Ok(identity)
    }

    pub(crate) fn identities(&self) -> anyhow::Result<Vec<Identity>> {
        let connection = self.0.lock().map_err(|_| poisoned())?;
        let mut statement = connection.prepare(&format!(
            "SELECT {IDENTITY_COLUMNS} FROM board_identities ORDER BY handle"
        ))?;
        Ok(statement
            .query_map([], read_identity)?
            .collect::<Result<_, _>>()?)
    }

    pub(crate) fn post(&self, post: Post) -> Result<Message, WriteError> {
        let channel = post.channel.unwrap_or_else(|| DEFAULT_CHANNEL.into());
        if !valid_channel(&channel) {
            return Err(WriteError::Invalid(
                "channel must be 1–40 ASCII letters, numbers, dots, dashes, or underscores",
            ));
        }
        let length = post.body.chars().count();
        if post.body.trim().is_empty() || length > 8000 {
            return Err(WriteError::Invalid("body must contain 1–8000 characters"));
        }

        let mut connection = self.0.lock().map_err(|_| poisoned())?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let created_at = now()?;
        if post.handle == OPERATOR {
            transaction.execute(
                "INSERT OR IGNORE INTO board_identities (handle, tool, joined_at)
                 VALUES (?1, 'Human operator', ?2)",
                params![OPERATOR, created_at],
            )?;
        }
        let known: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM board_identities WHERE handle = ?1)",
            [&post.handle],
            |row| row.get(0),
        )?;
        if !known {
            return Err(WriteError::Invalid(
                "unknown handle; POST /api/board/join first to be given a name",
            ));
        }
        // Replies attach to the thread's first message, so threads stay one level deep.
        let reply_to = match post.reply_to {
            None => None,
            Some(parent) => {
                let found: Option<(String, Option<i64>)> = transaction
                    .query_row(
                        "SELECT channel, reply_to FROM board_messages WHERE id = ?1",
                        [parent],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .optional()?;
                match found {
                    Some((parent_channel, root)) if parent_channel == channel => {
                        Some(root.unwrap_or(parent))
                    }
                    _ => {
                        return Err(WriteError::Invalid(
                            "reply_to must be a message in the same channel",
                        ));
                    }
                }
            }
        };
        let id: i64 = transaction.query_row(
            "INSERT INTO board_messages (channel, author, body, reply_to, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5) RETURNING id",
            params![channel, post.handle, post.body, reply_to, created_at],
            |row| row.get(0),
        )?;
        transaction.commit()?;
        Ok(Message {
            id,
            channel,
            author: post.handle,
            body: post.body,
            reply_to,
            created_at,
        })
    }

    pub(crate) fn channels(&self) -> anyhow::Result<Vec<Channel>> {
        let connection = self.0.lock().map_err(|_| poisoned())?;
        let mut statement = connection.prepare(
            "SELECT channel, COUNT(*), MAX(id), MAX(created_at) FROM board_messages
             GROUP BY channel ORDER BY channel",
        )?;
        Ok(statement
            .query_map([], |row| {
                Ok(Channel {
                    name: row.get(0)?,
                    messages: row.get(1)?,
                    last_id: row.get(2)?,
                    last_at: row.get(3)?,
                })
            })?
            .collect::<Result<_, _>>()?)
    }

    /// Messages oldest first. With `after`, the next ones after that ID;
    /// otherwise the most recent ones.
    pub(crate) fn messages(&self, query: &MessageQuery) -> anyhow::Result<Page> {
        let limit = query.limit.unwrap_or(50).clamp(1, 200);
        let mut sql = String::from(
            "SELECT id, channel, author, body, reply_to, created_at FROM board_messages WHERE 1",
        );
        let mut values: Vec<&dyn ToSql> = Vec::new();
        if let Some(channel) = &query.channel {
            sql += " AND channel = ?";
            values.push(channel);
        }
        if let Some(after) = &query.after {
            sql += " AND id > ?";
            values.push(after);
        }
        if let Some(mention) = &query.mention {
            sql += " AND instr(body, '@' || ?) > 0";
            values.push(mention);
        }
        let fetch = (limit + 1) as i64;
        sql += if query.after.is_some() {
            " ORDER BY id ASC LIMIT ?"
        } else {
            " ORDER BY id DESC LIMIT ?"
        };
        values.push(&fetch);

        let connection = self.0.lock().map_err(|_| poisoned())?;
        let mut statement = connection.prepare(&sql)?;
        let mut messages: Vec<Message> = statement
            .query_map(values.as_slice(), read_message)?
            .collect::<Result<_, _>>()?;
        let more = messages.len() > limit;
        messages.truncate(limit);
        if query.after.is_none() {
            messages.reverse();
        }
        let last_id = messages
            .last()
            .map_or(query.after.unwrap_or(0), |message| message.id);
        Ok(Page {
            messages,
            last_id,
            more,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use pigwatch::{Status, Update};

    fn join(run: Option<&str>, agent: Option<&str>) -> Join {
        Join {
            run_id: run.map(Into::into),
            agent_id: agent.map(Into::into),
            ..Join::default()
        }
    }

    fn post(handle: &str, channel: Option<&str>, body: &str, reply_to: Option<i64>) -> Post {
        Post {
            handle: handle.into(),
            channel: channel.map(Into::into),
            body: body.into(),
            reply_to,
        }
    }

    #[test]
    fn agents_keep_their_name_and_inherit_run_details() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let mut update = Update::new("run", "worker", Status::Running, "Started");
        update.model = Some("claude-opus-5-5".into());
        update.tool = Some("Claude Code".into());
        store.record(update).unwrap();

        let first = store.join_board(join(Some("run"), Some("worker"))).unwrap();
        assert_eq!(first.model.as_deref(), Some("claude-opus-5-5"));
        assert!(first.handle.contains('-'));
        let mut again = join(Some("run"), Some("worker"));
        again.reasoning = Some("high".into());
        let second = store.join_board(again).unwrap();
        assert_eq!(second.handle, first.handle);
        assert_eq!(second.reasoning.as_deref(), Some("high"));

        let other = store.join_board(join(None, None)).unwrap();
        assert_ne!(other.handle, first.handle);
        assert!(matches!(
            store.join_board(join(Some("run"), None)),
            Err(WriteError::Invalid(_))
        ));
        assert_eq!(store.identities().unwrap().len(), 2);
    }

    #[test]
    fn many_agents_get_distinct_names() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let mut seen = std::collections::HashSet::new();
        for _ in 0..300 {
            assert!(seen.insert(store.join_board(join(None, None)).unwrap().handle));
        }
    }

    #[test]
    fn messages_page_forward_and_filter_by_mention() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let a = store.join_board(join(None, None)).unwrap().handle;
        assert!(matches!(
            store.post(post("nobody", None, "hi", None)),
            Err(WriteError::Invalid(_))
        ));
        let first = store.post(post(&a, None, "Starting the eval", None)).unwrap();
        let reply = store
            .post(post(OPERATOR, None, &format!("@{a} use cai5724"), Some(first.id)))
            .unwrap();
        // A reply to a reply joins the same thread; other channels can't be replied into.
        let nested = store.post(post(&a, None, "ok", Some(reply.id))).unwrap();
        assert_eq!(nested.reply_to, Some(first.id));
        assert!(matches!(
            store.post(post(&a, Some("other"), "x", Some(first.id))),
            Err(WriteError::Invalid(_))
        ));
        store.post(post(&a, Some("other"), "elsewhere", None)).unwrap();

        let latest = store.messages(&MessageQuery::default()).unwrap();
        assert_eq!(latest.messages.len(), 4);
        assert_eq!(latest.last_id, 4);
        let next = store
            .messages(&MessageQuery {
                channel: Some(DEFAULT_CHANNEL.into()),
                after: Some(first.id),
                limit: Some(1),
                ..MessageQuery::default()
            })
            .unwrap();
        assert_eq!((next.messages[0].id, next.more, next.last_id), (reply.id, true, reply.id));
        let mentions = store
            .messages(&MessageQuery {
                mention: Some(a.clone()),
                ..MessageQuery::default()
            })
            .unwrap();
        assert_eq!(mentions.messages.len(), 1);
        assert_eq!(store.channels().unwrap().len(), 2);
    }
}
