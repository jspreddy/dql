// The AI page: what agents can reach, in one place. It shows the MCP server's state, the agents
// connected to it, their access requests, the grants, and what they read. It calls the same
// endpoints as the MCP menu and the grant panel, which stay as they are.

import { noteCard } from "./note-card.js";

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;

/** "just now", "40 s ago", "5 min ago", "2 h ago", or a date for anything older than a day. */
export function relativeTime(ms, now = Date.now()) {
  if (typeof ms !== "number" || !Number.isFinite(ms) || ms <= 0) return "";
  const gap = Math.max(0, now - ms);
  if (gap < 5_000) return "just now";
  if (gap < MINUTE) return `${Math.floor(gap / 1000)} s ago`;
  if (gap < HOUR) return `${Math.floor(gap / MINUTE)} min ago`;
  if (gap < 24 * HOUR) return `${Math.floor(gap / HOUR)} h ago`;
  return new Date(ms).toLocaleDateString(undefined, { year: "numeric", month: "short", day: "numeric" });
}

/** The chat an agent's events go to: its name, or its session when it gave none. */
export function chatKey(client) {
  if (client && client.agent) return `agent:${client.agent}`;
  return `session:${client?.id || ""}`;
}

/**
 * The left pane's list: every chat, plus each connected agent that has no chat yet. Each item
 * has the chat's events and the agents connected to it now. Newest activity first; a chat with
 * a connected agent counts its connection as activity.
 */
export function agentItems(chats, clients) {
  const items = new Map();
  for (const chat of Array.isArray(chats) ? chats : []) {
    items.set(chat.key, { ...chat, events: Array.isArray(chat.events) ? chat.events : [], online: [] });
  }
  for (const client of agentRows(clients)) {
    const key = chatKey(client);
    if (!items.has(key)) {
      const name = client.agent || `Unnamed agent (${client.label || "M"})`;
      items.set(key, { key, name, shared: false, last_at: 0, events: [], online: [] });
    }
    items.get(key).online.push(client);
  }
  const activity = (item) =>
    Math.max(item.last_at || 0, ...item.online.map((client) => client.last_seen || client.connected_at || 0));
  return [...items.values()].sort((a, b) => activity(b) - activity(a));
}

/** The MCP agents in a presence roster, oldest connection first. */
export function agentRows(clients) {
  return (Array.isArray(clients) ? clients : [])
    .filter((client) => client && client.kind === "mcp")
    .slice()
    .sort((a, b) => (a.connected_at || 0) - (b.connected_at || 0));
}

/** Labels of agents with a request still waiting, such as "M1". */
export function waitingLabels(requests) {
  const waiting = new Set();
  for (const request of Array.isArray(requests) ? requests : []) {
    if (!request || request.status === "done") continue;
    waiting.add(request.label || "M");
  }
  return waiting;
}

/** What one timeline event says, and who says it: the agent, the person, or dqlrs. */
export function describeEvent(event) {
  const rows = Number(event.rows) || 0;
  switch (event.kind) {
    case "request":
      return { side: "agent", title: "Asked for read access", tone: "ask" };
    case "ran":
      return { side: "you", title: `You ran it: ${rows} ${rows === 1 ? "row" : "rows"}`, tone: "ran" };
    case "granted":
      return { side: "you", title: event.request ? "You granted it" : "Granted in a .dql run", tone: "ok" };
    case "denied":
      return { side: "you", title: "You denied it", tone: "no" };
    case "revoked":
      return { side: "you", title: "Read access revoked", tone: "no" };
    case "refused":
      return { side: "system", title: "dqlrs refused it", tone: "no" };
    default:
      return { side: "system", title: String(event.kind || "event"), tone: "" };
  }
}

/** A clock time for today's events, or a date and time for older ones. */
export function eventTime(ms, now = Date.now()) {
  if (typeof ms !== "number" || !Number.isFinite(ms) || ms <= 0) return "";
  const at = new Date(ms);
  const today = new Date(now).toDateString() === at.toDateString();
  const time = at.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
  if (today) return time;
  return `${at.toLocaleDateString(undefined, { month: "short", day: "numeric" })}, ${time}`;
}

