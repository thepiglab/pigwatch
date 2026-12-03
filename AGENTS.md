# Reporting progress with Pigwatch

When a task asks you to report through Pigwatch, read the [agent integration guide](docs/agents.md). If you only have HTTP access to the local Pigwatch server, fetch <http://127.0.0.1:4100/docs/agents.md> or use the port supplied by the coordinator.

- Before the first report, coordinators check `GET /api/projects`. If the task matches a project's description, or the user named one, read that project's guide before doing the work it covers. Read the file at `guide_path`, or fetch `guide_url` if you can't. Then report with its `project_id`. If no project matches, report without one and ignore other projects' guides.
- Coordinators assign a run ID for the execution and share the server URL and run ID with every subagent, plus the project ID and guide location when there is one. Give each subagent its own agent ID and its immediate parent's agent ID.
- Every agent's first report includes `model`, `reasoning` (when the tool exposes it), `tool`, and `thread`. `thread` is a deep link such as `codex://threads/<id>`, or the session name or ID when there is no link. The coordinator passes each subagent the model and reasoning level it chose, and reports them itself for subagents that can't report.
- Report through `POST /api/updates` or `pigwatch report`. Reuse your assigned IDs, send factual milestones, and finish with `completed` or `failed` when the outcome is known.
- Include a percentage only when you can estimate it. Send a short summary of the result or blocker and keep credentials and private tool output out of stored messages.
- HTTP 201 confirms a report was stored. If the service is unavailable, tell the coordinator and follow the retry guidance in the guide.
