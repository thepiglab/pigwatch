"use strict";

const byId = (id) => document.getElementById(id);
const statusLabels = { queued: "Queued", running: "Running", completed: "Completed", failed: "Failed" };
const clock = new Intl.DateTimeFormat(undefined, { hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23" });
const dayAndTime = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit", hourCycle: "h23" });
const fullDate = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "medium" });
const runList = byId("runs");
const runsEmpty = byId("runs-empty");
const agentList = byId("agent-list");
const activityPanel = byId("activity");
const timeline = byId("timeline");
const filter = byId("filter-agent");
const dialog = byId("setup-dialog");
const reportCommand = byId("report-command");
const copyButton = byId("copy-command");
const copyResult = byId("copy-result");

let runs = [];
let selectedId = null;
let detail = null;
let refreshPending = false;
let refreshing = false;
let retryTimer;

function setText(node, value) {
  if (node.textContent !== String(value)) node.textContent = value;
}

function renderTime(node, milliseconds) {
  const date = new Date(milliseconds);
  node.dateTime = date.toISOString();
  node.title = fullDate.format(date);
  const format = date.toDateString() === new Date().toDateString() ? clock : dayAndTime;
  setText(node, format.format(date));
}

function runStatus(run) {
  if (run.running) return "running";
  if (run.failed) return "failed";
  if (run.completed === run.agents) return "completed";
  return "queued";
}

function setStatus(pill, status) {
  pill.dataset.status = status;
  setText(pill.lastElementChild, statusLabels[status]);
}

function rowsByKey(list) {
  return new Map(Array.from(list.children, (row) => [row.dataset.key, row]));
}

function templateRow(template, key) {
  const row = byId(template).content.firstElementChild.cloneNode(true);
  row.dataset.key = key;
  return row;
}

// Keep existing nodes to preserve native controls, scroll position, and transitions.
function syncRows(list, rows) {
  const retained = new Set(rows);
  for (const row of Array.from(list.children)) {
    if (!retained.has(row)) row.remove();
  }
  let next = list.firstElementChild;
  for (const row of rows) {
    if (row === next) next = next.nextElementSibling;
    else list.insertBefore(row, next);
  }
}

function renderRuns() {
  setText(byId("run-count"), runs.length);
  const focused = runList.contains(document.activeElement) ? document.activeElement : null;
  const existing = rowsByKey(runList);
  const rows = runs.map((run) => {
    const row = existing.get(run.id) ?? templateRow("run-template", run.id);
    row.toggleAttribute("data-selected", run.id === selectedId);
    if (run.id === selectedId) row.setAttribute("aria-current", "true");
    else row.removeAttribute("aria-current");
    row.title = run.name;
    setText(row.querySelector(".run-name"), run.name);
    const meta = row.querySelector(".run-meta");
    const status = runStatus(run);
    meta.dataset.status = status;
    const count = run.agents + (run.agents === 1 ? " agent" : " agents");
    setText(meta.lastElementChild, statusLabels[status] + " · " + count);
    return row;
  });
  syncRows(runList, rows.length ? rows : [runsEmpty]);
  if (focused?.isConnected && document.activeElement !== focused) focused.focus({ preventScroll: true });
}

function renderOverview(run) {
  setText(byId("run-title"), run?.name ?? "Agent activity");
  byId("run-caption").hidden = !run;
  byId("last-update").hidden = !run;
  byId("onboarding").hidden = Boolean(run);
  byId("run-workspace").hidden = !run;
  if (!run) return;

  setStatus(byId("run-status"), runStatus(run));
  const id = byId("run-id");
  id.hidden = run.name === run.id;
  setText(id, run.id);
  renderTime(byId("last-update-time"), run.updated_at);
  for (const field of ["agents", "running", "completed", "failed"]) {
    setText(byId(field + "-total"), run[field]);
  }
}

