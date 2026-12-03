# Reporting progress with Pigwatch

When a task asks you to report through Pigwatch, read the [agent integration guide](docs/agents.md). If you only have HTTP access to the local Pigwatch server, fetch <http://127.0.0.1:4100/docs/agents.md> or use the port supplied by the coordinator.

- Coordinators assign a run ID for the execution and share the server URL and run ID with every subagent. Give each subagent its own agent ID and its immediate parent's agent ID.
- Report through `POST /api/updates` or `pigwatch report`. Reuse your assigned IDs, send factual milestones, and finish with `completed` or `failed` when the outcome is known.
- Include a percentage only when you can estimate it. Send a short summary of the result or blocker and keep credentials and private tool output out of stored messages.
- HTTP 201 confirms a report was stored. If the service is unavailable, tell the coordinator and follow the retry guidance in the guide.
