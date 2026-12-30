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
    case "restart":
      return { side: "system", title: "dqlrs restarted", tone: "restart" };
    case "ran":
      return { side: "you", title: `Ran, ${rows} ${rows === 1 ? "row" : "rows"}`, tone: "ran" };
    case "granted": {
      const as = event.table ? `Granted as ${event.table}` : "Granted";
      return { side: "you", title: event.request ? as : `${as} in a .dql run`, tone: "ok" };
    }
    case "denied":
      return { side: "you", title: "Denied", tone: "no" };
    case "revoked":
      return { side: "you", title: event.table ? `Revoked ${event.table}` : "Revoked", tone: "no" };
    case "refused":
      return { side: "system", title: "Refused by dqlrs", tone: "no" };
    default:
      return { side: "system", title: String(event.kind || "event"), tone: "" };
  }
}

/**
 * One agent's events as timeline entries, newest first. Events about the same request share an
 * entry (its query, then what happened to it); events with no request stand alone. Request ids
 * start again at r1 when dqlrs restarts, so each request event opens a new entry, and later
 * events join the newest entry with their id.
 */
export function requestThreads(events) {
  const entries = [];
  const byRequest = new Map();
  for (const event of Array.isArray(events) ? events : []) {
    if (!event) continue;
    if (!event.request) {
      entries.push({ event, at: event.at || 0 });
      continue;
    }
    let thread = event.kind === "request" ? undefined : byRequest.get(event.request);
    if (!thread) {
      thread = { request: event.request, query: "", label: "", at: event.at || 0, events: [] };
      byRequest.set(event.request, thread);
      entries.push(thread);
    }
    if (event.kind === "request") {
      thread.query = event.query || thread.query;
      thread.label = event.label || thread.label;
      thread.at = event.at || thread.at;
    } else {
      thread.events.push(event);
    }
  }
  return entries.sort((a, b) => b.at - a.at);
}

/**
 * Where a request stands: waiting for you, or the last decision made on it. Grants live in
 * memory, so a grant made before a later restart (`restarts`: their times) has ended.
 */
export function threadStatus(thread, waiting, restarts = []) {
  if (waiting.has(thread.request)) return { key: "waiting", text: "Waiting for you" };
  for (let i = thread.events.length - 1; i >= 0; i -= 1) {
    const event = thread.events[i];
    switch (event.kind) {
      case "granted":
        if (restarts.some((at) => at > (event.at || 0))) return { key: "ended", text: "Ended by restart" };
        return { key: "granted", text: "Granted" };
      case "denied":
        return { key: "denied", text: "Denied" };
      case "revoked":
        return { key: "revoked", text: "Revoked" };
      case "refused":
        return { key: "refused", text: "Refused" };
      default:
    }
  }
  return { key: "open", text: "No decision" };
}

/**
 * The live grants that came from this agent's requests (or, for the shared chat, from .dql
 * runs): those whose temp table a granted event on its timeline names, newest first.
 */
export function agentGrants(events, grants) {
  const tables = new Set();
  for (const event of Array.isArray(events) ? events : []) {
    if (event && event.kind === "granted" && event.table) tables.add(event.table);
  }
  return (Array.isArray(grants) ? grants : [])
    .filter((grant) => grant && tables.has(grant.table))
    .sort((a, b) => String(b.granted || "").localeCompare(String(a.granted || "")));
}

/**
 * Consecutive events from the same sender (one agent label, the person, or dqlrs) as one chat
 * bubble each: `[{ side, who, events }]`, oldest first.
 */
export function chatGroups(events) {
  const groups = [];
  for (const event of Array.isArray(events) ? events : []) {
    if (!event) continue;
    if (event.kind === "restart") {
      groups.push({ side: "restart", who: "", events: [event] });
      continue;
    }
    const { side } = describeEvent(event);
    const who = side === "agent" ? event.label || "Agent" : side === "you" ? "You" : "dqlrs";
    const last = groups[groups.length - 1];
    if (last && last.side === side && last.who === who) last.events.push(event);
    else groups.push({ side, who, events: [event] });
  }
  return groups;
}

