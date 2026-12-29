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

function table(headers, rows, testid) {
  const wrap = el("div", "ai-table-wrap");
  const grid = el("table", "ai-table");
  if (testid) grid.dataset.testid = testid;
  const head = el("thead");
  const headRow = el("tr");
  for (const name of headers) headRow.append(el("th", "", name));
  head.append(headRow);
  const body = el("tbody");
  for (const cells of rows) {
    const row = el("tr");
    for (const cell of cells) {
      const td = el("td");
      if (cell instanceof Node) td.append(cell);
      else td.textContent = cell;
      row.append(td);
    }
    body.append(row);
  }
  grid.append(head, body);
  wrap.append(grid);
  return wrap;
}

/**
 * Wire the AI page. `deps`:
 * - `api(path, options)`: the app's fetch helper.
 * - `reportError(error)`.
 * - `renderGrantRequest(request)`: the grant panel's request block (Run, Grant, Deny).
 * - `setMcpEnabled(enabled)`: turn MCP on or off; resolves to the new state.
 * - `openMcpSetup()`: open the MCP menu, which holds the config and the token.
 * - `reads()`: the agent reads seen in this window.
 * - `highlightQuery(text)`: a highlighted DQL block, as the grant panel shows it.
 */
export function attachAiPage(deps) {
  const view = document.querySelector("#ai-view");
  const switchInput = document.querySelector("#ai-mcp-switch");
  const stateText = document.querySelector("#ai-mcp-state");
  const url = document.querySelector("#ai-mcp-url");
  const exposure = document.querySelector("#ai-mcp-exposure");
  const exposureList = document.querySelector("#ai-mcp-exposure-list");
  const exposureHint = document.querySelector("#ai-mcp-exposure-hint");
  const connections = document.querySelector("#ai-connections-body");
  const connectionsCount = document.querySelector("#ai-connections-count");
  const requestsBody = document.querySelector("#ai-requests-body");
  const requestsCount = document.querySelector("#ai-requests-count");
  const grantsBody = document.querySelector("#ai-grants-body");
  const grantsCount = document.querySelector("#ai-grants-count");
  const readsBody = document.querySelector("#ai-reads-body");
  const readsCount = document.querySelector("#ai-reads-count");
  const tabCount = document.querySelector("#mode-ai-count");
  const chatList = document.querySelector("#ai-chat-list");
  const chatDetail = document.querySelector("#ai-chat-detail");
  const chatsCount = document.querySelector("#ai-chats-count");
  const chatsStored = document.querySelector("#ai-chats-stored");
  const tab = document.querySelector("#mode-ai");

  let clients = [];
  const access = { requests: [], grants: [] };
  let timer = 0;
  let chats = [];
  let stored = "memory";
  let selectedChat = "";

  const visible = () => !view.classList.contains("hidden");

  function paintEnabled(enabled) {
    switchInput.checked = enabled;
    stateText.textContent = enabled ? "On" : "Off";
    stateText.dataset.state = enabled ? "on" : "off";
  }

  function paintStatus(info) {
    paintEnabled(Boolean(info.enabled));
    url.textContent = info.url || "";
    const items = Array.isArray(info.exposure) ? info.exposure : [];
    exposureList.replaceChildren(...items.map((item) => {
      const row = el("li", "", item.detail);
      row.dataset.kind = item.kind;
      return row;
    }));
    exposureHint.textContent = info.exposure_hint || "";
    exposure.hidden = items.length === 0;
  }

  function paintConnections() {
    const agents = agentRows(clients);
    const waiting = waitingLabels(access.requests);
    const web = clients.filter((client) => client && client.kind !== "mcp").length;
    connectionsCount.textContent = String(agents.length);
    connections.replaceChildren();
    if (!agents.length) {
      connections.append(el("p", "ai-empty", "No agents connected."));
    } else {
      const now = Date.now();
      const rows = agents.map((agent) => {
        const badge = el("span", "ai-agent", agent.label || "M");
        badge.style.background = agent.color || "var(--muted-2)";
        const status = waiting.has(agent.label || "M")
          ? el("span", "ai-pill is-waiting", "Access requested")
          : el("span", "ai-pill", "Connected");
        return [
          badge,
          agent.agent || "Unnamed agent",
          relativeTime(agent.connected_at, now),
          relativeTime(agent.last_seen, now),
          status,
        ];
      });
      connections.append(table(["Agent", "Client", "Connected", "Last active", "Status"], rows, "ai-connections-table"));
    }
    const note = el(
      "p",
      "ai-meta",
      `${web} ${web === 1 ? "web window" : "web windows"} open. An agent drops off this list after a minute without a request.`,
    );
    connections.append(note);
  }

  function paintRequests() {
    const requests = Array.isArray(access.requests) ? access.requests : [];
    const pending = requests.filter((request) => request && request.status !== "done");
    requestsCount.textContent = String(pending.length);
    requestsBody.replaceChildren();
    if (!requests.length) {
      requestsBody.append(el("p", "ai-empty", "No pending requests."));
      return;
    }
    for (const request of requests) requestsBody.append(deps.renderGrantRequest(request));
  }

  function paintGrants() {
    const grants = Array.isArray(access.grants) ? access.grants : [];
    grantsCount.textContent = String(grants.length);
    grantsBody.replaceChildren();
    if (!grants.length) {
      grantsBody.append(el("p", "ai-empty", "No grants yet. Grant a request, or run GRANT MCP READ ON TEMPTABLE name."));
      return;
    }
    const rows = grants.map((grant) => {
      const name = el("code", "ai-code", grant.table || "");
      return [name, grant.access || "MCP read", grant.granted || ""];
    });
    grantsBody.append(table(["Temp table", "Access", "Granted"], rows, "ai-grants-table"));
    grantsBody.append(el("p", "ai-meta", "Revoke with REVOKE MCP READ ON TEMPTABLE name in a .dql file."));
  }

  function paintReads() {
    const reads = deps.reads();
    readsCount.textContent = String(reads.length);
    readsBody.replaceChildren();
    if (!reads.length) {
      readsBody.append(el("p", "ai-empty", "No agent reads since this window opened."));
      return;
    }
    const rows = reads
      .slice()
      .reverse()
      .map((read) => [read.result?.message || read.query || ""]);
    readsBody.append(table(["Read"], rows, "ai-reads-table"));
  }

  // A request still waiting for the person, by request id.
  function pendingIds() {
    return new Set(
      (Array.isArray(access.requests) ? access.requests : [])
        .filter((request) => request && request.status !== "done")
        .map((request) => request.id),
    );
  }

  function paintChats() {
    chatsCount.textContent = String(chats.length);
    chatsStored.textContent =
      stored === "disk"
        ? "Stored encrypted in this workspace's cache."
        : "Kept in memory for this run: the cache is locked or off.";
    if (!chats.some((chat) => chat.key === selectedChat)) selectedChat = chats[0]?.key || "";
    chatList.replaceChildren();
    if (!chats.length) {
      chatList.append(el("p", "ai-empty", "No agent has asked for access yet."));
      chatDetail.replaceChildren(el("p", "ai-empty", "Requests, decisions, grants and revokes show up here."));
      return;
    }
    const waiting = pendingIds();
    const now = Date.now();
    for (const chat of chats) {
      const events = Array.isArray(chat.events) ? chat.events : [];
      const last = events[events.length - 1];
      const item = el("button", "ai-chat-item");
      item.type = "button";
      item.role = "option";
      item.dataset.key = chat.key;
      item.dataset.testid = "ai-chat-item";
      item.setAttribute("aria-selected", chat.key === selectedChat ? "true" : "false");
      const top = el("span", "ai-chat-item-top");
      top.append(el("span", "ai-chat-name", chat.name || "Agent"), el("span", "ai-chat-when", relativeTime(chat.last_at, now)));
      const preview = el("span", "ai-chat-preview", last ? describeEvent(last).title : "");
      item.append(top, preview);
      if (events.some((event) => event.kind === "request" && waiting.has(event.request))) {
        item.append(el("span", "ai-pill is-waiting", "Waiting for you"));
      }
      item.addEventListener("click", () => {
        selectedChat = chat.key;
        paintChats();
      });
      chatList.append(item);
    }
    paintChatDetail(chats.find((chat) => chat.key === selectedChat), waiting, now);
  }

  function paintChatDetail(chat, waiting, now) {
    chatDetail.replaceChildren();
    if (!chat) return;
    const head = el("div", "ai-chat-head");
    const labels = [...new Set((chat.events || []).map((event) => event.label).filter(Boolean))];
    head.append(
      el("span", "ai-chat-title", chat.name || "Agent"),
      el("span", "ai-meta", chat.shared ? "Grants made by running .dql files, readable by every agent." : labels.length ? `Seen as ${labels.join(", ")}` : ""),
    );
    const log = el("div", "ai-chat-log");
    log.dataset.testid = "ai-chat-log";
    for (const event of chat.events || []) log.append(eventCard(event, waiting, now));
    chatDetail.append(head, log);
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
      if (waiting.has(event.request)) card.append(el("span", "ai-pill is-waiting", "Waiting for you: see Grant requests"));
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

  async function loadChats() {
    const payload = await deps.api("/api/agent-chats");
    chats = Array.isArray(payload.chats) ? payload.chats : [];
    stored = payload.stored || "memory";
    paintChats();
  }

  function paintTabCount() {
    const pending = (Array.isArray(access.requests) ? access.requests : []).filter(
      (request) => request && request.status !== "done",
    ).length;
    tabCount.textContent = pending ? String(pending) : "";
    tabCount.hidden = pending === 0;
    tab.setAttribute("aria-label", pending ? `AI, ${pending} access ${pending === 1 ? "request" : "requests"}` : "AI");
  }

  async function refresh() {
    const [info, payload, roster] = await Promise.all([
      deps.api("/api/mcp"),
      deps.api("/api/mcp-access"),
      deps.api("/api/presence"),
    ]);
    paintStatus(info);
    setAccess(payload);
    setClients(roster.clients || []);
    paintReads();
    await loadChats();
  }

  function setClients(next) {
    clients = Array.isArray(next) ? next : [];
    if (visible()) paintConnections();
  }

  function setAccess(payload) {
    if (Array.isArray(payload.requests)) access.requests = payload.requests;
    if (Array.isArray(payload.grants)) access.grants = payload.grants;
    paintTabCount();
    if (!visible()) return;
    paintRequests();
    paintGrants();
    paintConnections();
    // Each request, run, grant or deny adds to a timeline.
    loadChats().catch((error) => deps.reportError(error));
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
