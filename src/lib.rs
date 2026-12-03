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
}

/// A reusable HTTP client for the local server. Clones share a connection pool.
#[derive(Clone, Debug)]
pub struct Client {
    endpoint: reqwest::Url,
    http: reqwest::Client,
}

impl Client {
    pub fn new(server: &str) -> anyhow::Result<Self> {
        let mut endpoint = reqwest::Url::parse(server)?;
        anyhow::ensure!(
            endpoint.scheme() == "http"
                && endpoint.host().is_some()
                && endpoint.username().is_empty()
                && endpoint.password().is_none()
                && endpoint.path() == "/"
                && endpoint.query().is_none()
                && endpoint.fragment().is_none(),
            "expected an HTTP server URL, for example {DEFAULT_SERVER}"
        );
        endpoint.set_path("/api/updates");
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self { endpoint, http })
    }

    pub async fn report(&self, update: &Update) -> anyhow::Result<RecordedUpdate> {
        let response = self
            .http
            .post(self.endpoint.clone())
            .json(update)
            .send()
            .await?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await?;
            anyhow::bail!("Pigwatch rejected the update ({status}): {body}");
        }
        Ok(response.json().await?)
    }
}