/**
 * For each Ran event, the grant or deny that followed it with a saved result:
 * `Map<ranEvent, { result, kind }>`. A new request with the same id (a later run) ends the
 * search, so a Ran is never matched with another run's decision.
 */
export function ranResults(events) {
  const found = new Map();
  const open = new Map();
  for (const event of Array.isArray(events) ? events : []) {
    if (!event || !event.request) continue;
    if (event.kind === "request") open.delete(event.request);
    else if (event.kind === "ran") open.set(event.request, event);
    else if (event.result && open.has(event.request)) {
      found.set(open.get(event.request), { result: event.result, kind: event.kind });
      open.delete(event.request);
    }
  }
  return found;
}

/** How long the middle pane must be left alone before new activity may move it. */
export const SCROLL_IDLE_MS = 2000;

/**
 * What a repaint does to the middle pane's scroll position: "latest" (a newly opened chat or
 * view, or something new while the pane has been left alone), "later" (something new while the
 * person is using the pane: move once they stop), or "keep".
 */
export function scrollPlan({ sameView, changed, idleMs }) {
  if (!sameView) return "latest";
  if (!changed) return "keep";
  return idleMs >= SCROLL_IDLE_MS ? "latest" : "later";
}

/** A short label for one step on a decided request's trail: the card already says the rest. */
export function stepLabel(event) {
  return describeEvent(event).title;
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
  // Saved Run results by id, from the decision events: the object, "loading", or null if gone.
  const savedResults = new Map();
  // The rows and check each request showed while it waited, by id and query, so a card keeps
  // them through a decision instead of blanking until the saved result loads.
  const shownRuns = new Map();
  // Chat result buttons opened, by saved result id.
  const openResults = new Set();
  let chats = [];
  let selected = "";
  // The middle pane's scroll: which chat and view it shows, what it last showed, and when the
  // person last touched it. Repaints keep the position; only something new moves it, and only
  // once the pane has been left alone for SCROLL_IDLE_MS.
  const center = log.closest(".ai-chat") || log;
  let shownView = "";
  let shownSignature = "";
  let lastTouch = 0;
  let jumpTimer = 0;
  let selfScroll = false;
  const touched = () => {
    lastTouch = Date.now();
  };
  for (const type of ["pointerdown", "wheel", "keydown", "focusin", "touchstart"]) {
    center.addEventListener(type, touched, { passive: true });
  }
  log.addEventListener(
    "scroll",
    () => {
      if (selfScroll) selfScroll = false;
      else touched();
    },
    { passive: true },
  );
  let timer = 0;
  const VIEW_KEY = "dqlrs.aiCenterView";
  let layout = "chat";
  try {
    const saved = localStorage.getItem(VIEW_KEY);
    if (saved === "timeline" || saved === "grants") layout = saved;
  } catch {
    // Storage can be off; the chat view is the default.
  }
  const viewToggle = buildViewToggle();
  // Grants opened for inspection, and the rows read so far, kept across repaints.
  const inspected = new Map();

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

  // Chat | Timeline | Grants, in the center pane's title bar. The choice is kept for the next visit.
  function buildViewToggle() {
    const group = el("span", "settings-segment ai-view-toggle");
    group.setAttribute("role", "radiogroup");
    group.setAttribute("aria-label", "Agent history view");
    group.dataset.testid = "ai-view-toggle";
    const choose = (value) => {
      layout = value;
      try {
        localStorage.setItem(VIEW_KEY, value);
      } catch {
        // Not kept across visits when storage is off.
      }
      paintAgents();
      group.querySelector(`[data-value="${value}"]`)?.focus();
    };
    const views = [
      ["chat", "Chat"],
      ["timeline", "Timeline"],
      ["grants", "Grants"],
    ];
    for (const [value, text] of views) {
      const button = el("button", "", text);
      button.type = "button";
      button.setAttribute("role", "radio");
      button.dataset.value = value;
      button.addEventListener("click", () => choose(value));
      button.addEventListener("keydown", (event) => {
        if (!["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"].includes(event.key)) return;
        event.preventDefault();
        const step = event.key === "ArrowLeft" || event.key === "ArrowUp" ? -1 : 1;
        const at = views.findIndex(([name]) => name === value);
        choose(views[(at + step + views.length) % views.length][0]);
      });
      group.append(button);
    }
    return group;
  }

  function paintViewToggle() {
    for (const button of viewToggle.querySelectorAll("button")) {
      const on = button.dataset.value === layout;
      button.setAttribute("aria-checked", on ? "true" : "false");
      button.tabIndex = on ? 0 : -1;
    }
  }

  function paintChat(item, waiting, now) {
    const keptScroll = log.scrollTop;
    paintCenter(item, waiting, now);
    const viewKey = `${item?.key || ""}|${layout}`;
    // What counts as new: this agent's events, and its requests' progress (a Run's rows).
    const ids = new Set((item?.events || []).map((event) => event.request).filter(Boolean));
    const mine = pendingRequests().filter((request) => ids.has(request.id));
    const progress = mine.map((request) => `${request.id}:${request.phase || ""}:${request.total ?? ""}`).join(",");
    const last = item?.events?.[item.events.length - 1];
    const signature = item ? `${item.events.length}|${last?.at || ""}|${progress}` : "";
    const plan = scrollPlan({
      sameView: viewKey === shownView,
      changed: signature !== shownSignature,
      idleMs: Date.now() - lastTouch,
    });
    shownView = viewKey;
    shownSignature = signature;
    if (plan === "latest") scrollToLatest();
    else {
      setScroll(keptScroll);
      if (plan === "later") jumpWhenIdle();
    }
  }

  function setScroll(top) {
    if (log.scrollTop === top) return;
    selfScroll = true;
    log.scrollTop = top;
  }

  // The newest end: the foot of the chat, the top of the timeline and grants.
  function scrollToLatest() {
    clearTimeout(jumpTimer);
    jumpTimer = 0;
    setScroll(layout === "chat" ? log.scrollHeight : 0);
  }

  function jumpWhenIdle() {
    clearTimeout(jumpTimer);
    const wait = SCROLL_IDLE_MS - (Date.now() - lastTouch);
    jumpTimer = setTimeout(() => {
      jumpTimer = 0;
      if (Date.now() - lastTouch >= SCROLL_IDLE_MS) scrollToLatest();
      else jumpWhenIdle();
    }, Math.max(wait, 50));
  }

  function paintCenter(item, waiting, now) {
    head.replaceChildren();
    log.replaceChildren();
    log.classList.toggle("is-timeline", layout !== "chat");
    decide.replaceChildren();
    decide.hidden = true;
    paintViewToggle();
    if (!item) {
      head.append(el("span", "ai-chat-title", "Agents"), viewToggle);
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
    head.append(title, viewToggle);
    if (layout === "grants") {
      paintGrantCards(item, now);
      return;
    }
    if (!item.events.length) {
      log.append(el("p", "ai-empty", "No requests from this agent yet."));
    }
    if (layout === "timeline") {
      paintTimeline(item, waiting, now);
      return;
    }
    // A grant or deny's result button shows the row count its Run reported.
    const ranRows = new Map();
    const ranResult = ranResults(item.events);
    for (const group of chatGroups(item.events)) {
      if (group.side === "restart") {
        log.append(restartBar(group.events[0], now));
        continue;
      }
      const row = el("div", `ai-msg is-${group.side}`);
      const card = el("div", "ai-msg-card");
      // The sender, once per bubble, as faint text above it on the bubble's own side.
      const from = el("div", "ai-msg-from", group.who);
      from.dataset.testid = "ai-msg-from";
      row.append(from);
      for (const event of group.events) {
        if (event.kind === "ran" && event.request) ranRows.set(event.request, Number(event.rows) || 0);
        card.append(eventPart(event, waiting, now, ranRows.get(event.request), ranResult.get(event)));
      }
      row.append(card);
      log.append(row);
    }
    // Requests still waiting go at the foot, where a reply would be typed in a chat.
    const ids = new Set(item.events.filter((event) => event.kind === "request").map((event) => event.request));
    const mine = pendingRequests().filter((request) => ids.has(request.id));
    if (mine.length) {
      decide.hidden = false;
      decide.append(el("p", "ai-label", mine.length === 1 ? "Needs your decision" : `${mine.length} need your decision`));
      for (const request of mine) decide.append(deps.renderGrantRequest(request));
    }
  }

  // Newest first: one full-width card per request, on a vertical line. A request still waiting
  // carries Run, its rows and Grant or Deny inside its card.
  function paintTimeline(item, waiting, now) {
    const restarts = item.events.filter((event) => event.kind === "restart").map((event) => event.at || 0);
    const pending = new Map(pendingRequests().map((request) => [request.id, request]));
    const list = el("ol", "ai-tl");
    for (const entry of requestThreads(item.events)) {
      const li = el("li", "ai-tl-item");
      const dot = el("span", "ai-tl-dot");
      li.append(dot);
      if (entry.event?.kind === "restart") {
        list.append(restartBar(entry.event, now, "li"));
        continue;
      }
      if (entry.event) {
        const told = describeEvent(entry.event);
        li.classList.add("is-event", `tone-${told.tone || "plain"}`);
        li.dataset.testid = "ai-tl-event";
        const card = el("div", "ai-tl-card is-compact");
        const top = el("div", "ai-tl-head");
        top.append(el("span", "ai-tl-title", told.title), el("span", "ai-tl-time", eventTime(entry.event.at, now)));
        card.append(top);
        li.append(card);
        list.append(li);
        continue;
      }
      const status = threadStatus(entry, waiting, restarts);
      li.classList.add(`is-${status.key}`);
      li.dataset.testid = "ai-tl-card";
      li.dataset.request = entry.request;
      li.dataset.status = status.key;
      const card = el("article", "ai-tl-card");
      const top = el("div", "ai-tl-head");
      const who = el("span", "ai-tl-who");
      // The request id sits in the card's dot on the timeline.
      dot.classList.add("has-id");
      dot.textContent = entry.request;
      dot.dataset.testid = "ai-request-id";
      dot.title = `Request ${entry.request}`;
      who.append(el("span", "ai-msg-who", entry.label || "Agent"), el("span", "", "asked for read access"));
      top.append(who, el("span", "ai-tl-time", eventTime(entry.at, now)), el("span", `ai-pill is-${status.key}`, status.text));
      card.append(top);
      const request = pending.get(entry.request);
      if (request) {
        card.append(deps.renderGrantRequest(request));
      } else {
        if (entry.query) card.append(deps.highlightQuery(entry.query));
        card.append(...decidedResult(entry, status));
        if (entry.events.length) card.append(stepTrail(entry.events, now));
      }
      li.append(card);
      list.append(li);
    }
    log.append(list);
  }

  // The agent's live grants, one card each, with the rows it can read a click away.
  function paintGrantCards(item, now) {
    const grants = agentGrants(item.events, access.grants);
    if (!grants.length) {
      log.append(
        el(
          "p",
          "ai-empty",
          item.shared ? "No live grants from .dql runs." : "This agent has no live grants. Grants you make show up here.",
        ),
      );
      return;
    }
    const list = el("div", "ai-grant-cards");
    for (const grant of grants) {
      const card = el("article", "ai-tl-card ai-grant-card");
      card.dataset.testid = "ai-grant-card";
      card.dataset.table = grant.table;
      const top = el("div", "ai-tl-head");
      const name = el("span", "ai-tl-who");
      name.append(el("code", "ai-code ai-grant-name", grant.table), el("span", "", grant.access || "MCP read"));
      const rows = Number(grant.rows) || 0;
      top.append(
        name,
        el("span", "ai-tl-time", eventTime(Date.parse(grant.granted), now)),
        el("span", "ai-pill is-granted", `${rows} ${rows === 1 ? "row" : "rows"}`),
      );
      card.append(top);
      if (grant.query) card.append(deps.highlightQuery(grant.query));
      if (grant.columns) {
        const columns = el("p", "ai-msg-line ai-grant-columns");
        columns.append(el("span", "ai-label", "Columns"), " ", grant.columns);
        card.append(columns);
      }
      const actions = el("div", "grant-actions");
      const open = inspected.has(grant.table);
      const inspect = el("button", "btn", open ? "Hide data" : "Inspect data");
      inspect.type = "button";
      inspect.setAttribute("aria-expanded", open ? "true" : "false");
      inspect.addEventListener("click", () => {
        if (inspected.has(grant.table)) inspected.delete(grant.table);
        else {
          inspected.set(grant.table, { rows: [], total: rows, next: 0 });
          loadGrantRows(grant.table).catch((error) => deps.reportError(error));
        }
        paintAgents();
      });
      actions.append(inspect);
      card.append(actions);
      const seen = inspected.get(grant.table);
      if (seen && seen.rows.length) {
        const data = el("div", "ai-grant-data");
        data.dataset.testid = "ai-grant-data";
        data.append(deps.renderGrantRows(seen.rows, seen.total));
        if (seen.next !== null && seen.next !== undefined && seen.next > 0) {
          const more = el("button", "btn", "Load more");
          more.type = "button";
          more.addEventListener("click", () => {
            more.disabled = true;
            loadGrantRows(grant.table).catch((error) => deps.reportError(error));
          });
          data.append(more);
        }
        card.append(data);
      } else if (seen) {
        card.append(el("p", "ai-empty", "Reading rows…"));
      }
      list.append(card);
    }
    log.append(list);
  }

  async function loadGrantRows(table) {
    const seen = inspected.get(table);
    if (!seen) return;
    const page = await deps.api("/api/mcp-access/rows", {
      method: "POST",
      body: { table, offset: seen.rows.length },
    });
    if (!inspected.has(table)) return;
    seen.rows = seen.rows.concat(Array.isArray(page.rows) ? page.rows : []);
    seen.total = Number(page.total) || seen.rows.length;
    seen.next = page.next_offset ?? null;
    if (visible()) paintAgents();
  }

  // What Run showed, kept after the decision: the check and the rows, read from the saved
  // result the grant or deny event points at. Without one, the check line from the timeline.
  function decidedResult(entry, status) {
    const decision = [...entry.events].reverse().find((event) => event.result);
    let kept = null;
    if (decision) {
      const saved = savedResults.get(decision.result);
      if (saved === undefined) loadSavedResult(decision.result);
      else if (saved && saved !== "loading") kept = saved;
    }
    // Until the saved copy arrives, show what the request showed while it waited.
    if (!kept) kept = shownRuns.get(`${entry.request}|${entry.query}`) || null;
    const parts = [];
    const block = resultRows(kept, status.key);
    if (block) parts.push(block);
    const line = kept?.classification?.line || [...entry.events].reverse().find((event) => event.kind === "ran")?.line;
    if (line) {
      const opaque = Array.isArray(kept?.classification?.opaque) && kept.classification.opaque.length > 0;
      const clear = String(line).startsWith("No sensitive") && !opaque;
      parts.push(noteCard(line, clear ? "info" : "alert"));
    }
    return parts;
  }

  // A saved result's rows, with a count that says whether the agent got them.
  function resultRows(kept, statusKey) {
    const rows = Array.isArray(kept?.rows) ? kept.rows : [];
    if (!rows.length) return null;
    const block = deps.renderGrantRows(rows, kept.total);
    block.classList.add("ai-tl-result");
    block.dataset.testid = "ai-tl-result";
    const count = block.querySelector("[data-testid='grant-row-count']");
    if (count && statusKey === "denied") {
      const total = Number(kept.total) || rows.length;
      count.textContent = `Result Count: ${total} · not shared with the agent`;
    }
    return block;
  }

  // The chat's minimized result: a small button on a grant or deny bubble that opens the
  // saved rows in place.
  function resultToggle(id, decision, card, ranRows) {
    const open = openResults.has(id);
    const saved = savedResults.get(id);
    if (open && saved === undefined) loadSavedResult(id);
    const kept = saved && saved !== "loading" ? saved : null;
    const button = el("button", "ai-result-toggle");
    button.type = "button";
    button.dataset.testid = "ai-result-toggle";
    button.setAttribute("aria-expanded", open ? "true" : "false");
    let total = typeof ranRows === "number" ? ranRows : null;
    if (kept) total = Number(kept.total) || (Array.isArray(kept.rows) ? kept.rows.length : 0);
    const label = total === null ? "Result" : `${total} ${total === 1 ? "row" : "rows"}`;
    button.setAttribute("aria-label", `${open ? "Hide" : "Show"} result${total === null ? "" : `, ${label}`}`);
    button.title = open ? "Hide the result" : "Show the result Run returned";
    button.append(deps.icon("table_chart"), el("span", "", label));
    button.addEventListener("click", () => {
      if (openResults.has(id)) openResults.delete(id);
      else openResults.add(id);
      paintAgents();
    });
    card.append(button);
    if (!open) return;
    card.classList.add("has-result");
    if (saved === null) card.append(el("p", "ai-empty", "This result is no longer saved."));
    else if (!kept) card.append(el("p", "ai-empty", "Reading the result…"));
    else {
      const block = resultRows(kept, decision);
      if (block) card.append(block);
    }
  }

  function loadSavedResult(id) {
    savedResults.set(id, "loading");
    deps
      .api("/api/mcp-access/result", { method: "POST", body: { id } })
      .then((result) => savedResults.set(id, result))
      .catch(() => savedResults.set(id, null))
      .finally(() => {
        if (visible()) paintAgents();
      });
  }

  // One line of what happened, in order: Ran, 3 rows · Granted as mcp_r1 · Revoked.
  function stepTrail(events, now) {
    const trail = el("ol", "ai-tl-trail");
    trail.setAttribute("aria-label", "What happened");
    for (const event of events) {
      const told = describeEvent(event);
      const step = el("li", `ai-tl-step tone-${told.tone || "plain"}`);
      step.dataset.kind = event.kind || "";
      step.append(el("span", "ai-tl-step-title", stepLabel(event)), el("span", "ai-tl-time", eventTime(event.at, now)));
      if (event.kind === "refused" && event.reason) step.title = event.reason;
      trail.append(step);
      if (event.kind === "refused" && event.reason) trail.append(el("li", "ai-tl-step-reason", event.reason));
    }
    return trail;
  }

  // A full-width bar where dqlrs restarted: grants live in memory, so earlier ones are gone.
  function restartBar(event, now, tag = "div") {
    const bar = el(tag, "ai-restart");
    bar.dataset.testid = "ai-restart";
    bar.setAttribute("role", "separator");
    const text = el("span", "ai-restart-text");
    text.append(
      el("strong", "", "dqlrs restarted"),
      el("span", "", ` · ${eventTime(event.at, now)} · grants made before this no longer exist`),
    );
    bar.append(text);
    return bar;
  }

  // The request id, the handle people use for a request, as a badge in front.
  function requestBadge(id) {
    const badge = el("span", "ai-rid", id);
    badge.dataset.testid = "ai-request-id";
    badge.title = `Request ${id}`;
    return badge;
  }

  // One event inside a sender's bubble: its short title, time and request, then its details.
  function eventPart(event, waiting, now, ranRows, decided) {
    const told = describeEvent(event);
    const card = el("div", `ai-msg-part tone-${told.tone || "plain"}`);
    card.dataset.kind = event.kind || "";
    card.dataset.testid = "ai-chat-event";
    const head = el("div", "ai-msg-part-head");
    if (event.request) head.append(requestBadge(event.request));
    head.append(el("span", "ai-msg-title", told.title));
    const meta = el("span", "ai-msg-meta");
    meta.append(el("span", "", eventTime(event.at, now)));
    head.append(meta);
    card.append(head);
    if (event.kind === "request" && event.query) {
      card.append(deps.highlightQuery(event.query));
      if (waiting.has(event.request)) card.append(el("span", "ai-pill is-waiting", "Waiting for you"));
    }
    // A Ran part carries what it returned: the results button, then the check below it.
    if (event.kind === "ran" && decided) resultToggle(decided.result, decided.kind, card, ranRows);
    if (event.kind === "ran" && event.line) {
      const clear = String(event.line).startsWith("No sensitive");
      card.append(noteCard(event.line, clear ? "info" : "alert"));
    }
    if (event.kind === "refused" && event.reason) card.append(el("p", "ai-msg-line", event.reason));
    return card;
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
    if (Array.isArray(payload.requests)) {
      access.requests = payload.requests;
      for (const request of access.requests) {
        if (request && Array.isArray(request.rows) && request.rows.length) {
          shownRuns.set(`${request.id}|${request.query}`, {
            rows: request.rows,
            total: request.total,
            classification: request.classification,
          });
        }
      }
    }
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
