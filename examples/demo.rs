//! Send one sample run to the local Pigwatch server.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pigwatch::{Client, DEFAULT_SERVER, Status, Update};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    use Status::{Completed, Failed, Queued, Running};

    let server = std::env::var("PIGWATCH_URL").unwrap_or_else(|_| DEFAULT_SERVER.into());
    let client = Client::new(&server)?;
    let run = format!(
        "repo-check-{}",
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs()
    );
    let updates = [
        (
            "coordinator",
            "Coordinator",
            Running,
            15,
            "Mapped the workspace and delegated checks.",
        ),
        (
            "dependencies",
            "Dependency review",
            Queued,
            0,
            "Waiting for the dependency inventory.",
        ),
        (
            "tests",
            "Test runner",
            Running,
            30,
            "Running the unit and integration suites.",
        ),
        (
            "docs",
            "Documentation review",
            Running,
            40,
            "Checking setup instructions and examples.",
        ),
        (
            "dependencies",
            "Dependency review",
            Completed,
            100,
            "Reviewed the lockfile and confirmed package versions.",
        ),
        (
            "tests",
            "Test runner",
            Completed,
            100,
            "All 24 tests passed.",
        ),
        (
            "fixtures",
            "Fixture check",
            Failed,
            35,
            "A fixture is missing its expected input file.",
        ),
        (
            "docs",
            "Documentation review",
            Running,
            80,
            "Verified quick-start commands. Reviewing API examples.",
        ),
        (
            "coordinator",
            "Coordinator",
            Running,
            70,
            "Collecting results and investigating the missing fixture.",
        ),
    ];

    for (agent, name, status, progress, message) in updates {
        let mut update = Update::new(&run, agent, status, message);
        update.run_name = Some("Repository health check".into());
        update.agent_name = Some(name.into());
        update.progress = Some(progress);
        update.parent_agent_id = match agent {
            "coordinator" => None,
            "fixtures" => Some("tests".into()),
            _ => Some("coordinator".into()),
        };
        update.tool = Some("Claude Code".into());
        if agent == "coordinator" {
            update.model = Some("claude-opus-5-5".into());
            update.reasoning = Some("high".into());
            update.thread = Some("Repository health check".into());
        } else {
            update.model = Some("claude-sonnet-5-5".into());
            update.reasoning = Some("medium".into());
        }
        client.report(&update).await?;
        tokio::time::sleep(Duration::from_millis(450)).await;
    }
    println!("Reported a sample run to {server}");
    Ok(())
}