function el(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}


/**
 * Wire the AI page: agents in the left nav, the selected agent's timeline in the middle, and the
 * MCP server, grants and reads on the right. `deps`:
 * - `api(path, options)`: the app's fetch helper.
 * - `reportError(error)`.
 * - `renderGrantRequest(request)`: the grant panel's request block (Run, Grant, Deny).
 * - `highlightQuery(text)`: a highlighted DQL block, as the grant panel shows it.
 * - `setMcpEnabled(enabled)`: turn MCP on or off; resolves to the new state.
 * - `openMcpSetup()`: open the MCP menu, which holds the config and the token.
 * - `reads()`: the agent reads seen in this window.
 */
export function attachAiPage(deps) {
  const view = document.querySelector("#ai-view");
  const nav = document.querySelector("#ai-nav-list");
  const navNote = document.querySelector("#ai-nav-note");
  const head = document.querySelector("#ai-chat-head");
  const log = document.querySelector("#ai-chat-log");
  const decide = document.querySelector("#ai-chat-decide");
  const switchInput = document.querySelector("#ai-mcp-switch");
  const stateText = document.querySelector("#ai-mcp-state");
  const url = document.querySelector("#ai-mcp-url");
  const exposure = document.querySelector("#ai-mcp-exposure");
  const exposureList = document.querySelector("#ai-mcp-exposure-list");
  const exposureHint = document.querySelector("#ai-mcp-exposure-hint");
  const grantsBody = document.querySelector("#ai-grants-body");
  const grantsCount = document.querySelector("#ai-grants-count");
  const readsBody = document.querySelector("#ai-reads-body");
  const readsCount = document.querySelector("#ai-reads-count");
  const stored = document.querySelector("#ai-chats-stored");
  const tabCount = document.querySelector("#mode-ai-count");
  const tab = document.querySelector("#mode-ai");

  let clients = [];
  const access = { requests: [], grants: [] };
  let chats = [];
  let selected = "";
  let timer = 0;

  const visible = () => !view.classList.contains("hidden");

  function pendingRequests() {
    return (Array.isArray(access.requests) ? access.requests : []).filter(
      (request) => request && request.status !== "done",
    );
  }

  function paintEnabled(enabled) {
    switchInput.checked = enabled;
    stateText.textContent = enabled ? "On" : "Off";
    stateText.dataset.state = enabled ? "on" : "off";
  }

  function paintStatus(info) {
    paintEnabled(Boolean(info.enabled));
    url.textContent = info.url || "";
    const items = Array.isArray(info.exposure) ? info.exposure : [];
    exposureList.replaceChildren(
      ...items.map((item) => {
        const row = el("li", "", item.detail);
        row.dataset.kind = item.kind;
        return row;
      }),
    );
    exposureHint.textContent = info.exposure_hint || "";
    exposure.hidden = items.length === 0;
  }

  function paintAgents() {
    const items = agentItems(chats, clients);
    const waiting = new Set(pendingRequests().map((request) => request.id));
    if (!items.some((item) => item.key === selected)) selected = items[0]?.key || "";
    const now = Date.now();
    nav.replaceChildren();
    for (const item of items) {
      const last = item.events[item.events.length - 1];
      const button = el("button", "ai-nav-item");
      button.type = "button";
      button.role = "option";
      button.dataset.key = item.key;
      button.dataset.testid = "ai-chat-item";
      button.setAttribute("aria-selected", item.key === selected ? "true" : "false");
      const avatar = el("span", "ai-agent", item.shared ? "#" : item.online[0]?.label || lastLabel(item) || "M");
      avatar.style.background = item.shared ? "var(--muted-2)" : item.online[0]?.color || "var(--muted-2)";
      const dot = el("span", `ai-online${item.online.length ? " is-on" : ""}`);
      dot.title = item.online.length ? "Connected" : "Not connected";
      avatar.append(dot);
      const text = el("span", "ai-nav-text");
      const top = el("span", "ai-nav-top");
      const when = item.last_at || item.online[0]?.connected_at || 0;
      top.append(el("span", "ai-nav-name", item.name || "Agent"), el("span", "ai-nav-when", relativeTime(when, now)));
      const preview = last
        ? describeEvent(last).title
        : item.online.length
          ? "Connected, no requests yet"
          : "";
      text.append(top, el("span", "ai-nav-preview", preview));
      button.append(avatar, text);
      if (item.events.some((event) => event.kind === "request" && waiting.has(event.request))) {
        button.append(el("span", "mode-count ai-nav-count", "!"));
        button.setAttribute("aria-label", `${item.name}, waiting for you`);
      }
      button.addEventListener("click", () => {
        selected = item.key;
        paintAgents();
      });
      nav.append(button);
    }
    const online = agentRows(clients).length;
    navNote.textContent = items.length
      ? `${online} connected. An agent drops off after a minute without a request.`
      : "No agents yet. Connect one with Agent setup on the right.";
    paintChat(items.find((item) => item.key === selected), waiting, now);
  }

  function lastLabel(item) {
    for (let i = item.events.length - 1; i >= 0; i -= 1) if (item.events[i].label) return item.events[i].label;
    return "";
  }

  function paintChat(item, waiting, now) {
    head.replaceChildren();
    log.replaceChildren();
    decide.replaceChildren();
    decide.hidden = true;
    if (!item) {
      head.append(el("span", "ai-chat-title", "Agents"));
      log.append(el("p", "ai-empty", "When an agent connects or asks for access, its timeline opens here."));
      return;
    }
    const title = el("span", "ai-chat-titles");
    title.append(el("span", "ai-chat-title", item.name || "Agent"));
    let detail = "";
    if (item.shared) detail = "Grants made by running .dql files, readable by every agent";
    else if (item.online.length) {
      const client = item.online[0];
      detail = `${client.label} · connected ${relativeTime(client.connected_at, now)} · last active ${relativeTime(client.last_seen, now)}`;
    } else {
      const label = lastLabel(item);
      detail = label ? `Not connected · last seen as ${label}` : "Not connected";
    }
    title.append(el("span", "ai-meta ai-chat-detail-line", detail));
    head.append(title);
    if (!item.events.length) {
      log.append(el("p", "ai-empty", "No requests from this agent yet."));
    }
    for (const event of item.events) log.append(eventCard(event, waiting, now));
    // Requests still waiting go at the foot, where a reply would be typed in a chat.
    const ids = new Set(item.events.filter((event) => event.kind === "request").map((event) => event.request));
    const mine = pendingRequests().filter((request) => ids.has(request.id));
    if (mine.length) {
      decide.hidden = false;
      decide.append(el("p", "ai-label", mine.length === 1 ? "Needs your decision" : `${mine.length} need your decision`));
      for (const request of mine) decide.append(deps.renderGrantRequest(request));
    }
    log.scrollTop = log.scrollHeight;
  }

  function eventCard(event, waiting, now) {
    const told = describeEvent(event);
    const row = el("div", `ai-msg is-${told.side}`);
    row.dataset.kind = event.kind || "";
    row.dataset.testid = "ai-chat-event";
    const card = el("div", `ai-msg-card tone-${told.tone || "plain"}`);
    const meta = el("div", "ai-msg-meta");
    const who = told.side === "agent" ? event.label || "Agent" : told.side === "you" ? "You" : "dqlrs";
    meta.append(el("span", "ai-msg-who", who), el("span", "", eventTime(event.at, now)));
    if (event.request) meta.append(el("span", "", event.request));
    card.append(meta, el("p", "ai-msg-title", told.title));
    if (event.kind === "request" && event.query) {
      card.append(deps.highlightQuery(event.query));
      if (waiting.has(event.request)) card.append(el("span", "ai-pill is-waiting", "Waiting for you"));
    }
    if (event.kind === "ran" && event.line) {
      const clear = String(event.line).startsWith("No sensitive");
      card.append(noteCard(event.line, clear ? "info" : "alert"));
    }
    if (event.table) {
      const line = el("p", "ai-msg-line");
      line.append("Temp table ", el("code", "ai-code", event.table));
      card.append(line);
    }
    if (event.kind === "refused" && event.reason) card.append(el("p", "ai-msg-line", event.reason));
    row.append(card);
    return row;
  }

  function paintGrants() {
    const grants = Array.isArray(access.grants) ? access.grants : [];
    grantsCount.textContent = String(grants.length);
    grantsBody.replaceChildren();
    if (!grants.length) {
      grantsBody.append(el("p", "ai-empty", "No grants. Grant a request, or run GRANT MCP READ ON TEMPTABLE name."));
      return;
    }
    const list = el("ul", "ai-list");
    list.dataset.testid = "ai-grants-list";
    for (const grant of grants) {
      const row = el("li");
      row.append(el("code", "ai-code", grant.table || ""), el("span", "ai-meta", `${grant.access || "MCP read"} · ${grant.granted || ""}`));
      list.append(row);
    }
    grantsBody.append(list, el("p", "ai-meta", "Revoke with REVOKE MCP READ ON TEMPTABLE name."));
  }

  function paintReads() {
    const reads = deps.reads();
    readsCount.textContent = String(reads.length);
    readsBody.replaceChildren();
    if (!reads.length) {
      readsBody.append(el("p", "ai-empty", "No agent reads since this window opened."));
      return;
    }
    const list = el("ul", "ai-list");
    for (const read of reads.slice().reverse()) list.append(el("li", "", read.result?.message || read.query || ""));
    readsBody.append(list);
  }

  function paintTabCount() {
    const pending = pendingRequests().length;
    tabCount.textContent = pending ? String(pending) : "";
    tabCount.hidden = pending === 0;
    tab.setAttribute("aria-label", pending ? `AI, ${pending} access ${pending === 1 ? "request" : "requests"}` : "AI");
  }

  async function loadChats() {
    const payload = await deps.api("/api/agent-chats");
    chats = Array.isArray(payload.chats) ? payload.chats : [];
    stored.textContent =
      payload.stored === "disk"
        ? "Each agent's timeline is stored encrypted in this workspace's cache, per connection, keeping its newest 500 events."
        : "Kept in memory for this run: the cache is locked or off. It is saved once the cache unlocks.";
    paintAgents();
  }

  async function refresh() {
    const [info, payload, roster] = await Promise.all([
      deps.api("/api/mcp"),
      deps.api("/api/mcp-access"),
      deps.api("/api/presence"),
    ]);
    paintStatus(info);
    clients = Array.isArray(roster.clients) ? roster.clients : [];
    setAccess(payload, { reload: false });
    paintReads();
    await loadChats();
  }

  function setClients(next) {
    clients = Array.isArray(next) ? next : [];
    if (visible()) paintAgents();
  }

  function setAccess(payload, { reload = true } = {}) {
    if (Array.isArray(payload.requests)) access.requests = payload.requests;
    if (Array.isArray(payload.grants)) access.grants = payload.grants;
    paintTabCount();
    if (!visible()) return;
    paintGrants();
    paintAgents();
    // Each request, run, grant or deny adds to a timeline.
    if (reload) loadChats().catch((error) => deps.reportError(error));
  }

  function show() {
    refresh().catch((error) => deps.reportError(error));
    clearInterval(timer);
    // Last-active times move; the roster event only fires when an agent comes or goes.
    timer = setInterval(() => {
      deps
        .api("/api/presence")
        .then((roster) => setClients(roster.clients || []))
        .catch(() => {});
    }, 10_000);
  }

  function hide() {
    clearInterval(timer);
    timer = 0;
  }

  switchInput.addEventListener("change", async () => {
    const enabled = switchInput.checked;
    switchInput.disabled = true;
    try {
      paintEnabled(await deps.setMcpEnabled(enabled));
    } catch (error) {
      paintEnabled(!enabled);
      deps.reportError(error);
    } finally {
      switchInput.disabled = false;
    }
  });
  document.querySelector("#ai-mcp-setup").addEventListener("click", (event) => {
    event.stopPropagation();
    deps.openMcpSetup();
  });

  return {
    show,
    hide,
    visible,
    paintEnabled,
    setClients,
    setAccess,
    paintReads: () => {
      if (visible()) paintReads();
    },
    refresh: () => (visible() ? refresh() : Promise.resolve()),
  };
}
