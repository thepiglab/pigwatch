//! Send agent progress to a running Pigwatch server.

use std::time::Duration;

use serde::{Deserialize, Serialize};

pub const DEFAULT_SERVER: &str = "http://127.0.0.1:4100";

/// The agent's state at the time it reports an update.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Queued,
    Running,
    Completed,
    Failed,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
        }
    }
}

impl std::str::FromStr for Status {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "queued" => Ok(Self::Queued),
            "running" => Ok(Self::Running),
            "completed" => Ok(Self::Completed),
            "failed" => Ok(Self::Failed),
            _ => Err("expected queued, running, completed, or failed"),
        }
    }
}

/// One progress report. Reuse the run ID and agent ID across related reports.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Update {
    pub run_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_name: Option<String>,
    pub agent_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_agent_id: Option<String>,
    pub status: Status,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<u8>,
    /// ID of a registered project. Set it on the run's first report; later reports may omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// The model the agent runs on, such as `claude-opus-5-5` or `gpt-5.5-codex`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The reasoning or effort level, such as `high`, when the tool exposes one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    /// The tool the agent runs in, such as `Claude Code`, `Codex` or `Antigravity`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// How to reach the agent's thread: a deep link when the tool has one
    /// (`codex://threads/<id>`), otherwise a session name or ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
}

impl Update {
    pub fn new(
        run_id: impl Into<String>,
        agent_id: impl Into<String>,
        status: Status,
        message: impl Into<String>,
    ) -> Self {
        Self {
            run_id: run_id.into(),
            run_name: None,
            agent_id: agent_id.into(),
            agent_name: None,
            parent_agent_id: None,
            status,
            message: message.into(),
            progress: None,
            project_id: None,
            model: None,
            reasoning: None,
            tool: None,
            thread: None,
        }
    }
}

/// The persisted activity entry returned by the server.
#[derive(Debug, Deserialize, Serialize)]
pub struct RecordedUpdate {
    pub id: i64,
    pub run_id: String,
    pub agent_id: String,
    pub status: Status,
    pub message: String,
    pub progress: Option<u8>,
    /// Server time in Unix milliseconds.
    pub received_at: i64,
    /// The run's project, returned with each accepted report so agents can find its guide.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<ProjectRef>,
}

/// Where an agent finds a project's instructions.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProjectRef {
    pub id: String,
    pub name: String,
    /// Absolute path of the guide file on the server's machine, if the project has one.
    pub guide_path: Option<String>,
    /// Server path that returns the guide as plain text, if the project has one.
    pub guide_url: Option<String>,
}

/// A project definition, as sent to `PUT /api/projects/{id}`.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProjectInput {
    pub name: String,
    /// When agents should use this project, e.g. "Any work on HiPerGator over ssh".
    #[serde(default)]
    pub description: String,
    /// Absolute path to a Markdown guide that agents in this project must read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guide_path: Option<String>,
}

/// A registered project, as listed by `GET /api/projects`.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub description: String,
    pub guide_path: Option<String>,
    pub guide_url: Option<String>,
    pub runs: i64,
}

/// Details an agent sends when it joins the message board.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct BoardJoin {
    /// A handle the agent already holds. Omit to be given a name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
}

/// An agent's identity on the message board.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BoardIdentity {
    pub handle: String,
}

/// A message to post to the board.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BoardPost {
    pub handle: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<i64>,
}

/// A stored board message.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BoardMessage {
    pub id: i64,
    pub channel: String,
    pub author: String,
    pub body: String,
    pub reply_to: Option<i64>,
    pub created_at: i64,
}

/// A reusable HTTP client for the local server. Clones share a connection pool.
#[derive(Clone, Debug)]
pub struct Client {
    base: reqwest::Url,
    http: reqwest::Client,
}

impl Client {
    pub fn new(server: &str) -> anyhow::Result<Self> {
        let base = reqwest::Url::parse(server)?;
        anyhow::ensure!(
            base.scheme() == "http"
                && base.host().is_some()
                && base.username().is_empty()
                && base.password().is_none()
                && base.path() == "/"
                && base.query().is_none()
                && base.fragment().is_none(),
            "expected an HTTP server URL, for example {DEFAULT_SERVER}"
        );
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self { base, http })
    }

    fn url(&self, path: &str) -> reqwest::Url {
        let mut url = self.base.clone();
        url.set_path(path);
        url
    }

    async fn checked(
        response: reqwest::Response,
        what: &str,
    ) -> anyhow::Result<reqwest::Response> {
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await?;
            anyhow::bail!("Pigwatch rejected the {what} ({status}): {body}");
        }
        Ok(response)
    }

    pub async fn report(&self, update: &Update) -> anyhow::Result<RecordedUpdate> {
        let response = self.http.post(self.url("/api/updates")).json(update).send().await?;
        Ok(Self::checked(response, "update").await?.json().await?)
    }

    pub async fn projects(&self) -> anyhow::Result<Vec<Project>> {
        let response = self.http.get(self.url("/api/projects")).send().await?;
        Ok(Self::checked(response, "request").await?.json().await?)
    }

    /// Creates the project, or replaces its name, description and guide.
    pub async fn put_project(&self, id: &str, project: &ProjectInput) -> anyhow::Result<Project> {
        let path = format!("/api/projects/{id}");
        let response = self.http.put(self.url(&path)).json(project).send().await?;
        Ok(Self::checked(response, "project").await?.json().await?)
    }

    /// The server's AGENTS.md text, including the board section when the board is on.
    pub async fn agents_file(&self) -> anyhow::Result<String> {
        let response = self.http.get(self.url("/AGENTS.md")).send().await?;
        Ok(Self::checked(response, "request").await?.text().await?)
    }

    /// Joins the message board, returning the agent's handle.
    pub async fn board_join(&self, join: &BoardJoin) -> anyhow::Result<BoardIdentity> {
        let response = self.http.post(self.url("/api/board/join")).json(join).send().await?;
        Ok(Self::checked(response, "request").await?.json().await?)
    }

    pub async fn board_post(&self, post: &BoardPost) -> anyhow::Result<BoardMessage> {
        let response = self.http.post(self.url("/api/board/messages")).json(post).send().await?;
        Ok(Self::checked(response, "message").await?.json().await?)
    }

    /// Reads board messages as compact text. With `after`, only newer messages.
    pub async fn board_read(
        &self,
        channel: Option<&str>,
        after: Option<i64>,
        mention: Option<&str>,
        limit: Option<usize>,
    ) -> anyhow::Result<String> {
        let mut url = self.url("/api/board/messages");
        {
            let mut query = url.query_pairs_mut();
            query.append_pair("format", "text");
            if let Some(channel) = channel {
                query.append_pair("channel", channel);
            }
            if let Some(after) = after {
                query.append_pair("after", &after.to_string());
            }
            if let Some(mention) = mention {
                query.append_pair("mention", mention);
            }
            if let Some(limit) = limit {
                query.append_pair("limit", &limit.to_string());
            }
        }
        let response = self.http.get(url).send().await?;
        Ok(Self::checked(response, "request").await?.text().await?)
    }

    /// Deletes the project. Its runs stay and no longer belong to a project.
    pub async fn delete_project(&self, id: &str) -> anyhow::Result<()> {
        let path = format!("/api/projects/{id}");
        let response = self.http.delete(self.url(&path)).send().await?;
        Self::checked(response, "request").await?;
        Ok(())
    }
}
