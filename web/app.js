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
const projectFilter = byId("filter-project");
const NO_PROJECT = "\u0000none";
const dialog = byId("setup-dialog");
const reportCommand = byId("report-command");
const copyButton = byId("copy-command");
const copyResult = byId("copy-result");

let runs = [];
let projects = [];
// The open run and project filter live in the address, so a reload or a
// shared link shows the same view.
const address = new URLSearchParams(location.search);
let selectedId = address.get("run");
let wantedProject = address.get("project");

function syncAddress() {
  const next = new URLSearchParams();
  if (projectFilter.value) next.set("project", projectFilter.value === NO_PROJECT ? "none" : projectFilter.value);
  if (selectedId) next.set("run", selectedId);
  const query = next.toString();
  const url = location.pathname + (query ? "?" + query : "");
  if (url !== location.pathname + location.search) history.replaceState(null, "", url);
}

// "5m ago" style age, and whether a run that claims to be running has gone quiet.
const QUIET_AFTER = 30 * 60 * 1000;
function age(milliseconds) {
  const minutes = Math.max(0, Math.floor((Date.now() - milliseconds) / 60000));
  if (minutes < 1) return "just now";
  if (minutes < 60) return minutes + "m ago";
  if (minutes < 60 * 24) return Math.floor(minutes / 60) + "h ago";
  return Math.floor(minutes / (60 * 24)) + "d ago";
}
let detail = null;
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

function visibleRuns() {
  const project = projectFilter.value;
  if (!project) return runs;
  return runs.filter((run) => (project === NO_PROJECT ? !run.project_id : run.project_id === project));
}

function renderProjects() {
  byId("project-filter").hidden = !projects.length;
  const options = [
    ["", "All projects"],
    ...projects.map((project) => [project.id, project.name]),
    [NO_PROJECT, "No project"],
  ];
  const current = Array.from(projectFilter.options, (option) => [option.value, option.text]);
  if (JSON.stringify(options) === JSON.stringify(current)) return;
  const selected = projectFilter.value;
  projectFilter.replaceChildren(...options.map(([value, text]) => new Option(text, value)));
  projectFilter.value = options.some(([value]) => value === selected) ? selected : "";
  // Apply the project named in the address once the list is known.
  if (wantedProject) {
    const value = wantedProject === "none" ? NO_PROJECT : wantedProject;
    if (options.some(([option]) => option === value)) projectFilter.value = value;
    wantedProject = null;
  }
}

// Only deep links open; plain session names and IDs show as text.
function threadLink(thread) {
  const scheme = /^([a-z][a-z0-9+.-]*):\/\//i.exec(thread)?.[1].toLowerCase();
  return scheme && !["javascript", "data", "vbscript", "file"].includes(scheme);
}

function renderRuns() {
  const runs = visibleRuns();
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
    const project = row.querySelector(".run-project");
    project.hidden = !run.project_name || Boolean(projectFilter.value);
    setText(project, run.project_name ?? "");
    const meta = row.querySelector(".run-meta");
    const status = runStatus(run);
    meta.dataset.status = status;
    const count = run.agents + (run.agents === 1 ? " agent" : " agents");
    const failed = run.failed && status !== "failed" ? " · " + run.failed + " failed" : "";
    setText(meta.lastElementChild, statusLabels[status] + " · " + count + failed);
    const quiet = status === "running" && Date.now() - run.updated_at > QUIET_AFTER;
    const when = row.querySelector(".run-when");
    when.toggleAttribute("data-quiet", quiet);
    when.title = quiet ? "Still marked running, but no agent has reported for a while" : "Last report";
    setText(when, (quiet ? "Quiet · last report " : "") + age(run.updated_at));
    return row;
  });
  syncRows(runList, rows.length ? rows : [runsEmpty]);
  if (focused?.isConnected && document.activeElement !== focused) focused.focus({ preventScroll: true });
}

function renderOverview(run) {
  setText(byId("run-title"), run?.name ?? "Agent activity");
  byId("run-caption").hidden = !run;
  byId("last-update").hidden = !run;
  // No runs at all gets the setup help; an empty filter gets a way back.
  const filtered = !run && runs.length > 0;
  byId("onboarding").hidden = Boolean(run) || filtered;
  byId("no-runs").hidden = !filtered;
  if (filtered) {
    const name = projectFilter.selectedOptions[0]?.text ?? "this project";
    setText(byId("no-runs-text"), projectFilter.value === NO_PROJECT
      ? "Every run so far belongs to a project."
      : "No agent has reported into " + name + " yet. Agents join by sending its project ID on their first report.");
  }
  byId("run-workspace").hidden = !run;
  syncAddress();
  const failedNote = run?.failed ? "(" + run.failed + " failed) " : "";
  document.title = run ? failedNote + run.name + " · Pigwatch" : "Pigwatch · Agent activity";
  if (!run) return;

  setStatus(byId("run-status"), runStatus(run));
  const id = byId("run-id");
  id.hidden = run.name === run.id;
  setText(id, run.id);
  renderTime(byId("last-update-time"), run.updated_at);
  const project = byId("run-project");
  project.hidden = !run.project_id;
  if (run.project_id) {
    project.href = "/projects/" + encodeURIComponent(run.project_id);
    project.title = "Open the " + run.project_name + " project guide";
    setText(project, "Project · " + run.project_name);
  }
  for (const field of ["agents", "running", "completed", "failed"]) {
    setText(byId(field + "-total"), run[field]);
  }
}