function updateAgent(row, agent, depth, parent) {
  const { status, message, progress } = agent.latest;
  row.dataset.depth = Math.min(depth, 3);
  const name = row.querySelector("h3");
  name.title = agent.id;
  setText(name, agent.name);
  setStatus(row.querySelector(".state-pill"), status);
  setText(row.querySelector(".agent-message"), message);

  const parentText = row.querySelector(".agent-parent");
  parentText.hidden = !agent.parent_agent_id;
  parentText.classList.toggle("visually-hidden", Boolean(parent));
  if (agent.parent_agent_id) {
    setText(parentText, parent ? "Subagent of " + parent.name : "Parent · " + agent.parent_agent_id);
  }

  const progressRow = row.querySelector(".progress-row");
  progressRow.hidden = progress === null;
  if (progress !== null) {
    const meter = progressRow.firstElementChild;
    meter.dataset.status = status;
    meter.value = progress;
    meter.setAttribute("aria-label", agent.name + " progress");
    setText(progressRow.lastElementChild, progress + "%");
  }
}

function renderAgents(agents) {
  byId("agents-placeholder").hidden = agents.length > 0;
  agentList.hidden = !agents.length;

  const existing = rowsByKey(agentList);
  const byAgentId = new Map(agents.map((agent) => [agent.id, agent]));
  const children = new Map();
  for (const agent of agents) {
    const parent = byAgentId.has(agent.parent_agent_id) ? agent.parent_agent_id : null;
    if (!children.has(parent)) children.set(parent, []);
    children.get(parent).push(agent);
  }

  const rows = [];
  const stack = (children.get(null) ?? []).map((agent) => ({ agent, depth: 0 })).reverse();
  while (stack.length) {
    const { agent, depth } = stack.pop();
    const row = existing.get(agent.id) ?? templateRow("agent-template", agent.id);
    updateAgent(row, agent, depth, byAgentId.get(agent.parent_agent_id));
    rows.push(row);
    const descendants = children.get(agent.id) ?? [];
    for (let index = descendants.length - 1; index >= 0; index--) {
      stack.push({ agent: descendants[index], depth: depth + 1 });
    }
  }
  syncRows(agentList, rows);
}

function renderActivity(previousNewest, resetScroll = false) {
  const events = detail?.updates.filter((update) => !filter.value || update.agent_id === filter.value) ?? [];
  const placeholder = byId("activity-placeholder");
  placeholder.hidden = events.length > 0;
  setText(placeholder, detail ? "No recent updates from this agent." : "Loading updates…");
  timeline.hidden = !events.length;

  // Keep the same message in view while new reports arrive above it.
  const existing = rowsByKey(timeline);
  const scrolled = !resetScroll && activityPanel.scrollTop > 0;
  const panelTop = activityPanel.getBoundingClientRect().top;
  const anchor = scrolled
    ? Array.from(timeline.children).find((row) => row.getBoundingClientRect().bottom > panelTop)
    : null;
  const anchorTop = anchor?.getBoundingClientRect().top;
  const names = new Map(detail?.agents.map((agent) => [agent.id, agent.name]) ?? []);
  const rows = events.map((update) => {
    const key = String(update.id);
    const existingRow = existing.get(key);
    const row = existingRow ?? templateRow("event-template", key);
    setText(row.querySelector("strong"), names.get(update.agent_id) ?? update.agent_id);
    if (!existingRow && previousNewest !== undefined && update.id > previousNewest && !scrolled) {
      row.classList.add("event-new");
    }
    row.dataset.status = update.status;
    if (row.dataset.receivedAt !== String(update.received_at)) {
      renderTime(row.querySelector("time"), update.received_at);
      row.dataset.receivedAt = update.received_at;
    }
    setText(row.querySelector(".event-message"), update.message);
    const progress = update.progress === null ? "" : " · " + update.progress + "%";
    setText(row.querySelector(".event-status"), statusLabels[update.status] + progress);
    return row;
  });
  syncRows(timeline, rows);

  if (resetScroll) activityPanel.scrollTop = 0;
  else if (anchor?.isConnected) activityPanel.scrollTop += anchor.getBoundingClientRect().top - anchorTop;
}

function renderDetail(previousNewest, resetScroll = false) {
  const agents = detail?.agents ?? [];
  const changedOptions = filter.options.length !== agents.length + 1
    || agents.some((agent, index) => {
      const option = filter.options[index + 1];
      return option.value !== agent.id || option.text !== agent.name;
    });
  if (changedOptions) {
    const selectedAgent = filter.value;
    filter.replaceChildren(new Option("All agents", ""), ...agents.map((agent) => new Option(agent.name, agent.id)));
    filter.value = agents.some((agent) => agent.id === selectedAgent) ? selectedAgent : "";
  }
  filter.disabled = !agents.length;
  renderAgents(agents);
  renderActivity(previousNewest, resetScroll);
}

