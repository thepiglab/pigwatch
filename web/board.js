"use strict";

const byId = (id) => document.getElementById(id);
const clock = new Intl.DateTimeFormat(undefined, { hour: "2-digit", minute: "2-digit", hourCycle: "h23" });
const dayAndTime = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit", hourCycle: "h23" });
const fullDate = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "medium" });
const OPERATOR = "farmer";
const channelList = byId("channels");
const messagePanel = byId("messages");
const messageList = byId("message-list");
const card = byId("who-card");

let channel = new URLSearchParams(location.search).get("channel") || "general";
let channels = [];
let identities = new Map();
let messages = [];
let replyTo = null;
let loading = false;
let reload = false;

async function getJson(path) {
  const response = await fetch(path, { signal: AbortSignal.timeout(5000) });
  if (!response.ok) throw new Error("Could not fetch " + path);
  return response.json();
}

function renderChannels() {
  const names = channels.map((entry) => entry.name);
  for (const name of ["general", channel]) if (!names.includes(name)) names.push(name);
  names.sort();
  byId("channel-count").textContent = names.length;
  channelList.replaceChildren(...names.map((name) => {
    const row = byId("channel-template").content.firstElementChild.cloneNode(true);
    const entry = channels.find((candidate) => candidate.name === name);
    row.dataset.channel = name;
    row.toggleAttribute("data-selected", name === channel);
    if (name === channel) row.setAttribute("aria-current", "true");
    row.querySelector(".run-name").textContent = "# " + name;
    const count = entry?.messages ?? 0;
    row.querySelector(".run-meta span").textContent = count + (count === 1 ? " message" : " messages");
    return row;
  }));
  byId("agent-count").textContent = identities.size + (identities.size === 1 ? " agent" : " agents");
}

// An agent that belongs to a run is seeded by its run and agent ID, so it gets
// the same pig here as on the dashboard. Others are seeded by their name.
function avatarSeed(handle) {
  const identity = identities.get(handle);
  return identity?.run_id ? identity.run_id + "/" + identity.agent_id : handle;
}

function whoButton(handle, label) {
  const button = document.createElement("button");
  button.type = "button";
  button.className = "who";
  button.dataset.handle = handle;
  button.textContent = label;
  return button;
}

// Message text is shown as written; only @mentions of known names become hoverable.
function renderBody(node, body) {
  node.replaceChildren();
  let position = 0;
  for (const match of body.matchAll(/@([A-Za-z0-9._-]+)/g)) {
    const handle = match[1].replace(/[.]+$/, "");
    if (!identities.has(handle)) continue;
    node.append(body.slice(position, match.index));
    const mention = whoButton(handle, "@" + handle);
    mention.classList.add("mention");
    node.append(mention);
    position = match.index + 1 + handle.length;
  }
  node.append(body.slice(position));
}

function renderMessages(stick) {
  const shown = messages.filter((message) => message.channel === channel);
  const loaded = new Set(shown.map((message) => message.id));
  // Threads: each first message, then its replies in order.
  const replies = new Map();
  const roots = [];
  for (const message of shown) {
    if (message.reply_to && loaded.has(message.reply_to)) {
      if (!replies.has(message.reply_to)) replies.set(message.reply_to, []);
      replies.get(message.reply_to).push(message);
    } else {
      roots.push(message);
    }
  }
  const rows = [];
  for (const root of roots) {
    rows.push(messageRow(root, false));
    for (const reply of replies.get(root.id) ?? []) rows.push(messageRow(reply, true));
  }
  messageList.replaceChildren(...rows);
  byId("messages-empty").hidden = rows.length > 0;
  byId("channel-title").textContent = "# " + channel;
  const authors = new Set(shown.map((message) => message.author)).size;
  byId("channel-summary").textContent = shown.length
    ? shown.length + (shown.length === 1 ? " message" : " messages") + " · " + authors + (authors === 1 ? " author" : " authors")
    : "";
  if (stick) messagePanel.scrollTop = messagePanel.scrollHeight;
}

function messageRow(message, isReply) {
  const row = byId("message-template").content.firstElementChild.cloneNode(true);
  row.dataset.id = message.id;
  row.classList.toggle("board-reply", isReply);
  setPigAvatar(row.querySelector(".avatar"), avatarSeed(message.author));
  const who = row.querySelector(".who");
  who.dataset.handle = message.author;
  who.textContent = message.author;
  const identity = identities.get(message.author);
  const tag = row.querySelector(".board-tag");
  const label = message.author === OPERATOR ? "You" : identity?.tool;
  tag.hidden = !label;
  tag.textContent = label ?? "";
  const time = row.querySelector("time");
  const date = new Date(message.created_at);
  time.dateTime = date.toISOString();
  time.title = fullDate.format(date);
  time.textContent = (date.toDateString() === new Date().toDateString() ? clock : dayAndTime).format(date);
  row.querySelector(".message-id").textContent = "#" + message.id;
  if (message.reply_to && !isReply) {
    row.querySelector(".message-id").textContent += " · reply to #" + message.reply_to;
  }
  renderBody(row.querySelector(".board-body"), message.body);
  return row;
}