function updateAgent(row, agent, depth, parent) {
  const { status, message, progress } = agent.latest;
  row.dataset.depth = Math.min(depth, 3);
  setPigAvatar(row.querySelector(".avatar"), detail.run.id + "/" + agent.id);
  const name = row.querySelector("h3");
  name.title = agent.id;
  setText(name, agent.name);
  setStatus(row.querySelector(".state-pill"), status);
  setText(row.querySelector(".agent-message"), message);

  const details = row.querySelector(".agent-details");
  const summary = [agent.model, agent.reasoning && agent.reasoning + " reasoning", agent.tool].filter(Boolean).join(" · ");
  details.hidden = !summary && !agent.thread;
  setText(row.querySelector(".agent-model"), summary);
  const link = row.querySelector(".agent-thread");
  const threadId = row.querySelector(".agent-thread-id");
  const isLink = Boolean(agent.thread) && threadLink(agent.thread);
  link.hidden = !isLink;
  threadId.hidden = !agent.thread || isLink;
  if (isLink) {
    link.href = agent.thread;
    link.title = agent.thread;
  } else if (agent.thread) {
    setText(threadId, "Thread · " + agent.thread);
    threadId.title = "The session or thread this agent runs in";
  }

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

// What the next pass must fetch. Change events set only what they affect,
// so a report to one run doesn't refetch projects or other runs' details.
const want = { runs: false, projects: false, detail: false, reset: false };

function refresh(change = { kind: "all" }) {
  if (change.kind === "board") return;
  if (change.kind === "run") {
    want.runs = true;
    if (!selectedId || change.id === selectedId) want.detail = true;
  } else if (change.kind === "projects") {
    want.runs = want.projects = true;
  } else if (change.kind === "select") {
    want.detail = want.reset = true;
  } else {
    want.runs = want.projects = want.detail = want.reset = true;
  }
  runRefresh();
}

async function runRefresh() {
  if (refreshing) return;
  refreshing = true;

  try {
    while (want.runs || want.projects || want.detail) {
      const now = { ...want };
      want.runs = want.projects = want.detail = want.reset = false;
      if (now.projects) {
        projects = await getJson("/api/projects");
        renderProjects();
      }
      if (now.runs) runs = await getJson("/api/runs");
      const shown = visibleRuns();
      if (!shown.some((run) => run.id === selectedId)) selectedId = shown[0]?.id ?? null;
      const requestedId = selectedId;
      renderRuns();

      if (now.detail || (detail?.run.id ?? null) !== requestedId) {
        const current = detail?.run.id === requestedId ? detail : null;
        const previousNewest = current?.updates[0]?.id;
        // Ask only for updates newer than the newest one already shown.
        const after = now.reset ? undefined : previousNewest;
        const path = "/api/runs/" + encodeURIComponent(requestedId) + (after ? "?after=" + after : "");
        const nextDetail = requestedId ? await getJson(path) : null;
        if (requestedId !== selectedId) {
          want.detail = true;
          continue;
        }
        if (nextDetail && after) nextDetail.updates = nextDetail.updates.concat(current.updates).slice(0, 100);
        detail = nextDetail;
        renderOverview(detail?.run);
        renderDetail(previousNewest);
      }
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
  refresh({ kind: "select" });
});

filter.addEventListener("change", () => renderActivity(undefined, true));
projectFilter.addEventListener("change", () => {
  const shown = visibleRuns();
  if (!shown.some((run) => run.id === selectedId)) {
    selectedId = shown[0]?.id ?? null;
    detail = null;
    filter.value = "";
    renderOverview(shown[0]);
    renderDetail(undefined, true);
  }
  renderRuns();
  refresh({ kind: "select" });
});

const sample = {
  run_id: "review-001",
  agent_id: "coordinator",
  status: "running",
  message: "Started repository review.",
};
const continuation = " \\" + "\n";
const commands = {
  auto: [
    "cargo run -- add claude --dir /path/to/your/project",
    "  --server " + location.origin,
  ].join(continuation),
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

const hints = {
  auto: "Run this from your Pigwatch checkout. It adds the reporting instructions to that folder and hooks that report every Claude Code session there. Swap claude for codex or antigravity to add the instructions only.",
  cli: "Run this command from your Pigwatch checkout.",
  http: "Send this JSON request from a process that can reach the local server.",
};

function renderCommand() {
  const method = dialog.querySelector("input:checked").value;
  setText(reportCommand, commands[method]);
  setText(byId("method-hint"), hints[method]);
  delete copyButton.dataset.copyState;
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
    copyButton.dataset.copyState = "copied";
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
stream.addEventListener("change", (event) => {
  let change;
  try {
    change = JSON.parse(event.data);
  } catch {
    change = { kind: "all" };
  }
  refresh(change);
});

byId("show-all-runs").addEventListener("click", () => {
  projectFilter.value = "";
  projectFilter.dispatchEvent(new Event("change"));
});

// Keep "5m ago" and the quiet flag current between reports.
setInterval(renderRuns, 30000);