async function getJson(path) {
  const response = await fetch(path, { signal: AbortSignal.timeout(5000) });
  if (!response.ok) throw new Error("Could not fetch " + path);
  return response.json();
}

async function refresh() {
  refreshPending = true;
  if (refreshing) return;
  refreshing = true;

  try {
    while (refreshPending) {
      refreshPending = false;
      runs = await getJson("/api/runs");
      if (!runs.some((run) => run.id === selectedId)) selectedId = runs[0]?.id ?? null;
      const requestedId = selectedId;
      renderRuns();
      const nextDetail = requestedId ? await getJson("/api/runs/" + encodeURIComponent(requestedId)) : null;
      if (requestedId !== selectedId) continue;

      const previousNewest = detail?.run.id === requestedId ? detail?.updates[0]?.id : undefined;
      detail = nextDetail;
      renderOverview(detail?.run);
      renderDetail(previousNewest);
      byId("load-error").hidden = true;
      clearTimeout(retryTimer);
    }
  } catch {
    byId("load-error").hidden = false;
    clearTimeout(retryTimer);
    retryTimer = setTimeout(refresh, 3000);
  } finally {
    refreshing = false;
  }
}

runList.addEventListener("click", (event) => {
  const button = event.target.closest("button[data-key]");
  if (!button || button.dataset.key === selectedId) return;
  selectedId = button.dataset.key;
  detail = null;
  filter.value = "";
  renderRuns();
  renderOverview(runs.find((run) => run.id === selectedId));
  byId("agents").scrollTop = 0;
  renderDetail(undefined, true);
  refresh();
});

filter.addEventListener("change", () => renderActivity(undefined, true));

const sample = {
  run_id: "review-001",
  agent_id: "coordinator",
  status: "running",
  message: "Started repository review.",
};
const continuation = " \\" + "\n";
const commands = {
  cli: [
    "cargo run -- report --server " + location.origin,
    "  --run " + sample.run_id + " --agent " + sample.agent_id,
    "  --status " + sample.status + " --message '" + sample.message + "'",
  ].join(continuation),
  http: [
    "curl --fail-with-body " + location.origin + "/api/updates",
    "  --json '" + JSON.stringify(sample, null, 2) + "'",
  ].join(continuation),
};

function renderCommand() {
  const method = dialog.querySelector("input:checked").value;
  setText(reportCommand, commands[method]);
  setText(byId("method-hint"), method === "cli"
    ? "Run this command from your Pigwatch checkout."
    : "Send this JSON request from a process that can reach the local server.");
  setText(copyButton, "Copy command");
  copyResult.hidden = true;
}

setText(byId("server-address"), location.host);
setText(byId("setup-address"), location.host);
document.addEventListener("click", (event) => {
  if (event.target.closest("[data-setup]") && !dialog.open) {
    renderCommand();
    dialog.showModal();
  }
});

dialog.addEventListener("change", renderCommand);
copyButton.addEventListener("click", async () => {
  const command = reportCommand.textContent;
  try {
    await navigator.clipboard.writeText(command);
    if (!dialog.open || reportCommand.textContent !== command) return;
    setText(copyButton, "Copied");
    setText(copyResult, "Command copied.");
    copyResult.classList.add("visually-hidden");
  } catch {
    if (!dialog.open || reportCommand.textContent !== command) return;
    const commandRange = document.createRange();
    commandRange.selectNodeContents(reportCommand);
    const selection = window.getSelection();
    selection.removeAllRanges();
    selection.addRange(commandRange);
    setText(copyResult, "Command selected. Copy it with your keyboard.");
    copyResult.classList.remove("visually-hidden");
  }
  copyResult.hidden = false;
});

function connection(state, label) {
  byId("connection").dataset.state = state;
  byId("connection").title = label;
  setText(byId("connection-text"), label);
}

const stream = new EventSource("/api/events");
stream.onopen = () => connection("live", "Connected");
stream.onerror = () => connection("connecting", "Reconnecting");
stream.addEventListener("change", refresh);