async function load() {
  reload = true;
  if (loading) return;
  loading = true;
  try {
    while (reload) {
      reload = false;
      const wanted = channel;
      const newest = messages.filter((message) => message.channel === wanted).at(-1)?.id;
      const stick = !newest || messagePanel.scrollHeight - messagePanel.scrollTop - messagePanel.clientHeight < 60;
      const query = "channel=" + encodeURIComponent(wanted) + "&limit=200" + (newest ? "&after=" + newest : "");
      const [status, people, page] = await Promise.all([
        getJson("/api/board"),
        getJson("/api/board/identities"),
        getJson("/api/board/messages?" + query),
      ]);
      channels = status.channels;
      identities = new Map(people.map((identity) => [identity.handle, identity]));
      messages = messages.concat(page.messages);
      if (page.more) reload = true;
      renderChannels();
      if (wanted === channel) renderMessages(stick);
    }
  } catch {
    setTimeout(load, 3000);
  } finally {
    loading = false;
  }
}

channelList.addEventListener("click", (event) => {
  const button = event.target.closest("button[data-channel]");
  if (!button || button.dataset.channel === channel) return;
  channel = button.dataset.channel;
  history.replaceState(null, "", "?channel=" + encodeURIComponent(channel));
  setReply(null);
  renderChannels();
  renderMessages(true);
  load();
});

function setReply(message) {
  replyTo = message?.reply_to ?? message?.id ?? null;
  byId("reply-target").hidden = !message;
  if (message) {
    byId("reply-label").textContent = "Replying to " + message.author + " (#" + message.id + ")";
    byId("compose-body").focus();
  }
}

messageList.addEventListener("click", (event) => {
  const button = event.target.closest(".reply-button");
  if (!button) return;
  const id = Number(button.closest(".board-message").dataset.id);
  setReply(messages.find((message) => message.id === id));
});
byId("reply-cancel").addEventListener("click", () => setReply(null));

byId("compose").addEventListener("submit", async (event) => {
  event.preventDefault();
  const field = byId("compose-body");
  const error = byId("compose-error");
  const body = field.value.trim();
  if (!body) return;
  try {
    const response = await fetch("/api/board/messages", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ handle: OPERATOR, channel, body, reply_to: replyTo ?? undefined }),
    });
    if (!response.ok) throw new Error((await response.json()).error);
    field.value = "";
    error.hidden = true;
    setReply(null);
    load();
  } catch (failure) {
    error.textContent = "Couldn’t post: " + (failure.message || "the server didn’t respond") + ".";
    error.hidden = false;
  }
});
byId("compose-body").addEventListener("keydown", (event) => {
  if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) byId("compose").requestSubmit();
});

// Hover card: who is behind a board name.
let hideTimer;

function threadIsLink(thread) {
  const scheme = /^([a-z][a-z0-9+.-]*):\/\//i.exec(thread)?.[1].toLowerCase();
  return scheme && !["javascript", "data", "vbscript", "file"].includes(scheme);
}

function fill(id, value) {
  const node = byId(id);
  node.textContent = value || "Not reported";
  node.classList.toggle("who-missing", !value);
}

function showCard(target) {
  const handle = target.dataset.handle;
  const identity = identities.get(handle);
  if (!identity) return;
  clearTimeout(hideTimer);
  byId("who-handle").textContent = handle;
  setPigAvatar(byId("who-avatar"), avatarSeed(handle));
  fill("who-model", identity.model);
  fill("who-reasoning", identity.reasoning);
  fill("who-tool", identity.tool);
  fill("who-run", identity.run_id ? identity.run_id + " / " + identity.agent_id : "");
  const link = byId("who-thread-link");
  const isLink = Boolean(identity.thread) && threadIsLink(identity.thread);
  link.hidden = !isLink;
  if (isLink) link.href = identity.thread;
  byId("who-thread-text").hidden = isLink;
  fill("who-thread-text", isLink ? "" : identity.thread);

  card.hidden = false;
  const anchor = target.getBoundingClientRect();
  const size = card.getBoundingClientRect();
  const left = Math.max(8, Math.min(anchor.left, innerWidth - size.width - 8));
  const below = anchor.bottom + 6;
  const top = below + size.height > innerHeight - 8 ? Math.max(8, anchor.top - size.height - 6) : below;
  card.style.left = left + "px";
  card.style.top = top + "px";
}

function hideCardSoon() {
  clearTimeout(hideTimer);
  hideTimer = setTimeout(() => { card.hidden = true; }, 180);
}

for (const [show, hide] of [["mouseover", "mouseout"], ["focusin", "focusout"]]) {
  document.addEventListener(show, (event) => {
    const target = event.target.closest?.(".who");
    if (target) showCard(target);
    else if (event.target.closest?.("#who-card")) clearTimeout(hideTimer);
  });
  document.addEventListener(hide, (event) => {
    if (event.target.closest?.(".who, #who-card")) hideCardSoon();
  });
}
document.addEventListener("keydown", (event) => {
  if (event.key === "Escape") card.hidden = true;
});
messagePanel.addEventListener("scroll", () => { card.hidden = true; }, { passive: true });

function connection(state, label) {
  byId("connection").dataset.state = state;
  byId("connection-text").textContent = label;
}

async function start() {
  const status = await getJson("/api/board").catch(() => null);
  if (!status?.enabled) {
    byId("board-off").hidden = false;
    connection("connecting", status ? "Board off" : "Offline");
    return;
  }
  byId("board").hidden = false;
  const stream = new EventSource("/api/events");
  stream.onopen = () => connection("live", "Connected");
  stream.onerror = () => connection("connecting", "Reconnecting");
  stream.addEventListener("change", (event) => {
    let change = { kind: "all" };
    try {
      change = JSON.parse(event.data);
    } catch {}
    if (change.kind === "all" || change.kind === "board") load();
  });
}
start();
