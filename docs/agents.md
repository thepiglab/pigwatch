# Pigwatch agent integration guide

Send progress reports to a running Pigwatch server so the operator can follow your work on the dashboard. Each report belongs to a run and updates the latest state of one agent. Reports may come from shell tools, an HTTP client, or a Rust application.

## Send your first report

Use the server URL and IDs supplied by your coordinator. By default, Pigwatch runs at `http://127.0.0.1:4100` in the same machine or network namespace as the reporting process. The operator can start it from the Pigwatch checkout with `cargo run -- serve` and leave it running.

The following command sends a coordinator's first report. Replace the sample run ID when you start a new execution. The `--json` flag requires curl 7.82 or later.

~~~sh
export PIGWATCH_URL="${PIGWATCH_URL:-http://127.0.0.1:4100}"

curl --fail-with-body --max-time 5 "$PIGWATCH_URL/api/updates" --json '{
  "run_id": "review-001",
  "run_name": "Repository review",
  "agent_id": "coordinator",
  "agent_name": "Coordinator",
  "status": "running",
  "message": "Identified the areas to review."
}'
~~~

HTTP 201 means the event was stored. The run should now appear in the dashboard. You can also read it from the terminal.

~~~sh
curl --fail-with-body "$PIGWATCH_URL/api/runs/review-001"
~~~

## Coordinate agents and subagents

A coordinator chooses one stable `run_id` for the whole execution. Use the orchestrator’s execution ID when it fits the ID format, or generate one and share it when delegating. Each agent keeps the same `agent_id` for all its updates within that run. Two processes using the same run ID and agent ID update the same dashboard row.

A coordinator can include the following reporting instructions in a subagent handoff. Replace the sample values for each assignment.

~~~text
Pigwatch server URL: http://127.0.0.1:4100
run_id: review-001
agent_id: test-review
parent_agent_id: coordinator

POST a running update when you start, a short update when you reach
a milestone, and a completed or failed update when you finish. Include
a progress percentage only when you can estimate it.
~~~

Use the immediate parent's ID for nested delegation. A child can report before its parent, since the dashboard attaches the child as soon as the parent reports. Omit the run or agent display name on later updates to preserve it. Omit the parent ID on later updates to preserve an existing parent. A supplied parent replaces the prior one if the change leaves the tree acyclic.

## Choose what to report

| Status | When to use it | Example message |
| --- | --- | --- |
| `queued` | A known assignment is waiting to start. | Waiting for the build to finish. |
| `running` | Work has started or reached a milestone. | Ran the unit tests. Starting integration checks. |
| `completed` | The agent finished the assigned work. | All 24 tests passed. |
| `failed` | The agent stopped because it could not complete the assignment. | Integration tests stopped because the fixture was missing. |

Send meaningful milestones and a final outcome. Use the message to explain what changed, the result, or the blocker. Keep credentials, private prompts, and full tool logs out of messages because the server stores them and the dashboard displays them.

Progress is optional per report. When work has no measurable denominator, omit it. A report with no percentage clears the percentage from the agent’s latest view. The server accepts later reports for any existing agent, so the same agent can resume by reporting `running` after a failure.

## Report from a shell

Build the CLI with `cargo build --release` from the Pigwatch checkout, then run `target/release/pigwatch` directly. The following commands use `cargo run` from that checkout.

~~~sh
cargo run -- report \
  --run review-001 --agent test-review --agent-name 'Test review' \
  --parent coordinator --status running --progress 40 \
  --message 'Finished unit tests. Starting integration checks.'

cargo run -- report \
  --run review-001 --agent test-review --status completed --progress 100 \
  --message 'Unit and integration suites passed.'
~~~

The CLI prints the event ID on success and exits with a nonzero status if the report fails. `--server` overrides `PIGWATCH_URL`. See `pigwatch report --help` for all flags, including `--run-name` and `--agent-name`.

## Use the JSON API

Send `POST /api/updates` with `Content-Type: application/json`. Encode runtime strings with a JSON serializer, particularly when messages include quotes, line breaks, or characters from tool output.

