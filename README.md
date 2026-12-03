# Pigwatch

Pigwatch is a local dashboard for progress reports from LLM agents and subagents. Agents send structured updates over HTTP, the CLI, or a Rust client. The server stores reports in SQLite and updates the browser live.

## Start the dashboard

From this checkout, with a current stable Rust toolchain and a C compiler for bundled SQLite, run:

~~~sh
cargo run -- serve
~~~

Open [the local dashboard](http://127.0.0.1:4100). To watch a sample run populate it, open a second terminal in the checkout and run:

~~~sh
cargo run --example demo
~~~

The server binds to IPv4 loopback. Use `--port` to change the port and `--db` or `PIGWATCH_DB` to change the database path. The default database is `pigwatch.sqlite3` in the working directory. Set `PIGWATCH_URL` for the demo and reporting CLI when using a different port.

## Connect an agent

Send a first report from the checkout to register an agent and its run.

~~~sh
cargo run -- report --run inspect-1 --run-name "Inspect repository" \
  --agent coordinator --agent-name "Coordinator" \
  --status running --message "Started reviewing the workspace"
~~~

Reuse the run ID across the coordinator and its subagents, and assign each subagent its own agent ID. Use `--parent coordinator` to connect a subagent to this example's coordinator.

- [Agent integration guide](docs/agents.md) covers delegation, the API fields, CLI and client examples, and recovery from reporting errors.
- [Agent instructions](AGENTS.md) summarize the reporting protocol for agents reading this repository.
- [Built-in guide](http://127.0.0.1:4100/docs) opens from the dashboard's **Agent setup** dialog. Agents with HTTP access can fetch the same guide at `/docs/agents.md`.

To install a standalone CLI, run `cargo install --path . --locked` from the checkout. Follow with `pigwatch serve` or `pigwatch report --help`.