| JSON field | CLI flag | Rules |
| --- | --- | --- |
| `run_id` | `--run` | Required. Stable identifier for the execution. |
| `agent_id` | `--agent` | Required. Stable identifier within the run. |
| `status` | `--status` | Required. One of `queued`, `running`, `completed`, or `failed`. |
| `message` | `--message` | Required. 1–4000 characters and at least one non-whitespace character. |
| `run_name` | `--run-name` | Optional display name, 1–120 characters with at least one non-whitespace character. Defaults to the run ID on the first report. |
| `agent_name` | `--agent-name` | Optional display name, with the same rules as `run_name`. Defaults to the agent ID on the first report. |
| `parent_agent_id` | `--parent` | Optional ID of an agent in the same run. |
| `progress` | `--progress` | Optional integer from 0 to 100. |

IDs accept 1–80 ASCII letters, digits, dots, dashes, or underscores. The values `.` and `..` are reserved. The request body limit is 64 KiB.

An accepted update returns the persisted event. `received_at` is the server's Unix timestamp in milliseconds and `id` is the stored event ID. `progress` is `null` in the response when omitted.

~~~json
{
  "id": 14,
  "run_id": "review-001",
  "agent_id": "test-review",
  "status": "completed",
  "message": "Unit and integration suites passed.",
  "progress": 100,
  "received_at": 1796264100000
}
~~~

### Python example

~~~python
import json
import os
from urllib.request import Request, urlopen

base_url = os.environ.get("PIGWATCH_URL", "http://127.0.0.1:4100").rstrip("/")
report = {
    "run_id": "review-001",
    "agent_id": "docs-review",
    "parent_agent_id": "coordinator",
    "status": "running",
    "message": "Checking the setup and reporting examples.",
}
request = Request(
    f"{base_url}/api/updates",
    data=json.dumps(report).encode("utf-8"),
    headers={"Content-Type": "application/json"},
    method="POST",
)
with urlopen(request, timeout=5) as response:
    event = json.load(response)
    print(f"Recorded update #{event['id']}")
~~~

## Use the Rust client

In your agent project, point the dependency at the Pigwatch checkout. Disabling default features imports the client without the server.

~~~toml
[dependencies]
pigwatch = { path = "../pigwatch", default-features = false }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
~~~

Reuse a `Client` for multiple reports. You can clone it across tasks to share its connection pool. The client applies a five-second request timeout.

~~~rust
use pigwatch::{Client, DEFAULT_SERVER, Status, Update};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let server = std::env::var("PIGWATCH_URL").unwrap_or_else(|_| DEFAULT_SERVER.into());
    let client = Client::new(&server)?;
    let mut update = Update::new(
        "review-001",
        "docs-review",
        Status::Completed,
        "Verified the setup and reporting examples.",
    );
    update.parent_agent_id = Some("coordinator".into());
    update.progress = Some(100);
    let event = client.report(&update).await?;
    println!("Recorded update #{}", event.id);
    Ok(())
}
~~~

## Verify progress and handle failures

| Result | What to check |
| --- | --- |
| Connection refused or timeout | Confirm the server is running, check the port, and verify the agent can reach the same loopback interface. A sandbox or container can have a separate network namespace. |
| HTTP 400 | Check that the JSON is syntactically valid. |
| HTTP 403 | Use `127.0.0.1` or `localhost`. If you send an `Origin` header, it must match the URL's origin. |
| HTTP 413 or 415 | Check the body size and send `Content-Type: application/json`. |
| HTTP 422 | Read the JSON `error` field. Check required fields, status, percentage, IDs, and parent relationships. |
| HTTP 500 | The operator can check the server log and database path. |

After a timeout, check the run's recent events before resending if duplicate reports matter. Each accepted POST appends an event. Serialize updates from the same agent when their order matters, since the server uses commit order for the latest state. If a reporting failure persists, surface it to the coordinator separately from the result of your assignment.

## Read dashboard data

- `GET /api/runs` lists runs in order of most recent report, with counts based on each agent’s latest status.
- `GET /api/runs/{run_id}` returns `run`, `agents` with their latest reports, and `updates` with the 100 most recent events for the run, newest first. An unknown run returns HTTP 404. SQLite retains earlier events.
- `GET /api/events` opens a Server-Sent Events stream. Fetch current data on each `change` event, including the first event on connection or reconnection. Notifications can coalesce and carry no report payload.
- `GET /docs/agents.md` returns this guide as plain text for tools that need the reporting contract.
