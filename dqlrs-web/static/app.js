import { Compartment, EditorState, Prec, Transaction } from "@codemirror/state";
import {
  drawSelection,
  EditorView,
  highlightActiveLine,
  highlightActiveLineGutter,
  keymap,
  lineNumbers,
  placeholder,
} from "@codemirror/view";
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import { HighlightStyle, syntaxHighlighting } from "@codemirror/language";
import { tags } from "@lezer/highlight";
import { bandLayer, dqlLanguage, lintExtension, markersForRunStatus, queryHighlight, queryKindField, queryKindLayer, runButtonLayer, runFrame, runStatusField, runStatusGutter, setLintIssues, setQueryKindHighlight, setRunRequest, setRunStatuses } from "./dql-mode.js";
import { QUERY_KINDS, highlightParts, queryKindCounts, queryKindSeverity, runTarget, statementSpans, writeHighlightOf } from "./dql-tokens.js";
import { queryFolding } from "./query-fold.js";
import { parseLsMessage } from "./describe-card.js";
import { noteCard } from "./note-card.js";
import { createContextMenu } from "./context-menu.js";
import { startCacheKey } from "./cache-key.js";
import { createConfirmDialog, createPromptDialog } from "./dialogs.js";
import { buildRunTree, paintRunFile, renderRunTotals } from "./run-tree.js";
import {
  addResultCounts,
  amountPhrase,
  emptyCounts,
  formatUnits,
  resultLabel,
} from "./statement-text.js";
import { unifiedDiff } from "./file-patch.js";
import { attachTableQuery } from "./table-query.js";
import { attachAiPage, waitingLabels } from "./ai-page.js";
import { createKeysEditor } from "./keys-editor.js";
import { createRowsCache } from "./table-rows-cache.js";

const nativeFetch = window.fetch.bind(window);

function requestPath(input) {
  const raw = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
  try {
    return new URL(raw, location.origin).pathname;
  } catch {
    return raw;
  }
}

function apiPath(path) {
  return path === "/api" || path.startsWith("/api/") || path === "/mcp" || path.startsWith("/mcp/");
}

// The browser's session is an HttpOnly cookie set by the launch link `dqlrs web` prints; the
// page never holds a reusable secret. Writes also carry the session's CSRF token, fetched once.
let csrfToken = null;
async function sessionCsrf() {
  if (csrfToken === null) {
    csrfToken = nativeFetch("/api/session")
      .then((response) => (response.ok ? response.json() : {}))
      .then((payload) => payload.csrf || "")
      .catch(() => "");
  }
  return csrfToken;
}

function requestMethod(input, init) {
  return String(init.method || (input instanceof Request ? input.method : "GET")).toUpperCase();
}

window.fetch = async (input, init = {}) => {
  if (!apiPath(requestPath(input))) return nativeFetch(input, init);
  const method = requestMethod(input, init);
  if (method === "GET" || method === "HEAD") return nativeFetch(input, init);
  const headers = new Headers(init.headers || (input instanceof Request ? input.headers : undefined));
  headers.set("X-Dqlrs-Csrf", await sessionCsrf());
  return nativeFetch(input, { ...init, headers });
};

function tokenError(response, payload) {
  if (response.status === 401) {
    const error = new Error(
      "This browser has no dqlrs session. Open the link dqlrs web printed when it started, or press Enter in its terminal for a new one.",
    );
    error.status = 401;
    error.payload = payload;
    return error;
  }
  const error = new Error(payload.error || response.statusText || "Request failed");
  error.status = response.status;
  error.payload = payload;
  return error;
}

const dqlHighlight = HighlightStyle.define([
  { tag: tags.keyword, color: "var(--tok-keyword)", fontWeight: "650" },
  { tag: tags.deleted, color: "var(--tok-deleted)", fontWeight: "700" },
  { tag: tags.typeName, color: "var(--tok-type)" },
  { tag: tags.function(tags.variableName), color: "var(--tok-fn)" },
  { tag: tags.bool, color: "var(--tok-bool)", fontWeight: "650" },
  { tag: tags.null, color: "var(--tok-bool)", fontWeight: "650" },
  { tag: tags.string, color: "var(--tok-string)" },
  { tag: tags.number, color: "var(--tok-number)" },
  { tag: tags.comment, color: "var(--tok-comment)", fontStyle: "italic" },
  { tag: tags.operator, color: "var(--tok-operator)" },
]);

let runMarks = [];
let runningPath = "";

const state = {
  mode: "query",
  path: "",
  expanded: new Set(["."]),
  tree: null,
  saveTimer: 0,
  lintTimer: 0,
  searchTimer: 0,
  table: "",
  tableDql: "",
  // The table browser's read as the server builds it, or null for the table's first page.
  tableRead: null,
  entries: [],
  mcpReads: [],
  page: 0,
  hasMore: false,
  filePage: 0,
  fileHasMore: false,
  suppressSave: false,
  dragPath: "",
  tablesRequest: 0,
  listGeneration: 0,
  tableListNote: "",
  cachePoll: 0,
  cacheStatusRequest: 0,
  listedTables: [],
  browserSchema: null,
  fileSchema: null,
  schemaKind: "",
  environment: null,
  catalog: null,
  booted: false,
  disk: null,
  fileEpoch: 0,
  patches: [],
  patchIndex: 0,
  saveFlight: null,
  saveChain: Promise.resolve(),
  applyingDisk: false,
  adopting: false,
  adoptQueued: null,
  watchSeq: 0,
  notedExternal: null,
  eventsLive: false,
  clientId: loadClientId(),
};

const rowsCache = createRowsCache();

const completeList = document.querySelector("#complete-list");
let completeItems = [];
let completeIndex = 0;
let completeReplace = null;
let completeSeq = 0;
let catalogPromise = null;
let catalogRequest = 0;
let skipComplete = false;
let editorReady = false;

function loadClientId() {
  const key = "dqlrs-web.client";
  try {
    const existing = sessionStorage.getItem(key);
    if (existing) return existing;
    const created = crypto.randomUUID();
    sessionStorage.setItem(key, created);
    return created;
  } catch {
    return crypto.randomUUID();
  }
}

const HIGHLIGHT_KEY = "dqlrs-web.highlight";
const THEME_KEY = "dqlrs-web.theme";
const FILE_TYPES_KEY = "dqlrs-web.file-types";
const FILE_TYPE_FILTERS = [
  { type: "csv", label: "CSV" },
  { type: "json", label: "JSON" },
  { type: "dql", label: "DQL" },
  { type: "md", label: "Markdown" },
  { type: "html", label: "HTML" },
];

function loadFileTypes() {
  try {
    const raw = localStorage.getItem(FILE_TYPES_KEY);
    if (raw == null) return ["dql"];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return ["dql"];
    const allowed = new Set(FILE_TYPE_FILTERS.map((item) => item.type));
    return parsed.filter((type) => allowed.has(type));
  } catch {
    return ["dql"];
  }
}

function saveFileTypes(types) {
  const order = FILE_TYPE_FILTERS.map((item) => item.type);
  localStorage.setItem(FILE_TYPES_KEY, JSON.stringify(order.filter((type) => types.has(type))));
}
const themeToggle = document.querySelector("#theme-toggle");
let lintTipAnchor = null;

function currentTheme() {
  return document.documentElement.dataset.theme === "dark" ? "dark" : "light";
}

function applyTheme(theme, persist) {
  const dark = theme === "dark";
  document.documentElement.dataset.theme = dark ? "dark" : "light";
  const openDoc = document.querySelector(".doc-markdown");
  if (openDoc) void renderMermaidDiagrams(openDoc);
  if (!themeToggle) return;
  themeToggle.setAttribute("aria-pressed", dark ? "true" : "false");
  themeToggle.setAttribute("aria-label", dark ? "Switch to light mode" : "Switch to dark mode");
  setTip(themeToggle, dark ? "Light mode" : "Dark mode");
  if (persist) localStorage.setItem(THEME_KEY, dark ? "dark" : "light");
}

applyTheme(currentTheme(), false);
themeToggle?.addEventListener("click", () => {
  applyTheme(currentTheme() === "dark" ? "light" : "dark", true);
});

function loadHighlightOptions() {
  try {
    const parsed = JSON.parse(localStorage.getItem(HIGHLIGHT_KEY) || "{}");
    return {
      writeHighlight: writeHighlightOf(parsed),
      evenOdd: parsed.evenOdd !== false,
    };
  } catch {
    return { writeHighlight: "row", evenOdd: true };
  }
}

function saveHighlightOptions(options) {
  localStorage.setItem(HIGHLIGHT_KEY, JSON.stringify(options));
}

const highlightOptions = loadHighlightOptions();
const highlightCompartment = new Compartment();
const viewCompartment = new Compartment();
const treeEl = document.querySelector("#tree");
const editor = new EditorView({
  parent: document.querySelector("#editor"),
  state: EditorState.create({
    doc: "",
    extensions: [
      lineNumbers(),
      queryFolding(),
      runStatusField,
      runStatusGutter,
      lintExtension,
      highlightActiveLine(),
      highlightActiveLineGutter(),
      history(),
      keymap.of([indentWithTab, ...defaultKeymap, ...historyKeymap]),
      Prec.highest(keymap.of([
        { key: "ArrowDown", run: () => moveComplete(1) },
        { key: "ArrowUp", run: () => moveComplete(-1) },
        { key: "Enter", run: acceptComplete },
        { key: "Tab", run: acceptComplete },
        { key: "Escape", run: dismissComplete },
      ])),
      Prec.high(keymap.of([
        { key: "Mod-Enter", run: runFromEditor },
        { key: "Mod-\\", run: runFromEditor },
      ])),
      dqlLanguage,
      highlightCompartment.of(queryHighlight(highlightOptions)),
      viewCompartment.of([]),
      runFrame,
      runButtonLayer,
      // Below-layers paint earlier entries above later ones. Selection must
      // sit above the even/odd bands, and the query window above that.
      drawSelection(),
      queryKindField,
      queryKindLayer,
      bandLayer,
      syntaxHighlighting(dqlHighlight),
      placeholder("Open a .dql file, or create one."),
      EditorView.lineWrapping,
      EditorView.contentAttributes.of({ spellcheck: "false", id: "editor-content" }),
      Prec.highest(EditorView.theme({
        ".cm-cursor, .cm-dropCursor": {
          borderLeftColor: "var(--cursor)",
        },
        ".cm-selectionBackground, &.cm-focused .cm-selectionLayer .cm-selectionBackground": {
          backgroundColor: "var(--selection) !important",
        },
        ".cm-run-fill": {
          backgroundColor: "var(--run-fill)",
          border: "1px solid var(--blue)",
          borderRadius: "2px",
          boxSizing: "content-box",
        },
        ".cm-kind-high": {
          backgroundColor: "color-mix(in srgb, var(--danger) 12%, var(--paper))",
          boxShadow: "inset 3px 0 0 color-mix(in srgb, var(--danger) 45%, transparent)",
        },
        ".cm-kind-mid": {
          backgroundColor: "color-mix(in srgb, var(--amber) 12%, var(--paper))",
          boxShadow: "inset 3px 0 0 color-mix(in srgb, var(--amber) 45%, transparent)",
        },
        ".cm-kind-low": {
          backgroundColor: "color-mix(in srgb, var(--blue) 12%, var(--paper))",
          boxShadow: "inset 3px 0 0 color-mix(in srgb, var(--blue) 45%, transparent)",
        },
        "&.cm-focused .cm-content ::selection, &.cm-focused .cm-content::selection, .cm-line ::selection, .cm-line::selection": {
          backgroundColor: "transparent !important",
          color: "inherit !important",
        },
      })),
      EditorView.theme({
        "&": { height: "100%", fontSize: "12.5px" },
        "&.cm-focused": { outline: "none" },
        ".cm-scroller": {
          fontFamily: "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace",
          lineHeight: "1.4",
        },
        ".cm-gutters": { background: "var(--gutter)", color: "var(--placeholder)", border: "none" },
        ".cm-run-status-gutter": { width: "16px" },
        ".cm-run-status-gutter .cm-gutterElement": { padding: "0 1px" },
        ".cm-lint-gutter": { width: "14px" },
        ".cm-lint-gutter .cm-gutterElement": { padding: "0 1px" },
        ".cm-band-alt": { backgroundColor: "var(--raised)" },
        ".cm-band-write": { backgroundColor: "var(--write)" },
        ".cm-band-write-even": { backgroundColor: "var(--write-even)" },
        ".cm-dql-gutter": { width: "8px", background: "var(--gutter)" },
        ".cm-dql-gutter .cm-gutterElement": { padding: "0 0 0 3px" },
        ".cm-write-bar": {
          display: "block",
          width: "3px",
          height: "100%",
          borderRadius: "1px",
          backgroundColor: "var(--write-bar)",
        },
        ".cm-write-bar-even": { backgroundColor: "var(--write-bar-even)" },
        ".cm-activeLine": { backgroundColor: "transparent" },
        ".cm-activeLineGutter": { background: "var(--side)" },
        ".cm-content": { padding: "1lh 0 5lh", color: "var(--text)" },
        ".cm-line": { padding: "0 8px", backgroundColor: "transparent" },
        ".cm-placeholder": { color: "var(--placeholder)", fontStyle: "italic" },
      }),
      EditorView.updateListener.of((update) => {
        if (update.docChanged && !state.suppressSave) scheduleSave();
        if (update.docChanged) scheduleLint();
        if (update.docChanged) queueMicrotask(refreshQueryKinds);
        if (update.docChanged && runMarks.length) {
          runMarks = runMarks.map((mark) => ({ ...mark, from: update.changes.mapPos(mark.from, 1) }));
        }
        if (editorReady && !skipComplete && (update.docChanged || update.selectionSet)) scheduleComplete();
      }),
    ],
  }),
});
editorReady = true;
const lintTip = document.querySelector("#lint-tip");

const RICH_TIP = ".presence-icon, #run, .table-cache, .describe-cache";

// Tooltip delays (dqlrs-web/DESIGN.md, Tooltips). Two questions set the tier:
// 1. How much does the tip matter? Is it the only way to read something (a lint message, a run
//    error, a truncated value), or does it just name a control?
// 2. How obvious is the item without it? An obvious item (a visible label, a universal icon such
//    as close, zoom, trash, play, gear, sun/moon, a resize grip) moves one tier slower.
// - fast (100 ms): the tip carries information the item does not show.
// - medium (200 ms, the default): an icon whose meaning is not obvious, or a status whose detail
//   is only in the tip.
// - slow (400 ms): the item already says what it is; the tip only repeats or adds a little.
// An element can set data-tip-delay="fast|medium|slow" to pick its tier.
const TIP_DELAYS = { fast: 100, medium: 200, slow: 400 };
const TIP_TIERS = {
  fast: [
    ".lint-gutter",
    ".cm-line",
    ".run-tree-summary",
    ".schema-sample",
    ".schema-pop-info",
    ".key-icon",
    ".table-match-note",
    ".presence-icon",
  ].join(", "),
  slow: [
    // Visible labels: the text already names the action or the value.
    "#run",
    "#table-query-run",
    "#stop",
    "#table-search",
    ".result-card-stat",
    // Universal icons.
    "#theme-toggle",
    "#new-file",
    "#clear-results",
    ".run-float",
    ".node-running",
  ].join(", "),
};

/** The delay before `target`'s tooltip shows: 100, 200, or 400 ms. */
function tipDelay(target) {
  const tier = target?.dataset?.tipDelay;
  if (tier && TIP_DELAYS[tier]) return TIP_DELAYS[tier];
  if (target?.matches?.(TIP_TIERS.fast)) return TIP_DELAYS.fast;
  if (target?.matches?.(TIP_TIERS.slow)) return TIP_DELAYS.slow;
  return TIP_DELAYS.medium;
}

function setTip(el, text) {
  if (!el) return;
  const value = String(text || "");
  el.removeAttribute("title");
  if (!value) {
    delete el.dataset.tip;
    if (lintTipAnchor === el) hideLintTip();
    return;
  }
  el.dataset.tip = value;
  if (lintTipAnchor === el) placeLintTip(el);
}

function claimTip(el) {
  if (!el || el.nodeType !== 1 || el.tagName === "IFRAME") return;
  if (el.tagName !== "HTML" && el.tagName !== "BODY" && el.hasAttribute("title")) {
    const text = el.getAttribute("title") || "";
    el.removeAttribute("title");
    if (text) el.dataset.tip = text;
    else delete el.dataset.tip;
  }
  if (!el.querySelectorAll) return;
  for (const titled of el.querySelectorAll("[title]")) claimTip(titled);
  for (const svgTitle of el.querySelectorAll("svg > title")) {
    const svg = svgTitle.parentElement;
    const label = svgTitle.textContent || "";
    svgTitle.remove();
    if (label && svg) svg.dataset.tip = label;
  }
}

function absorbTitle(node) {
  if (!node || !node.closest) return;
  const el = node.closest("[title]");
  if (el) claimTip(el);
  const svg = node.closest("svg");
  const svgTitle = svg && svg.querySelector(":scope > title");
  if (svgTitle) claimTip(svg);
}

const tipWatcher = new MutationObserver((records) => {
  for (const record of records) {
    if (record.type === "attributes") claimTip(record.target);
    for (const node of record.addedNodes) claimTip(node);
  }
});
tipWatcher.observe(document.body, {
  subtree: true,
  childList: true,
  attributes: true,
  attributeFilter: ["title"],
});
claimTip(document.body);

function lintHoverTarget(node) {
  if (!node || !node.closest || !editor.dom.contains(node)) return null;
  const gutter = node.closest(".lint-gutter");
  if (gutter) return gutter;
  const line = node.closest(".cm-line");
  if (line && line.querySelector(".cm-lint-error, .cm-lint-warning")) return line;
  return null;
}

function lintHoverText(target) {
  if (target.classList.contains("lint-gutter")) return target.dataset.tip || "";
  return [...target.querySelectorAll(".cm-lint-error, .cm-lint-warning")]
    .map((mark) => mark.dataset.tip || "")
    .filter(Boolean)
    .join("\n");
}

function tipText(target) {
  if (target.classList.contains("cm-line") || target.classList.contains("lint-gutter")) return lintHoverText(target);
  return target.dataset.tip || "";
}

function tipAnchor(node) {
  if (!node || !node.closest) return null;
  if (node.closest("#lint-tip, #presence-tip, #run-tip, " + RICH_TIP)) return null;
  const host = node.closest("[data-tip]");
  if (host) return host;
  return lintHoverTarget(node);
}

// The tooltip waits tipDelay() before it shows. Moving straight from one tip to the next (within
// TIP_WARM_MS of the last one hiding) shows the next one at once, as menus and toolbars do.
const TIP_WARM_MS = 300;
let pendingTip = null;
let pendingTipTimer = 0;
let tipHiddenAt = -Infinity;

function cancelPendingTip() {
  clearTimeout(pendingTipTimer);
  pendingTipTimer = 0;
  pendingTip = null;
}

function scheduleTip(target) {
  if (target === lintTipAnchor) {
    placeLintTip(target);
    return;
  }
  if (target === pendingTip) return;
  cancelPendingTip();
  const shown = lintTipAnchor && lintTip && !lintTip.hidden;
  if (shown || performance.now() - tipHiddenAt < TIP_WARM_MS) {
    placeLintTip(target);
    return;
  }
  pendingTip = target;
  pendingTipTimer = setTimeout(() => {
    const next = pendingTip;
    pendingTip = null;
    pendingTipTimer = 0;
    if (next && next.isConnected) placeLintTip(next);
  }, tipDelay(target));
}

function hideLintTip() {
  cancelPendingTip();
  if (lintTipAnchor && lintTip && !lintTip.hidden) tipHiddenAt = performance.now();
  lintTipAnchor = null;
  if (!lintTip) return;
  lintTip.hidden = true;
  if (lintTip.matches(":popover-open")) lintTip.hidePopover();
}

function placeLintTip(target) {
  if (!lintTip) return;
  const text = tipText(target);
  if (!text) {
    hideLintTip();
    return;
  }
  if (lintTipAnchor !== target || lintTip.textContent !== text || lintTip.hidden) {
    lintTip.textContent = text;
    lintTip.hidden = false;
    lintTipAnchor = target;
    if (!lintTip.matches(":popover-open")) lintTip.showPopover();
  }
  const rect = target.getBoundingClientRect();
  const tip = lintTip.getBoundingClientRect();
  let top = rect.bottom + 6;
  let left = Math.max(8, rect.left);
  if (top + tip.height > window.innerHeight - 8) top = Math.max(8, rect.top - tip.height - 6);
  if (left + tip.width > window.innerWidth - 8) left = Math.max(8, window.innerWidth - tip.width - 8);
  lintTip.style.top = `${top}px`;
  lintTip.style.left = `${left}px`;
}

document.addEventListener("pointerover", (event) => {
  absorbTitle(event.target);
  const target = tipAnchor(event.target);
  if (!target) {
    if (pendingTip && !pendingTip.contains(event.target)) cancelPendingTip();
    if (lintTipAnchor && !lintTipAnchor.contains(event.target)) hideLintTip();
    return;
  }
  scheduleTip(target);
}, true);
document.addEventListener("pointerout", (event) => {
  if (pendingTip && pendingTip.contains(event.target) && !pendingTip.contains(event.relatedTarget)) {
    cancelPendingTip();
  }
  if (!lintTipAnchor || !lintTipAnchor.contains(event.target)) return;
  if (lintTipAnchor.contains(event.relatedTarget)) return;
  hideLintTip();
}, true);
document.addEventListener("focusin", (event) => {
  absorbTitle(event.target);
  const target = tipAnchor(event.target);
  if (!target || target.classList.contains("cm-line")) return;
  scheduleTip(target);
});
document.addEventListener("focusout", (event) => {
  if (!lintTipAnchor || lintTipAnchor.contains(event.relatedTarget)) return;
  hideLintTip();
});
window.addEventListener("scroll", hideLintTip, true);

const resultBody = document.querySelector("#result-body");
const runProgress = document.querySelector("#run-progress");
const resultMeta = document.querySelector("#result-meta");
const resultCount = document.querySelector("#result-count");
const resultsEl = document.querySelector("#results");
const resultsResize = document.querySelector("#results-resize");
const RESULTS_HEIGHT_KEY = "dqlrs-web.results-height";
const EXPLAIN_JSON_KEY = "dqlrs-web.explain-json";
const sideEl = document.querySelector("#side");
const sideResize = document.querySelector("#side-resize");
const SIDE_WIDTH_KEY = "dqlrs-web.side-width";
const SIDE_WIDTH_SAVE_MS = 250;

function resultsLimits() {
  const view = resultsEl.parentElement.getBoundingClientRect().height;
  const head = resultsEl.parentElement.querySelector(":scope > .pane-head");
  const headHeight = head ? head.getBoundingClientRect().height : 0;
  const min = 120;
  const max = Math.max(min, Math.floor(view - headHeight - 160));
  return { min, max };
}

function applyResultsHeight(height, persist) {
  const { min, max } = resultsLimits();
  const next = Math.round(Math.min(max, Math.max(min, height)));
  resultsEl.style.height = next + "px";
  resultsResize.setAttribute("aria-valuemin", String(min));
  resultsResize.setAttribute("aria-valuemax", String(max));
  resultsResize.setAttribute("aria-valuenow", String(next));
  if (persist) localStorage.setItem(RESULTS_HEIGHT_KEY, String(next));
  return next;
}

function restoreResultsHeight() {
  const saved = Number(localStorage.getItem(RESULTS_HEIGHT_KEY));
  if (!Number.isFinite(saved) || saved <= 0) {
    const { min, max } = resultsLimits();
    resultsResize.setAttribute("aria-valuemin", String(min));
    resultsResize.setAttribute("aria-valuemax", String(max));
    resultsResize.setAttribute("aria-valuenow", String(Math.round(resultsEl.getBoundingClientRect().height)));
    return;
  }
  applyResultsHeight(saved, false);
}

let resultsDrag = null;

resultsResize.addEventListener("pointerdown", (event) => {
  if (event.button !== 0) return;
  resultsResize.setPointerCapture(event.pointerId);
  resultsDrag = {
    y: event.clientY,
    height: resultsEl.getBoundingClientRect().height,
  };
  document.body.classList.add("results-resizing");
});

resultsResize.addEventListener("pointermove", (event) => {
  if (!resultsDrag) return;
  applyResultsHeight(resultsDrag.height - (event.clientY - resultsDrag.y), false);
});

function endResultsDrag(event) {
  if (!resultsDrag) return;
  if (event && resultsResize.hasPointerCapture(event.pointerId)) {
    resultsResize.releasePointerCapture(event.pointerId);
  }
  resultsDrag = null;
  document.body.classList.remove("results-resizing");
  applyResultsHeight(resultsEl.getBoundingClientRect().height, true);
}

resultsResize.addEventListener("pointerup", endResultsDrag);
resultsResize.addEventListener("pointercancel", endResultsDrag);

resultsResize.addEventListener("dblclick", () => {
  resultsEl.style.height = "";
  localStorage.removeItem(RESULTS_HEIGHT_KEY);
  restoreResultsHeight();
});

resultsResize.addEventListener("keydown", (event) => {
  if (event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
  event.preventDefault();
  const step = event.shiftKey ? 80 : 28;
  const current = resultsEl.getBoundingClientRect().height;
  applyResultsHeight(current + (event.key === "ArrowUp" ? step : -step), true);
});

requestAnimationFrame(restoreResultsHeight);

function sideLimits() {
  const bodyWidth = sideEl.parentElement.getBoundingClientRect().width;
  const min = 140;
  const max = Math.max(min, Math.floor(bodyWidth - 360));
  return { min, max };
}

let sideWidthSaveTimer = 0;
let pendingSideWidth = null;

function flushSideWidthSave() {
  if (sideWidthSaveTimer) {
    clearTimeout(sideWidthSaveTimer);
    sideWidthSaveTimer = 0;
  }
  if (pendingSideWidth == null) return;
  localStorage.setItem(SIDE_WIDTH_KEY, String(pendingSideWidth));
  pendingSideWidth = null;
}

function scheduleSideWidthSave(width) {
  pendingSideWidth = width;
  if (sideWidthSaveTimer) clearTimeout(sideWidthSaveTimer);
  sideWidthSaveTimer = setTimeout(flushSideWidthSave, SIDE_WIDTH_SAVE_MS);
}

function applySideWidth(width, persist) {
  const { min, max } = sideLimits();
  const next = Math.round(Math.min(max, Math.max(min, width)));
  sideEl.style.width = next + "px";
  sideResize.setAttribute("aria-valuemin", String(min));
  sideResize.setAttribute("aria-valuemax", String(max));
  sideResize.setAttribute("aria-valuenow", String(next));
  if (persist) scheduleSideWidthSave(next);
  return next;
}

function restoreSideWidth() {
  const saved = Number(localStorage.getItem(SIDE_WIDTH_KEY));
  if (!Number.isFinite(saved) || saved <= 0) {
    const { min, max } = sideLimits();
    sideResize.setAttribute("aria-valuemin", String(min));
    sideResize.setAttribute("aria-valuemax", String(max));
    sideResize.setAttribute("aria-valuenow", String(Math.round(sideEl.getBoundingClientRect().width)));
    return;
  }
  applySideWidth(saved, false);
}

let sideDrag = null;

sideResize.addEventListener("pointerdown", (event) => {
  if (event.button !== 0) return;
  sideResize.setPointerCapture(event.pointerId);
  sideDrag = {
    x: event.clientX,
    width: sideEl.getBoundingClientRect().width,
  };
  document.body.classList.add("side-resizing");
});

sideResize.addEventListener("pointermove", (event) => {
  if (!sideDrag) return;
  applySideWidth(sideDrag.width + (event.clientX - sideDrag.x), true);
});

function endSideDrag(event) {
  if (!sideDrag) return;
  if (event && sideResize.hasPointerCapture(event.pointerId)) {
    sideResize.releasePointerCapture(event.pointerId);
  }
  sideDrag = null;
  document.body.classList.remove("side-resizing");
  applySideWidth(sideEl.getBoundingClientRect().width, true);
  flushSideWidthSave();
}

sideResize.addEventListener("pointerup", endSideDrag);
sideResize.addEventListener("pointercancel", endSideDrag);

sideResize.addEventListener("dblclick", () => {
  sideEl.style.width = "";
  pendingSideWidth = null;
  if (sideWidthSaveTimer) {
    clearTimeout(sideWidthSaveTimer);
    sideWidthSaveTimer = 0;
  }
  localStorage.removeItem(SIDE_WIDTH_KEY);
  restoreSideWidth();
});

sideResize.addEventListener("keydown", (event) => {
  if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
  event.preventDefault();
  const step = event.shiftKey ? 80 : 28;
  const current = sideEl.getBoundingClientRect().width;
  applySideWidth(current + (event.key === "ArrowRight" ? step : -step), true);
  flushSideWidthSave();
});

requestAnimationFrame(restoreSideWidth);
window.addEventListener("resize", () => {
  if (resultsEl.offsetParent !== null && resultsEl.style.height) {
    applyResultsHeight(parseFloat(resultsEl.style.height), false);
  }
  if (sideEl.style.width) applySideWidth(parseFloat(sideEl.style.width), false);
});

document.querySelector("#mode-query").addEventListener("click", () => setMode("query"));
document.querySelector("#mode-tables").addEventListener("click", () => setMode("tables"));
document.querySelector("#mode-ai").addEventListener("click", () => setMode("ai"));
document.querySelector("#new-file").addEventListener("click", createFile);
const runButton = document.querySelector("#run");
const stopButton = document.querySelector("#stop");
const runTip = document.querySelector("#run-tip");
const macShortcut = /Mac|iPhone|iPad|iPod/.test(navigator.platform || navigator.userAgent);
const modLabel = macShortcut ? "⌘" : "Ctrl";
for (const mod of document.querySelectorAll(".key-mod")) mod.textContent = modLabel;
runButton.setAttribute(
  "aria-keyshortcuts",
  macShortcut ? "Meta+Enter Meta+\\" : "Control+Enter Control+\\",
);
let runTipTimer = 0;
function hideRunTip() {
  clearTimeout(runTipTimer);
  runTipTimer = 0;
  runTip.hidden = true;
}
function showRunTip() {
  runTip.hidden = false;
  const box = runButton.getBoundingClientRect();
  const tip = runTip.getBoundingClientRect();
  const left = Math.max(8, Math.min(box.left + (box.width - tip.width) / 2, window.innerWidth - tip.width - 8));
  const top = Math.min(window.innerHeight - tip.height - 8, box.bottom + 6);
  runTip.style.left = `${Math.round(left)}px`;
  runTip.style.top = `${Math.round(top)}px`;
}
runButton.addEventListener("pointerenter", () => {
  hideRunTip();
  runTipTimer = setTimeout(showRunTip, tipDelay(runButton));
});
runButton.addEventListener("pointerleave", hideRunTip);
runButton.addEventListener("pointerdown", hideRunTip);
runButton.addEventListener("blur", hideRunTip);
setTip(stopButton, "Stop running query (Esc)");
stopButton.setAttribute("aria-keyshortcuts", "Escape");
runButton.addEventListener("click", () => {
  armRunPane();
  runSelection();
});
const runFileButton = document.querySelector("#run-file");
runFileButton.addEventListener("click", () => {
  armRunPane();
  runFile();
});

const queryKinds = document.querySelector("#query-kinds");
const KIND_LABEL = {
  create: "Create",
  alter: "Alter",
  drop: "Drop",
  grant: "Grant",
  select: "Select",
  insert: "Insert",
  update: "Update",
  delete: "Delete",
  save: "Save",
  load: "Load",
};
const pinnedKinds = new Set();
let hoverKind = "";
let kindSignature = "";
let paintingKinds = false;

function highlightedKinds() {
  const on = new Set(pinnedKinds);
  if (hoverKind) on.add(hoverKind);
  return QUERY_KINDS.filter((kind) => on.has(kind)).join(",");
}

function publishQueryKind() {
  const kinds = highlightedKinds();
  if (editor.state.field(queryKindField) === kinds) return;
  editor.dispatch({ effects: setQueryKindHighlight.of(kinds) });
}

function refreshQueryKinds() {
  paintingKinds = true;
  try {
    if (viewOnlyFile(state.path)) {
      kindSignature = "";
      queryKinds.replaceChildren();
      if (hoverKind || pinnedKinds.size) {
        hoverKind = "";
        pinnedKinds.clear();
        publishQueryKind();
      }
      return;
    }
    const counts = queryKindCounts(editorText());
    for (const kind of pinnedKinds) {
      if (!counts[kind]) pinnedKinds.delete(kind);
    }
    if (hoverKind && !counts[hoverKind]) hoverKind = "";
    const present = QUERY_KINDS.filter((kind) => counts[kind] > 0);
    const signature = present.join(",");
    if (signature !== kindSignature) {
      kindSignature = signature;
      queryKinds.replaceChildren(...present.map((kind) => kindButton(kind)));
    }
    for (const button of queryKinds.querySelectorAll(".query-kind")) {
      const kind = button.dataset.kind;
      button.querySelector(".query-kind-count").textContent = String(counts[kind]);
      button.setAttribute("aria-pressed", pinnedKinds.has(kind) ? "true" : "false");
      button.setAttribute("aria-label", `${KIND_LABEL[kind]}, ${counts[kind]}`);
    }
    publishQueryKind();
  } finally {
    paintingKinds = false;
  }
}

function kindButton(kind) {
  const button = document.createElement("button");
  button.type = "button";
  button.className = "query-kind";
  button.dataset.kind = kind;
  button.dataset.severity = queryKindSeverity(kind);
  button.dataset.testid = `query-kind-${kind}`;
  button.dataset.tip = `Highlight the ${KIND_LABEL[kind].toLowerCase()} queries`;
  button.dataset.tipDelay = "medium";
  const label = document.createElement("span");
  label.textContent = KIND_LABEL[kind];
  const count = document.createElement("span");
  count.className = "query-kind-count";
  button.append(label, count);
  return button;
}

queryKinds.addEventListener("mouseover", (event) => {
  const button = event.target.closest(".query-kind");
  if (!button || hoverKind === button.dataset.kind) return;
  hoverKind = button.dataset.kind;
  publishQueryKind();
});
queryKinds.addEventListener("mouseleave", () => {
  if (paintingKinds || !hoverKind) return;
  hoverKind = "";
  publishQueryKind();
});
queryKinds.addEventListener("click", (event) => {
  const button = event.target.closest(".query-kind");
  if (!button) return;
  const kind = button.dataset.kind;
  if (pinnedKinds.has(kind)) pinnedKinds.delete(kind);
  else pinnedKinds.add(kind);
  refreshQueryKinds();
});
const clearResultsButton = document.querySelector("#clear-results");
clearResultsButton.addEventListener("click", () => clearFileResults(state.path));
stopButton.addEventListener("click", stopRun);
window.addEventListener("keydown", (event) => {
  if (event.key !== "Escape" || stopButton.classList.contains("hidden")) return;
  if (event.target.closest("input, textarea")) return;
  event.preventDefault();
  stopRun();
});

function fileKind(path) {
  const name = String(path || "").split("/").pop().toLowerCase();
  if (name.endsWith(".csv")) return "csv";
  if (name.endsWith(".json")) return "json";
  if (name.endsWith(".markdown") || name.endsWith(".md")) return "md";
  if (name.endsWith(".html") || name.endsWith(".htm")) return "html";
  return "";
}

function dataFile(path) {
  const kind = fileKind(path);
  return kind === "csv" || kind === "json";
}

function docFile(path) {
  const kind = fileKind(path);
  return kind === "md" || kind === "html";
}

function viewOnlyFile(path) {
  return dataFile(path) || docFile(path);
}

function dqlFile(path) {
  return String(path || "").split("/").pop().toLowerCase().endsWith(".dql");
}

function fileType(path) {
  return fileKind(path) || (dqlFile(path) ? "dql" : "");
}

function setViewOnly(viewOnly) {
  editor.dispatch({
    effects: viewCompartment.reconfigure(viewOnly
      ? [EditorState.readOnly.of(true), EditorView.editable.of(false)]
      : []),
  });
  editor.dom.classList.toggle("is-view-only", viewOnly);
}

function setRunBusy(busy) {
  hideRunTip();
  const viewOnly = viewOnlyFile(state.path);
  runButton.disabled = busy || viewOnly;
  runButton.classList.toggle("hidden", busy || viewOnly);
  stopButton.classList.toggle("hidden", !busy);
  stopButton.disabled = !busy;
  runFileButton.disabled = busy || !state.path || viewOnlyFile(state.path);
  syncClearResults();
  const floating = editor.dom.querySelector(".run-float");
  if (floating) floating.disabled = busy;
}

async function stopRun() {
  if (stopButton.classList.contains("hidden")) return;
  stopButton.disabled = true;
  try {
    await api("/api/stop", { method: "POST" });
  } catch {
    /* the run stream still reports Query stopped */
  }
}

function runFromEditor() {
  if (runButton.disabled || viewOnlyFile(state.path)) return true;
  armRunPane();
  runSelection();
  return true;
}

async function runFile() {
  if (runButton.disabled || !state.path || viewOnlyFile(state.path)) return;
  await flushSave();
  await runDocuments([{ text: editorText(), path: state.path, base: 0 }]);
}

setRunRequest(runFromEditor);
const writeHighlightGroup = document.querySelector("#opt-write-highlight");
const evenOddInput = document.querySelector("#opt-even-odd");
paintWriteHighlight(highlightOptions.writeHighlight);
evenOddInput.checked = highlightOptions.evenOdd;
writeHighlightGroup.addEventListener("click", (event) => {
  const button = event.target.closest("[data-value]");
  if (!button) return;
  paintWriteHighlight(button.dataset.value);
  applyHighlightToggles();
});
writeHighlightGroup.addEventListener("keydown", (event) => {
  const buttons = [...writeHighlightGroup.querySelectorAll("[data-value]")];
  const index = buttons.findIndex((button) => button.getAttribute("aria-checked") === "true");
  const step = event.key === "ArrowRight" || event.key === "ArrowDown" ? 1
    : event.key === "ArrowLeft" || event.key === "ArrowUp" ? -1
    : 0;
  if (!step) return;
  event.preventDefault();
  const button = buttons[(index + step + buttons.length) % buttons.length];
  paintWriteHighlight(button.dataset.value);
  button.focus();
  applyHighlightToggles();
});
evenOddInput.addEventListener("change", applyHighlightToggles);

function paintWriteHighlight(value) {
  for (const button of writeHighlightGroup.querySelectorAll("[data-value]")) {
    const on = button.dataset.value === value;
    button.setAttribute("aria-checked", on ? "true" : "false");
    button.tabIndex = on ? 0 : -1;
  }
}

function applyHighlightToggles() {
  const selected = writeHighlightGroup.querySelector("[aria-checked='true']");
  const options = {
    writeHighlight: writeHighlightOf({ writeHighlight: selected?.dataset.value }),
    evenOdd: evenOddInput.checked,
  };
  saveHighlightOptions(options);
  editor.dispatch({
    effects: highlightCompartment.reconfigure(queryHighlight(options)),
  });
}
const settingsPop = document.querySelector("#settings-pop");
const settingsButton = document.querySelector("#settings-toggle");
const SETTINGS_NOTES = ["#cache-clear-note", "#local-tables-clear-note", "#result-cache-clear-note"];
// A note to show when the popover next opens. A confirm dialog closes the popover, and the
// toggle event that reopens it runs later and hides every note, so the result waits here.
let pendingSettingsNote = null;

function showSettingsNote(selector, text) {
  if (settingsPop.matches(":popover-open")) {
    const note = document.querySelector(selector);
    note.hidden = false;
    note.textContent = text;
    return;
  }
  pendingSettingsNote = { selector, text };
  settingsPop.showPopover();
}

settingsPop.addEventListener("toggle", (event) => {
  const open = event.newState === "open";
  settingsButton.setAttribute("aria-expanded", open ? "true" : "false");
  if (!open) return;
  for (const selector of SETTINGS_NOTES) document.querySelector(selector).hidden = true;
  if (pendingSettingsNote) {
    const note = document.querySelector(pendingSettingsNote.selector);
    note.hidden = false;
    note.textContent = pendingSettingsNote.text;
    pendingSettingsNote = null;
  }
  refreshSettingsCacheAge();
  const chip = settingsButton.getBoundingClientRect();
  const width = settingsPop.getBoundingClientRect().width || 232;
  settingsPop.style.inset = "auto";
  settingsPop.style.margin = "0";
  settingsPop.style.top = Math.round(chip.bottom + 6) + "px";
  settingsPop.style.left = Math.max(8, Math.round(chip.right - width)) + "px";
});
document.querySelector("#clear-table-cache").addEventListener("click", async () => {
  const button = document.querySelector("#clear-table-cache");
  const note = document.querySelector("#cache-clear-note");
  button.disabled = true;
  try {
    await api("/api/table-cache/clear", { method: "POST", body: {} });
    note.hidden = false;
    note.textContent = "Table cache cleared.";
    state.cacheStatusRequest += 1;
    renderSettingsCacheAge(null);
    if (state.mode !== "tables") document.querySelector("#table-cache").classList.add("hidden");
  } catch (error) {
    note.hidden = false;
    note.textContent = error.message;
    return;
  } finally {
    button.disabled = false;
  }
  if (state.mode === "tables") await loadTables();
});
document.querySelector("#clear-local-tables").addEventListener("click", async () => {
  const button = document.querySelector("#clear-local-tables");
  const confirmed = await confirmAction(
    "Forget every local table saved for this connection in this workspace? Their CSV and JSON files stay on disk, and CREATE LOCALTABLE adds them back.",
    { title: "Clear local tables", okLabel: "Clear", danger: true },
  );
  if (!confirmed) {
    settingsPop.showPopover();
    return;
  }
  button.disabled = true;
  try {
    const payload = await api("/api/local-tables/clear", { method: "POST", body: {} });
    const count = (payload.tables || []).length;
    showSettingsNote(
      "#local-tables-clear-note",
      count === 1 ? "Cleared one local table." : count ? `Cleared ${count} local tables.` : "No local tables to clear.",
    );
    invalidateCatalog();
    if (state.mode === "tables") await loadTables();
  } catch (error) {
    showSettingsNote("#local-tables-clear-note", error.message);
  } finally {
    button.disabled = false;
  }
});
document.querySelector("#clear-result-cache").addEventListener("click", async () => {
  const button = document.querySelector("#clear-result-cache");
  const confirmed = await confirmAction(
    "Delete the saved results of every query file for this connection in this workspace? This cannot be undone.",
    { title: "Clear result cache", okLabel: "Clear", danger: true },
  );
  if (!confirmed) {
    settingsPop.showPopover();
    return;
  }
  button.disabled = true;
  try {
    const payload = await api("/api/result-cache/clear", { method: "POST", body: {} });
    const files = Number(payload.files || 0);
    state.entries = [];
    showResults([]);
    showSettingsNote(
      "#result-cache-clear-note",
      files === 1 ? "Cleared results for one file." : files ? `Cleared results for ${files} files.` : "No saved results to clear.",
    );
  } catch (error) {
    showSettingsNote("#result-cache-clear-note", error.message);
  } finally {
    button.disabled = false;
  }
});
const titleSearch = document.querySelector("#title-search");
const titleSearchList = document.querySelector("#title-search-list");
let titleSearchItems = [];
let titleSearchTimer = 0;
let titleSearchRequest = 0;
let titleSearchActive = -1;

titleSearch.addEventListener("input", () => {
  clearTimeout(titleSearchTimer);
  const query = titleSearch.value.trim();
  if (!query) {
    hideTitleSearch();
    return;
  }
  titleSearchTimer = setTimeout(() => runTitleSearch(query), 150);
});
titleSearch.addEventListener("keydown", (event) => {
  if (event.key === "Escape") {
    hideTitleSearch();
    return;
  }
  if (titleSearchList.hidden || !titleSearchItems.length) return;
  if (event.key === "ArrowDown" || event.key === "ArrowUp") {
    event.preventDefault();
    const delta = event.key === "ArrowDown" ? 1 : -1;
    const next = titleSearchActive < 0
      ? (delta > 0 ? 0 : titleSearchItems.length - 1)
      : (titleSearchActive + delta + titleSearchItems.length) % titleSearchItems.length;
    setTitleSearchActive(next);
    return;
  }
  if (event.key === "Enter" && titleSearchActive >= 0) {
    event.preventDefault();
    openSearchHit(titleSearchItems[titleSearchActive]);
  }
});
titleSearch.addEventListener("focus", () => {
  const query = titleSearch.value.trim();
  if (query) runTitleSearch(query);
});
titleSearchList.addEventListener("pointerdown", (event) => {
  if (event.target.closest(".title-search-item")) event.preventDefault();
});
document.addEventListener("pointerdown", (event) => {
  if (event.target.closest(".title-search")) return;
  hideTitleSearch();
});

async function runTitleSearch(query) {
  const request = ++titleSearchRequest;
  try {
    const payload = await api("/api/search?q=" + encodeURIComponent(query));
    if (request !== titleSearchRequest || titleSearch.value.trim() !== query) return;
    renderTitleSearch(payload.items || []);
  } catch (error) {
    if (request !== titleSearchRequest) return;
    titleSearchItems = [];
    titleSearchList.replaceChildren();
    const empty = document.createElement("div");
    empty.className = "title-search-empty";
    empty.textContent = error.message;
    titleSearchList.append(empty);
    titleSearchList.hidden = false;
    titleSearch.setAttribute("aria-expanded", "true");
  }
}

function renderTitleSearch(items) {
  const groups = [
    { kinds: ["table"], label: "Tables" },
    { kinds: ["column", "index"], label: "Columns" },
    { kinds: ["query"], label: "Queries" },
  ];
  const ordered = [];
  titleSearchList.replaceChildren();
  for (const group of groups) {
    const rows = items.filter((item) => group.kinds.includes(item.kind));
    if (!rows.length) continue;
    const label = document.createElement("div");
    label.className = "title-search-group";
    label.textContent = group.label;
    titleSearchList.append(label);
    for (const item of rows) {
      const index = ordered.length;
      ordered.push(item);
      const button = document.createElement("button");
      button.type = "button";
      button.className = "title-search-item";
      button.setAttribute("role", "option");
      button.dataset.index = String(index);
      const kind = document.createElement("span");
      kind.className = "title-search-kind";
      kind.textContent = searchKindLabel(item.kind);
      const title = document.createElement("span");
      title.className = "title-search-title";
      title.textContent = item.title || "";
      button.append(kind, title);
      if (item.detail) {
        const detail = document.createElement("span");
        detail.className = "title-search-detail";
        detail.textContent = item.detail;
        button.append(detail);
      }
      button.addEventListener("click", () => openSearchHit(item));
      titleSearchList.append(button);
    }
  }
  titleSearchItems = ordered;
  titleSearchActive = -1;
  if (!ordered.length) {
    const empty = document.createElement("div");
    empty.className = "title-search-empty";
    empty.textContent = "No matches";
    titleSearchList.append(empty);
  }
  titleSearchList.hidden = false;
  titleSearch.setAttribute("aria-expanded", "true");
}

function searchKindLabel(kind) {
  if (kind === "table") return "Table";
  if (kind === "column") return "Column";
  if (kind === "index") return "Index";
  return "Query";
}

function setTitleSearchActive(index) {
  titleSearchActive = index;
  const buttons = titleSearchList.querySelectorAll(".title-search-item");
  buttons.forEach((button, buttonIndex) => {
    const selected = buttonIndex === index;
    button.setAttribute("aria-selected", selected ? "true" : "false");
    if (selected) button.scrollIntoView({ block: "nearest" });
  });
}

function hideTitleSearch() {
  titleSearchRequest += 1;
  titleSearchList.hidden = true;
  titleSearchList.replaceChildren();
  titleSearchItems = [];
  titleSearchActive = -1;
  titleSearch.setAttribute("aria-expanded", "false");
}

async function openSearchHit(hit) {
  hideTitleSearch();
  if (!hit) return;
  if (hit.kind === "query" && hit.path) {
    await openFile(hit.path);
    if (typeof hit.offset === "number") scrollEditorTo(hit.offset);
    return;
  }
  if (!hit.table) return;
  document.querySelector("#table-search").value = "";
  state.table = hit.table;
  state.page = 0;
  if (state.mode !== "tables") setMode("tables");
  else await loadTables();
}

document.querySelector("#table-search").addEventListener("input", () => {
  clearTimeout(state.searchTimer);
  state.searchTimer = setTimeout(loadTables, 250);
});
const groupTablesButton = document.querySelector("#group-tables");
state.groupTables = localStorage.getItem("dqlrs-group-tables") === "1";
groupTablesButton.setAttribute("aria-pressed", state.groupTables ? "true" : "false");
groupTablesButton.addEventListener("click", () => {
  state.groupTables = !state.groupTables;
  localStorage.setItem("dqlrs-group-tables", state.groupTables ? "1" : "0");
  groupTablesButton.setAttribute("aria-pressed", state.groupTables ? "true" : "false");
  const list = document.querySelector("#table-list");
  const kept = [...list.children].filter((node) => !node.classList.contains("table-row") && !node.classList.contains("table-group"));
  list.replaceChildren(...kept);
  paintTables(list, state.listedTables || []);
});
document.querySelector("#refresh-tables").addEventListener("click", () => {
  loadTables({ refresh: true, background: true });
});
document.querySelector("#page-prev").addEventListener("click", () => changePage(-1));
document.querySelector("#page-next").addEventListener("click", () => changePage(1));
// The table query panel: controls at the left, and at the right the query as built and its
// plan (Explain). The divider between them works like the main side divider.
const tableQueryForm = document.querySelector("#table-query");
const tableQueryControls = document.querySelector("#table-query-controls");
const tableQueryResize = document.querySelector("#table-query-resize");
const tableQueryExplain = document.querySelector("#table-query-explain");
const tableQuerySideToggle = document.querySelector("#table-query-side-toggle");
const TABLE_QUERY_SPLIT_KEY = "dqlrs-web.table-query-split";
const TABLE_QUERY_SIDE_HIDDEN_KEY = "dqlrs-web.table-query-side-hidden";
const TABLE_QUERY_SPLIT_DEFAULT = 0.6;
// Dragging the right pane below this share of the panel hides it.
const TABLE_QUERY_SIDE_MIN = 0.1;
// The right pane is never wider than this share of the panel.
const TABLE_QUERY_SIDE_MAX = 0.55;
let tableQueryPane = "dql";
let tableQueryDraft = { table: "", read: null, dql: "", error: "" };
let tableExplainTimer = 0;
let tableExplainSeq = 0;

function tableQuerySplitLimits() {
  const width = tableQueryForm.getBoundingClientRect().width;
  const min = Math.max(Math.ceil(width * (1 - TABLE_QUERY_SIDE_MAX)), Math.min(360, Math.floor(width / 2)));
  const max = Math.max(min, Math.floor(width * (1 - TABLE_QUERY_SIDE_MIN)));
  return { width, min, max };
}

function storeTableQuery(key, value) {
  try {
    if (value == null) localStorage.removeItem(key);
    else localStorage.setItem(key, value);
  } catch {
    /* the panel still works for this page */
  }
}

function tableQuerySideHidden() {
  return tableQueryForm.classList.contains("side-hidden");
}

/** Show or hide the right pane. Hidden, the controls take the whole panel. */
function setTableQuerySideHidden(hidden, persist) {
  tableQueryForm.classList.toggle("side-hidden", hidden);
  tableQuerySideToggle.setAttribute("aria-pressed", hidden ? "false" : "true");
  const label = hidden ? "Show the query as built and Explain" : "Hide the query as built and Explain";
  tableQuerySideToggle.setAttribute("aria-label", label);
  setTip(tableQuerySideToggle, label);
  if (persist) storeTableQuery(TABLE_QUERY_SIDE_HIDDEN_KEY, hidden ? "1" : null);
  if (hidden) {
    tableQueryControls.style.width = "";
    clearTimeout(tableExplainTimer);
    tableExplainSeq += 1;
  } else {
    applyTableQuerySplit(savedTableQuerySplit(), false);
    if (tableQueryPane === "explain") loadTableExplain();
  }
}

/** Set the controls pane to `fraction` of the panel, kept between the limits. */
function applyTableQuerySplit(fraction, persist) {
  const { width, min, max } = tableQuerySplitLimits();
  if (!width || tableQuerySideHidden()) return;
  const px = Math.min(max, Math.max(min, Math.round(fraction * width)));
  const next = px / width;
  tableQueryControls.style.width = (next * 100).toFixed(2) + "%";
  tableQueryResize.setAttribute("aria-valuemin", String(Math.round((min / width) * 100)));
  tableQueryResize.setAttribute("aria-valuemax", String(Math.round((max / width) * 100)));
  tableQueryResize.setAttribute("aria-valuenow", String(Math.round(next * 100)));
  if (persist) storeTableQuery(TABLE_QUERY_SPLIT_KEY, next.toFixed(4));
}

function savedTableQuerySplit() {
  let saved = NaN;
  try {
    saved = Number(localStorage.getItem(TABLE_QUERY_SPLIT_KEY));
  } catch {
    /* fall back to the default */
  }
  return Number.isFinite(saved) && saved > 0 && saved <= 1 - TABLE_QUERY_SIDE_MIN ? saved : TABLE_QUERY_SPLIT_DEFAULT;
}

function savedTableQuerySideHidden() {
  try {
    return localStorage.getItem(TABLE_QUERY_SIDE_HIDDEN_KEY) === "1";
  } catch {
    return false;
  }
}

tableQuerySideToggle.addEventListener("click", () => setTableQuerySideHidden(!tableQuerySideHidden(), true));

let tableQueryDrag = null;
tableQueryResize.addEventListener("pointerdown", (event) => {
  if (event.button !== 0) return;
  tableQueryResize.setPointerCapture(event.pointerId);
  tableQueryDrag = { x: event.clientX, width: tableQueryControls.getBoundingClientRect().width };
  document.body.classList.add("table-query-resizing");
});
/** Drag or key the controls pane to `fraction`; past the last 10% the right pane hides. */
function moveTableQuerySplit(fraction, persist) {
  const hide = 1 - fraction < TABLE_QUERY_SIDE_MIN;
  if (hide !== tableQuerySideHidden()) {
    if (hide) setTableQuerySideHidden(true, persist);
    else {
      tableQueryForm.classList.remove("side-hidden");
      setTableQuerySideHidden(false, persist);
    }
  }
  if (!hide) applyTableQuerySplit(fraction, persist);
}

tableQueryResize.addEventListener("pointermove", (event) => {
  if (!tableQueryDrag) return;
  const total = tableQueryForm.getBoundingClientRect().width;
  moveTableQuerySplit((tableQueryDrag.width + event.clientX - tableQueryDrag.x) / total, false);
});
function endTableQueryDrag(event) {
  if (!tableQueryDrag) return;
  if (event && tableQueryResize.hasPointerCapture(event.pointerId)) {
    tableQueryResize.releasePointerCapture(event.pointerId);
  }
  tableQueryDrag = null;
  document.body.classList.remove("table-query-resizing");
  if (tableQuerySideHidden()) {
    storeTableQuery(TABLE_QUERY_SIDE_HIDDEN_KEY, "1");
    return;
  }
  storeTableQuery(TABLE_QUERY_SIDE_HIDDEN_KEY, null);
  const total = tableQueryForm.getBoundingClientRect().width;
  applyTableQuerySplit(tableQueryControls.getBoundingClientRect().width / total, true);
}
tableQueryResize.addEventListener("pointerup", endTableQueryDrag);
tableQueryResize.addEventListener("pointercancel", endTableQueryDrag);
tableQueryResize.addEventListener("dblclick", () => {
  storeTableQuery(TABLE_QUERY_SPLIT_KEY, null);
  storeTableQuery(TABLE_QUERY_SIDE_HIDDEN_KEY, null);
  if (tableQuerySideHidden()) setTableQuerySideHidden(false, false);
  applyTableQuerySplit(TABLE_QUERY_SPLIT_DEFAULT, false);
});
tableQueryResize.addEventListener("keydown", (event) => {
  if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
  event.preventDefault();
  const total = tableQueryForm.getBoundingClientRect().width;
  const step = event.shiftKey ? 80 : 28;
  const current = tableQueryControls.getBoundingClientRect().width;
  moveTableQuerySplit((current + (event.key === "ArrowRight" ? step : -step)) / total, true);
});
setTableQuerySideHidden(savedTableQuerySideHidden(), false);

// The panel's height: its natural height until the bottom edge is dragged, then a fixed height
// (the controls scroll inside it). Double-click goes back to the natural height.
const tableQueryHeight = document.querySelector("#table-query-height");
const TABLE_QUERY_HEIGHT_KEY = "dqlrs-web.table-query-height";

function tableQueryHeightLimits() {
  const view = document.querySelector("#tables-view").getBoundingClientRect().height;
  const head = document.querySelector("#tables-view > .rows-head")?.getBoundingClientRect().height || 0;
  const min = 120;
  const max = Math.max(min, Math.floor(view - head - 120));
  return { min, max };
}

function applyTableQueryHeight(height, persist) {
  const { min, max } = tableQueryHeightLimits();
  const next = Math.round(Math.min(max, Math.max(min, height)));
  tableQueryForm.style.height = next + "px";
  tableQueryHeight.setAttribute("aria-valuemin", String(min));
  tableQueryHeight.setAttribute("aria-valuemax", String(max));
  tableQueryHeight.setAttribute("aria-valuenow", String(next));
  if (persist) storeTableQuery(TABLE_QUERY_HEIGHT_KEY, String(next));
}

function savedTableQueryHeight() {
  try {
    const saved = Number(localStorage.getItem(TABLE_QUERY_HEIGHT_KEY));
    return Number.isFinite(saved) && saved > 0 ? saved : 0;
  } catch {
    return 0;
  }
}

let tableQueryHeightDrag = null;
tableQueryHeight.addEventListener("pointerdown", (event) => {
  if (event.button !== 0) return;
  tableQueryHeight.setPointerCapture(event.pointerId);
  tableQueryHeightDrag = { y: event.clientY, height: tableQueryForm.getBoundingClientRect().height };
  document.body.classList.add("table-query-height-resizing");
});
tableQueryHeight.addEventListener("pointermove", (event) => {
  if (!tableQueryHeightDrag) return;
  applyTableQueryHeight(tableQueryHeightDrag.height + event.clientY - tableQueryHeightDrag.y, false);
});
function endTableQueryHeightDrag(event) {
  if (!tableQueryHeightDrag) return;
  if (event && tableQueryHeight.hasPointerCapture(event.pointerId)) {
    tableQueryHeight.releasePointerCapture(event.pointerId);
  }
  tableQueryHeightDrag = null;
  document.body.classList.remove("table-query-height-resizing");
  applyTableQueryHeight(tableQueryForm.getBoundingClientRect().height, true);
}
tableQueryHeight.addEventListener("pointerup", endTableQueryHeightDrag);
tableQueryHeight.addEventListener("pointercancel", endTableQueryHeightDrag);
tableQueryHeight.addEventListener("dblclick", () => {
  tableQueryForm.style.height = "";
  storeTableQuery(TABLE_QUERY_HEIGHT_KEY, null);
});
tableQueryHeight.addEventListener("keydown", (event) => {
  if (event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
  event.preventDefault();
  const step = event.shiftKey ? 80 : 28;
  const current = tableQueryForm.getBoundingClientRect().height;
  applyTableQueryHeight(current + (event.key === "ArrowDown" ? step : -step), true);
});
// Restore a saved height once the panel is on screen (it is hidden until a table opens).
let tableQueryHeightRestored = false;
new ResizeObserver(() => {
  if (tableQueryHeightRestored || !tableQueryForm.getBoundingClientRect().height) return;
  tableQueryHeightRestored = true;
  const saved = savedTableQueryHeight();
  if (saved) applyTableQueryHeight(saved, false);
}).observe(tableQueryForm);
// The form is hidden until a table opens, so size it whenever it becomes visible or resizes.
new ResizeObserver(() => {
  if (!tableQueryDrag && tableQueryForm.getBoundingClientRect().width) {
    applyTableQuerySplit(savedTableQuerySplit(), false);
  }
}).observe(tableQueryForm);

// Tabs: "Query as built" shows the DQL; "Explain" shows the plan of what Run would read. The
// JSON box beside the tabs (Explain only) swaps the plan for its raw JSON, like the editor's.
const tableQueryTabs = [...document.querySelectorAll(".table-query-side .result-tab")];
const tableQueryJson = document.querySelector("#table-query-json");
const tableQueryJsonInput = tableQueryJson.querySelector("input");
tableQueryJsonInput.checked = localStorage.getItem(EXPLAIN_JSON_KEY) === "1";
tableQueryJsonInput.addEventListener("change", () => {
  localStorage.setItem(EXPLAIN_JSON_KEY, tableQueryJsonInput.checked ? "1" : "0");
  for (const card of tableQueryExplain.querySelectorAll(".explain")) {
    card.classList.toggle("raw", tableQueryJsonInput.checked);
  }
});
function selectTableQueryPane(pane) {
  tableQueryPane = pane;
  for (const tab of tableQueryTabs) {
    const active = tab.dataset.pane === pane;
    tab.classList.toggle("is-active", active);
    tab.setAttribute("aria-selected", active ? "true" : "false");
    tab.tabIndex = active ? 0 : -1;
  }
  document.querySelector("#table-query-dql").hidden = pane !== "dql";
  tableQueryExplain.hidden = pane !== "explain";
  tableQueryJson.hidden = pane !== "explain";
  if (pane === "explain" && !tableQuerySideHidden()) loadTableExplain();
}
for (const tab of tableQueryTabs) {
  tab.addEventListener("click", () => selectTableQueryPane(tab.dataset.pane));
  tab.addEventListener("keydown", (event) => {
    if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
    event.preventDefault();
    const index = tableQueryTabs.indexOf(tab);
    const next = tableQueryTabs[(index + (event.key === "ArrowRight" ? 1 : tableQueryTabs.length - 1)) % tableQueryTabs.length];
    selectTableQueryPane(next.dataset.pane);
    next.focus();
  });
}

function scheduleTableExplain() {
  clearTimeout(tableExplainTimer);
  tableExplainTimer = setTimeout(loadTableExplain, 300);
}

async function loadTableExplain() {
  clearTimeout(tableExplainTimer);
  if (tableQueryPane !== "explain" || tableQuerySideHidden()) return;
  const { table, read, error } = tableQueryDraft;
  const seq = ++tableExplainSeq;
  if (!table) {
    tableQueryExplain.replaceChildren(note("Open a table to see its plan.", false));
    return;
  }
  if (error) {
    tableQueryExplain.replaceChildren(note(error, true));
    return;
  }
  tableQueryExplain.replaceChildren(note("Explaining…", false));
  try {
    const payload = read
      ? await api("/api/explain", { method: "POST", body: { read } })
      : await api("/api/explain?" + new URLSearchParams({ table }).toString());
    if (seq !== tableExplainSeq) return;
    const parts = [];
    for (const item of payload.plans || []) {
      const steps = parseExplainPlan(item.plan || "");
      if (payload.plans.length > 1) {
        const label = document.createElement("p");
        label.className = "table-query-explain-statement";
        label.textContent = item.statement;
        parts.push(label);
      }
      if (steps) {
        parts.push(explainPlan(steps, { head: false }));
      } else {
        const raw = document.createElement("pre");
        raw.className = "table-query-dql";
        raw.textContent = item.plan || "";
        parts.push(raw);
      }
    }
    for (const part of parts) {
      if (part.classList.contains("explain")) part.classList.toggle("raw", tableQueryJsonInput.checked);
    }
    tableQueryExplain.replaceChildren(...(parts.length ? parts : [note("No plan.", false)]));
  } catch (error2) {
    if (seq !== tableExplainSeq) return;
    tableQueryExplain.replaceChildren(note(error2.message, true));
  }
}

// The table browser's Run matches the editor's: same button, and Ctrl+Enter (⌘+Enter on a Mac)
// from anywhere in the form. The Keys editor handles the key itself and marks it handled.
const tableQueryRun = document.querySelector("#table-query-run");
tableQueryRun.setAttribute("aria-keyshortcuts", macShortcut ? "Meta+Enter" : "Control+Enter");
setTip(tableQueryRun, `Run query (${modLabel} + Enter)`);
document.querySelector("#table-query").addEventListener("keydown", (event) => {
  if (event.defaultPrevented || event.key !== "Enter" || !(macShortcut ? event.metaKey : event.ctrlKey)) return;
  event.preventDefault();
  if (!tableQueryRun.disabled) tableQueryRun.click();
});
const tableQuery = attachTableQuery(document.querySelector("#table-query"), {
  createKeysEditor,
  // The server builds the statement from the read: the preview shows exactly what Run runs.
  async preview(read) {
    const payload = await api("/api/table-read", { method: "POST", body: read });
    return { dql: payload.dql || "", error: payload.error || "", keysLeftOut: payload.keysLeftOut || 0 };
  },
  onChange({ table, read, dql, error }) {
    tableQueryDraft = {
      table: table?.name || state.table || "",
      read: read || null,
      dql: dql || "",
      error: error || "",
    };
    // Explain runs only while its tab is showing.
    if (tableQueryPane === "explain" && !tableQuerySideHidden()) scheduleTableExplain();
  },
  onCount({ read }) {
    countRows(read);
  },
  onRun({ read, dql }) {
    state.tableRead = read || null;
    state.tableDql = dql || "";
    state.page = 0;
    rowsCache.beginRun(state.table, state.tableDql);
    loadRows();
  },
});
document.querySelector("#file-page-prev").addEventListener("click", () => changeFilePage(-1));
document.querySelector("#file-page-next").addEventListener("click", () => changeFilePage(1));
const rowsSchemaBtn = document.querySelector("#rows-schema");
const fileSchemaBtn = document.querySelector("#file-rows-schema");
const schemaPop = document.querySelector("#schema-pop");
const schemaPopTitle = document.querySelector("#schema-pop-title");
const schemaPopKicker = document.querySelector("#schema-pop-kicker");
const schemaPopInfo = document.querySelector("#schema-pop-info");
const schemaPopSummary = document.querySelector("#schema-pop-summary");
const schemaPopKeys = document.querySelector("#schema-pop-keys");
const schemaPopQuery = document.querySelector("#schema-pop-query");
const schemaPopBody = document.querySelector("#schema-pop-body");
const schemaPopFoot = document.querySelector("#schema-pop-foot");
const rowPop = document.querySelector("#row-pop");
const rowPopTitle = document.querySelector("#row-pop-title");
const rowPopKeys = document.querySelector("#row-pop-keys");
const rowPopBody = document.querySelector("#row-pop-body");
rowsSchemaBtn.addEventListener("click", () => openSchema(state.browserSchema, rowsSchemaBtn));
fileSchemaBtn.addEventListener("click", () => openSchema(state.fileSchema, fileSchemaBtn));
document.querySelector("#schema-pop-close").addEventListener("click", () => schemaPop.close());
document.querySelector("#row-pop-close").addEventListener("click", () => rowPop.close());
for (const dialog of [schemaPop, rowPop]) {
  dialog.addEventListener("keydown", (event) => {
    if (event.key !== "Escape" || !dialog.open) return;
    event.preventDefault();
    event.stopPropagation();
    dialog.close();
  });
}
rowPop.addEventListener("click", (event) => {
  const box = rowPop.getBoundingClientRect();
  if (
    event.clientX < box.left
    || event.clientX > box.right
    || event.clientY < box.top
    || event.clientY > box.bottom
  ) {
    rowPop.close();
  }
});
schemaPop.addEventListener("click", (event) => {
  const box = schemaPop.getBoundingClientRect();
  if (
    event.clientX < box.left
    || event.clientX > box.right
    || event.clientY < box.top
    || event.clientY > box.bottom
  ) {
    schemaPop.close();
  }
});
schemaPop.addEventListener("close", () => {
  state.schemaKind = "";
  for (const button of document.querySelectorAll(".schema-btn")) {
    button.setAttribute("aria-expanded", "false");
  }
});

const endpointButton = document.querySelector("#endpoint");
const envPop = document.querySelector("#env-pop");

envPop.addEventListener("toggle", (event) => {
  const kind = endpointButton.dataset.kind;
  if (kind !== "aws" && kind !== "local") {
    if (envPop.matches(":popover-open")) envPop.hidePopover();
    return;
  }
  endpointButton.setAttribute("aria-expanded", event.newState === "open" ? "true" : "false");
  if (event.newState !== "open") return;
  if (kind === "local") void loadDynamo({ open: true });
  else void loadEnvironment();
});

state.fileTypes = new Set(loadFileTypes());
for (const button of document.querySelectorAll(".file-filter")) {
  button.setAttribute("aria-pressed", state.fileTypes.has(button.dataset.type) ? "true" : "false");
  button.addEventListener("click", () => {
    const type = button.dataset.type;
    if (state.fileTypes.has(type)) state.fileTypes.delete(type);
    else state.fileTypes.add(type);
    button.setAttribute("aria-pressed", state.fileTypes.has(type) ? "true" : "false");
    saveFileTypes(state.fileTypes);
    paintTree();
  });
}

boot();

async function boot() {
  try {
    const config = await api("/api/config");
    applyEnvironment(config);
    paintMcpToggle(Boolean(config.mcp?.enabled));
    state.cacheKey = startCacheKey({
      api,
      pill: document.querySelector("#cache-lock"),
      onUnlocked: () => {
        if (state.mode === "tables") loadTables().catch((error) => reportError(error));
      },
    });
    void loadDynamo();
    startEvents();
    await refreshTree();
    await state.cacheKey.ready;
    state.cacheKey.open();
    if (location.hash === "#tables") {
      setMode("tables");
      state.booted = true;
      return;
    }
    const file = state.tree ? firstFile(visibleTree(state.tree)) : null;
    if (file) await openFile(file.path);
    state.booted = true;
  } catch (error) {
    reportError(error);
  }
}

function applyEnvironment(config) {
  const environment = config.environment || { kind: "local", label: config.endpoint || "" };
  state.environment = environment;
  const label = environment.label || config.endpoint || "";
  endpointButton.textContent = label;
  endpointButton.dataset.kind = environment.kind || "local";
  if (environment.kind === "aws" || environment.kind === "local") {
    endpointButton.setAttribute("popovertarget", "env-pop");
    endpointButton.setAttribute("aria-haspopup", "dialog");
    endpointButton.setAttribute("aria-controls", "env-pop");
    endpointButton.setAttribute("aria-expanded", "false");
  } else {
    endpointButton.removeAttribute("popovertarget");
    endpointButton.removeAttribute("aria-haspopup");
    endpointButton.removeAttribute("aria-controls");
    endpointButton.removeAttribute("aria-expanded");
  }
}

// MCP pill next to the endpoint: a dot for on or off. It opens a menu with the on/off switch, the
// /mcp address, and the Cursor or Claude config to copy. Every tab hears a change through the
// event stream, so they all show the same state.
const mcpToggle = document.querySelector("#mcp-toggle");
const mcpPop = document.querySelector("#mcp-pop");
const mcpSwitch = document.querySelector("#mcp-switch");
const mcpCopy = document.querySelector("#mcp-copy");
const mcpNewToken = document.querySelector("#mcp-new-token");
const mcpNewGo = document.querySelector("#mcp-new-go");
const mcpNewCancel = document.querySelector("#mcp-new-cancel");
const mcpNewWarn = document.querySelector("#mcp-new-warn");
const MCP_FILES = { cursor: ".cursor/mcp.json", claude: ".mcp.json" };
// null when this server has only the token's hash and cannot show the config.
let mcpConfig = null;
// The AI page (Query | Tables | AI). Set once its markup is wired, below.
let aiPage = null;
let mcpClient = "cursor";

function paintMcpToggle(enabled) {
  mcpToggle.hidden = false;
  mcpToggle.dataset.state = enabled ? "on" : "off";
  mcpToggle.textContent = enabled ? "MCP on" : "MCP off";
  mcpToggle.setAttribute("aria-label", enabled ? "MCP on. Open the MCP menu" : "MCP off. Open the MCP menu");
  mcpSwitch.checked = enabled;
  aiPage?.paintEnabled(enabled);
}

function paintMcpConfig() {
  for (const button of mcpPop.querySelectorAll("[data-client]")) {
    button.setAttribute("aria-pressed", button.dataset.client === mcpClient ? "true" : "false");
  }
  document.querySelector("#mcp-pop-file").textContent = MCP_FILES[mcpClient];
  const shown = Boolean(mcpConfig);
  const config = document.querySelector("#mcp-pop-config");
  config.textContent = shown ? mcpConfig[mcpClient] || "" : "";
  config.hidden = !shown;
  mcpCopy.hidden = !shown;
  document.querySelector("#mcp-pop-hidden").hidden = shown;
}

async function loadMcpInfo() {
  try {
    const info = await api("/api/mcp");
    paintMcpToggle(Boolean(info.enabled));
    document.querySelector("#mcp-pop-url").textContent = info.url || "";
    mcpConfig = info.config || null;
    paintMcpConfig();
    paintMcpExposure(info.exposure || [], info.exposure_hint || "");
  } catch (error) {
    reportError(error);
  }
}

// AWS credentials that agents can use without dqlrs. The server only finds them; it cannot stop
// an agent from using them, so the menu says so where MCP is turned on.
function paintMcpExposure(exposure, hint) {
  const box = document.querySelector("#mcp-pop-exposure");
  const list = document.querySelector("#mcp-pop-exposure-list");
  list.replaceChildren(...exposure.map((item) => {
    const row = document.createElement("li");
    row.textContent = item.detail;
    row.dataset.kind = item.kind;
    return row;
  }));
  document.querySelector("#mcp-pop-exposure-hint").textContent = hint;
  box.hidden = exposure.length === 0;
}

mcpPop.addEventListener("toggle", (event) => {
  const open = event.newState === "open";
  mcpToggle.setAttribute("aria-expanded", open ? "true" : "false");
  if (!open) {
    showNewConfigAsk(false);
    return;
  }
  const chip = mcpToggle.getBoundingClientRect();
  mcpPop.style.top = `${Math.round(chip.bottom + 6)}px`;
  mcpPop.style.left = `${Math.round(Math.max(8, chip.right - mcpPop.offsetWidth))}px`;
  void loadMcpInfo();
});

aiPage = attachAiPage({
  api,
  reportError,
  renderGrantRequest,
  renderGrantRows,
  icon: (name) => materialIcon(name),
  highlightQuery: (text) => highlightedQuery(text, "grant-query"),
  reads: () => state.mcpReads,
  async setMcpEnabled(enabled) {
    const reply = await api("/api/mcp", { method: "POST", body: { enabled } });
    paintMcpToggle(Boolean(reply.enabled));
    return Boolean(reply.enabled);
  },
  openMcpSetup() {
    if (!mcpPop.matches(":popover-open")) mcpPop.showPopover();
  },
});

mcpSwitch.addEventListener("change", async () => {
  const enabled = mcpSwitch.checked;
  mcpSwitch.disabled = true;
  try {
    const reply = await api("/api/mcp", { method: "POST", body: { enabled } });
    paintMcpToggle(Boolean(reply.enabled));
  } catch (error) {
    mcpSwitch.checked = !enabled;
    reportError(error);
  } finally {
    mcpSwitch.disabled = false;
  }
});

for (const button of mcpPop.querySelectorAll("[data-client]")) {
  button.addEventListener("click", () => {
    mcpClient = button.dataset.client;
    paintMcpConfig();
  });
}

// A new token for the config. The old token stops working, so agents set up with it need the
// new config. dqlrs stores only the new token's hash; the menu shows it while this server runs.
// The question stays in this menu. A modal would cover the page in the middle of the task.
function showNewConfigAsk(asking) {
  mcpNewWarn.hidden = !asking;
  mcpNewToken.hidden = asking;
  mcpNewGo.hidden = !asking;
  mcpNewCancel.hidden = !asking;
}

mcpNewToken.addEventListener("click", () => showNewConfigAsk(true));
mcpNewCancel.addEventListener("click", () => showNewConfigAsk(false));
mcpNewGo.addEventListener("click", async () => {
  mcpNewGo.disabled = true;
  try {
    const info = await api("/api/mcp/token", { method: "POST", body: {} });
    mcpConfig = info.config || null;
    paintMcpConfig();
    showNewConfigAsk(false);
    if (!mcpPop.matches(":popover-open")) mcpPop.showPopover();
  } catch (error) {
    reportError(error);
  } finally {
    mcpNewGo.disabled = false;
  }
});

mcpCopy.addEventListener("click", async () => {
  const text = mcpConfig?.[mcpClient] || "";
  let copied = false;
  try {
    await navigator.clipboard.writeText(text);
    copied = true;
  } catch {
    copied = false;
  }
  mcpCopy.dataset.copied = copied ? "yes" : "no";
  setTip(mcpCopy, copied ? "Copied" : "Copy failed");
  setTimeout(() => {
    delete mcpCopy.dataset.copied;
    setTip(mcpCopy, "Copy");
  }, 1500);
});

// The local endpoint's DynamoDB Local server: a dot on the chip (running or not answering) and,
// in the chip's popover, what `dqlrs dynamo` knows about it and the commands to manage it.
const DYNAMO_REFRESH_MS = 30_000;
let dynamoTimer = 0;

async function loadDynamo({ open = false } = {}) {
  clearTimeout(dynamoTimer);
  if (endpointButton.dataset.kind !== "local") return;
  if (open) {
    renderDynamo(null);
    placeEnvironment();
  }
  let info = null;
  try {
    info = await api("/api/dynamo");
  } catch {
    info = null;
  }
  paintDynamoChip(info);
  if (envPop.matches(":popover-open")) {
    renderDynamo(info);
    placeEnvironment();
  }
  dynamoTimer = setTimeout(() => void loadDynamo(), DYNAMO_REFRESH_MS);
}

// No tooltip: the chip shows the endpoint, and its popover has the details. The dot's meaning is
// in the accessible name for screen readers.
function paintDynamoChip(info) {
  const label = state.environment?.label || endpointButton.textContent;
  if (!info || !info.local) {
    delete endpointButton.dataset.dynamo;
    endpointButton.removeAttribute("aria-label");
    return;
  }
  endpointButton.dataset.dynamo = info.answering ? "running" : "down";
  endpointButton.setAttribute(
    "aria-label",
    `${label}, DynamoDB Local ${info.answering ? "running" : "not answering"}`,
  );
}

function dynamoRows(info) {
  const rows = [["Status", info.answering ? "Running" : "Not answering"]];
  const server = info.server;
  if (!server) return rows;
  rows.push(["Runtime", server.kind === "docker" ? "Docker (compose)" : "Java"]);
  if (server.pid) rows.push(["Process", String(server.pid)]);
  if (server.container) rows.push(["Container", server.container]);
  rows.push(["Data", server.data]);
  if (server.started) rows.push(["Started", server.started]);
  rows.push(["Started by", server.owner === "dqlrs" ? "dqlrs dynamo" : "something else"]);
  if (server.workspace) rows.push(["Workspace", server.workspace]);
  return rows;
}

function renderDynamo(info) {
  envPop.replaceChildren();
  const head = document.createElement("div");
  head.className = "env-pop-head";
  const kicker = document.createElement("span");
  kicker.className = "env-pop-kicker";
  kicker.textContent = "DynamoDB Local";
  const title = document.createElement("strong");
  title.id = "env-pop-title";
  title.textContent = state.environment?.label || endpointButton.textContent;
  head.append(kicker, title);
  envPop.append(head);
  if (!info) {
    const status = document.createElement("p");
    status.className = "env-pop-status";
    status.textContent = "Checking DynamoDB Local…";
    envPop.append(status);
    return;
  }
  const facts = document.createElement("dl");
  facts.className = "env-pop-facts";
  facts.dataset.testid = "dynamo-facts";
  for (const [name, value] of dynamoRows(info)) {
    const term = document.createElement("dt");
    term.textContent = name;
    const detail = document.createElement("dd");
    detail.textContent = value;
    facts.append(term, detail);
  }
  envPop.append(facts);
  const port = info.port;
  const commands = info.answering
    ? info.server?.owner === "dqlrs"
      ? [`dqlrs dynamo stop ${port}`, `dqlrs dynamo logs ${port}`, `dqlrs dynamo clean ${port}`]
      : [`dqlrs dynamo list`, `dqlrs dynamo stop ${port}`]
    : [`dqlrs dynamo start --port ${port}`, "dqlrs dynamo list"];
  const help = document.createElement("div");
  help.className = "env-pop-commands";
  help.dataset.testid = "dynamo-commands";
  const lead = document.createElement("p");
  lead.textContent = info.answering ? "Manage it from a terminal:" : "Start it from a terminal:";
  help.append(lead);
  for (const text of commands) {
    const code = document.createElement("code");
    code.textContent = text;
    help.append(code);
  }
  envPop.append(help);
}

function formatExpiration(value) {
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  const formatted = date.toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
  return date.getTime() < Date.now() ? formatted + " · expired" : formatted;
}

function environmentRows(environment, identity) {
  const rows = [];
  if (environment.profile) rows.push(["Profile", environment.profile]);
  if (environment.region) rows.push(["Region", environment.region]);
  if (environment.access_key) rows.push(["Access key", environment.access_key]);
  if (environment.expiration) rows.push(["Expires", formatExpiration(environment.expiration)]);
  if (identity && identity.ok) {
    if (identity.account) rows.push(["Account", identity.account]);
    if (identity.principal) rows.push(["Principal", identity.principal]);
    if (identity.user_id) rows.push(["User ID", identity.user_id]);
    if (identity.arn) rows.push(["ARN", identity.arn]);
  }
  return rows;
}

function renderEnvironment(environment, identity) {
  const facts = document.createElement("dl");
  facts.className = "env-pop-facts";
  for (const [name, value] of environmentRows(environment, identity)) {
    const term = document.createElement("dt");
    term.textContent = name;
    const detail = document.createElement("dd");
    detail.textContent = value;
    facts.append(term, detail);
  }
  envPop.replaceChildren();
  const head = document.createElement("div");
  head.className = "env-pop-head";
  const kicker = document.createElement("span");
  kicker.className = "env-pop-kicker";
  kicker.textContent = "Environment";
  const title = document.createElement("strong");
  title.id = "env-pop-title";
  title.textContent = environment.label || "AWS";
  head.append(kicker, title);
  envPop.append(head, facts);
  if (!identity) {
    const status = document.createElement("p");
    status.className = "env-pop-status";
    status.textContent = "Looking up caller identity…";
    envPop.append(status);
  } else if (!identity.ok) {
    const status = document.createElement("p");
    status.className = "env-pop-status is-error";
    status.textContent = identity.error || "Caller identity is unavailable.";
    envPop.append(status);
  }
}

function placeEnvironment() {
  const chip = endpointButton.getBoundingClientRect();
  const pop = envPop.getBoundingClientRect();
  const width = pop.width || 340;
  envPop.style.inset = "auto";
  envPop.style.margin = "0";
  envPop.style.top = Math.round(chip.bottom + 6) + "px";
  envPop.style.left = Math.max(8, Math.round(chip.right - width)) + "px";
}

async function loadEnvironment() {
  const environment = state.environment;
  if (!environment || environment.kind !== "aws") return;
  renderEnvironment(environment, null);
  placeEnvironment();
  try {
    const identity = await api("/api/identity");
    if (!envPop.matches(":popover-open")) return;
    renderEnvironment(environment, identity);
    placeEnvironment();
  } catch (error) {
    if (!envPop.matches(":popover-open")) return;
    renderEnvironment(environment, { ok: false, error: error.message });
    placeEnvironment();
  }
}

function setMode(mode) {
  if (schemaPop.open) schemaPop.close();
  state.mode = mode;
  const tables = mode === "tables";
  for (const name of ["query", "tables", "ai"]) {
    document.querySelector(`#${name}-view`).classList.toggle("hidden", mode !== name);
    document.querySelector(`#mode-${name}`).classList.toggle("active", mode === name);
    document.querySelector(`#mode-${name}`).setAttribute("aria-selected", mode === name);
  }
  // On AI, the left nav lists agents: each one is a chat.
  const ai = mode === "ai";
  const files = !tables && !ai;
  if (ai) aiPage?.show();
  else aiPage?.hide();
  document.querySelector("#tree").classList.toggle("hidden", !files);
  document.querySelector("#tables-nav").classList.toggle("hidden", !tables);
  document.querySelector("#ai-nav").classList.toggle("hidden", !ai);
  document.querySelector("#new-file").classList.toggle("hidden", !files);
  document.querySelector("#tree-fold").classList.toggle("hidden", !files);
  document.querySelector("#file-filters").classList.toggle("hidden", !files);
  document.querySelector("#refresh-tables").classList.toggle("hidden", !tables);
  if (!tables) document.querySelector("#table-cache").classList.add("hidden");
  document.querySelector("#side-title").textContent = tables ? "Tables" : ai ? "Agents" : "Files";
  const data = !tables && dataFile(state.path);
  const doc = !tables && docFile(state.path);
  document.querySelector("#query-view").classList.toggle("is-data", data);
  document.querySelector("#query-view").classList.toggle("is-doc", doc);
  document.querySelector("#file-rows").classList.toggle("hidden", !data);
  document.querySelector("#doc-view").classList.toggle("hidden", !doc);
  if (doc && state.disk && state.disk.path === state.path) showDocument(state.path, state.disk.text);
  if (!doc) document.querySelector("#doc-body").replaceChildren();
  closeComplete();
  if (tables) loadTables();
}

async function refreshTree() {
  const root = await api("/api/tree");
  state.tree = root;
  paintTree();
}

// A rename edits inside a tree button. Repainting would replace that button and drop the rename,
// for example when the event stream pushes a tree change. Skip repaints until the rename settles;
// finishing a rename always repaints from the latest state.tree.
let treeRenaming = false;

function paintTree() {
  if (!state.tree || treeRenaming) return;
  treeEl.replaceChildren(renderDir(visibleTree(state.tree), true));
}

function visibleTree(node) {
  const children = [];
  for (const child of node.children || []) {
    if (child.type === "file") {
      if (state.fileTypes.has(fileType(child.path))) children.push(child);
      continue;
    }
    const next = visibleTree(child);
    const empty = !(child.children || []).length;
    if (empty || (next.children || []).length) children.push(next);
  }
  return { ...node, children };
}

function markTreeSelection() {
  for (const button of treeEl.querySelectorAll(".node")) {
    const selected = button.dataset.path === state.path;
    button.classList.toggle("selected", selected);
    const current = button.dataset.kind === "file" && selected;
    button.classList.toggle("is-open", current);
    if (current) button.setAttribute("aria-current", "true");
    else button.removeAttribute("aria-current");
  }
}

function firstFile(node) {
  for (const child of node.children || []) {
    if (child.type === "file") return child;
    const nested = firstFile(child);
    if (nested) return nested;
  }
  return null;
}

function expandAll(node) {
  if (node.type === "dir") state.expanded.add(node.path);
  for (const child of node.children || []) expandAll(child);
}

function collapseTree() {
  state.expanded = new Set(["."]);
  paintTree();
}

function expandTree() {
  if (state.tree) expandAll(state.tree);
  paintTree();
}

document.querySelector("#collapse-tree").addEventListener("click", collapseTree);
document.querySelector("#expand-tree").addEventListener("click", expandTree);

function renderDir(node, isRoot) {
  const list = document.createElement("ul");
  for (const child of node.children || []) {
    const item = document.createElement("li");
    const open = child.type === "dir" && state.expanded.has(child.path);
    const editorFile = child.type === "file" && child.path === state.path;
    const kind = child.type === "file" ? fileType(child.path) : "";
    const label = child.type === "dir"
      ? nodeNameLabel(child.name, "folder")
      : child.type === "file"
        ? nodeNameLabel(child.name, FILE_TYPE_ICONS[kind] || "insert_drive_file", kind)
        : child.name;
    const button = nodeButton(child.type === "dir" ? (open ? "▾" : "▸") : "", label, child.path === state.path);
    if (editorFile) {
      button.classList.add("is-open");
      button.setAttribute("aria-current", "true");
    }
    if (child.type === "file" && child.path === runningPath) button.append(runningFileMark());
    button.dataset.kind = child.type;
    button.dataset.path = child.path;
    button.id = nodeDomId(child.path);
    button.dataset.testid = button.id;
    bindNode(button, child);
    item.append(button);
    if (open) item.append(renderDir(child, false));
    list.append(item);
  }
  if (isRoot && !(node.children || []).length) {
    const empty = document.createElement("div");
    empty.className = "empty";
    const workspaceHasFiles = (state.tree?.children || []).length > 0;
    empty.textContent = workspaceHasFiles ? "No matching files" : "No .dql files yet";
    list.append(empty);
  }
  return list;
}

function bindNode(button, child) {
  let clickTimer = 0;
  button.addEventListener("click", () => {
    if (button.querySelector("input")) return;
    clearTimeout(clickTimer);
    // Decide open or close now, from what the click saw. The action waits 220 ms for a
    // possible double-click, and the folder can open in between (a new file inside it).
    const open = child.type === "dir" && !state.expanded.has(child.path);
    clickTimer = window.setTimeout(() => {
      if (child.type === "dir") setDirOpen(child.path, open);
      else openFile(child.path);
    }, 220);
  });
  button.addEventListener("dblclick", (event) => {
    event.preventDefault();
    clearTimeout(clickTimer);
    beginRename(child.path);
  });
  button.addEventListener("contextmenu", (event) => {
    event.preventDefault();
    event.stopPropagation();
    showMenu(event.clientX, event.clientY, menuItems(child));
  });
  button.draggable = true;
  button.addEventListener("dragstart", (event) => {
    if (button.querySelector("input")) {
      event.preventDefault();
      return;
    }
    state.dragPath = child.path;
    event.dataTransfer.setData("text/plain", child.path);
    event.dataTransfer.effectAllowed = "move";
  });
  button.addEventListener("dragend", () => {
    state.dragPath = "";
    clearDropTargets();
  });
  button.addEventListener("dragover", (event) => {
    if (!state.dragPath) return;
    event.stopPropagation();
    if (!canDropOn(child)) return;
    event.preventDefault();
    button.classList.add("drop-target");
    event.dataTransfer.dropEffect = "move";
  });
  button.addEventListener("dragleave", () => button.classList.remove("drop-target"));
  button.addEventListener("drop", (event) => {
    if (!state.dragPath) return;
    event.preventDefault();
    event.stopPropagation();
    button.classList.remove("drop-target");
    if (!canDropOn(child)) return;
    const destDir = child.type === "dir" ? child.path : parentOf(child.path);
    dropOnto(state.dragPath, destDir);
  });
}

function setDirOpen(path, open) {
  if (open) state.expanded.add(path);
  else state.expanded.delete(path);
  if (state.tree) paintTree();
  else void refreshTree();
}

function parentOf(path) {
  const index = path.lastIndexOf("/");
  return index < 0 ? "." : path.slice(0, index);
}

function joinPath(dir, name) {
  const clean = name.replace(/^[/\\]+/, "");
  return !dir || dir === "." ? clean : dir + "/" + clean;
}

function canDropOn(child) {
  const from = state.dragPath;
  if (!from || from === child.path) return false;
  const destDir = child.type === "dir" ? child.path : parentOf(child.path);
  if (parentOf(from) === destDir) return false;
  if (destDir === from || destDir.startsWith(from + "/")) return false;
  return true;
}

function clearDropTargets() {
  treeEl.classList.remove("drop-target");
  for (const node of treeEl.querySelectorAll(".drop-target")) node.classList.remove("drop-target");
}

async function dropOnto(from, destDir) {
  if (!from) return;
  const name = from.split("/").pop();
  const to = destDir === "." ? name : destDir + "/" + name;
  if (to === from) return;
  try {
    await relocate(from, to);
  } catch (error) {
    reportError(error);
  }
}

function nodeDomId(path) {
  return "node-" + String(path).replaceAll("/", "__");
}

function runningFileMark() {
  const mark = document.createElement("span");
  mark.className = "node-running";
  setTip(mark, "Running");
  mark.setAttribute("aria-label", "Running");
  return mark;
}

function setRunningFile(path) {
  runningPath = path || "";
  for (const button of treeEl.querySelectorAll(".node")) {
    const mark = button.querySelector(".node-running");
    if (button.dataset.kind === "file" && button.dataset.path === runningPath) {
      if (!mark) button.append(runningFileMark());
    } else if (mark) {
      mark.remove();
    }
  }
}

const FILE_TYPE_ICONS = {
  csv: "code",
  json: "code",
  md: "description",
  html: "html",
  dql: "terminal",
};

function nodeNameLabel(name, icon, kind) {
  const label = document.createElement("span");
  label.className = "node-name";
  const mark = materialIcon(icon, "node-type");
  if (kind) mark.dataset.kind = kind;
  label.append(mark, document.createTextNode(name));
  return label;
}

function nodeButton(twist, label, selected) {
  const button = document.createElement("button");
  button.type = "button";
  button.className = "node" + (selected ? " selected" : "");
  const marker = document.createElement("span");
  marker.className = "twist";
  marker.textContent = twist || " ";
  button.append(marker, label instanceof Node ? label : document.createTextNode(label));
  return button;
}

async function openFile(path) {
  try {
    await flushSave();
    if (dataFile(path)) {
      state.fileEpoch += 1;
      state.notedExternal = null;
      state.disk = null;
      state.filePage = 0;
      state.fileHasMore = false;
      showOpenFile(path);
      state.entries = [];
      showResults([]);
      applyLint([]);
      setMode("query");
      markTreeSelection();
      await loadFileRows();
      return;
    }
    if (docFile(path)) {
      const file = await api("/api/file?path=" + encodeURIComponent(path));
      state.fileEpoch += 1;
      state.notedExternal = null;
      state.disk = { path: file.path || path, text: file.text, revision: file.revision };
      showOpenFile(file.path || path);
      state.entries = [];
      showResults([]);
      applyLint([]);
      setMode("query");
      markTreeSelection();
      return;
    }
    setFileSchema(null);
    const file = await api("/api/file?path=" + encodeURIComponent(path));
    state.fileEpoch += 1;
    state.notedExternal = null;
    state.disk = { path: file.path || path, text: file.text, revision: file.revision };
    setEditorText(file.text);
    showOpenFile(file.path || path);
    scheduleLint();
    state.entries = [];
    showResults([]);
    setMode("query");
    markTreeSelection();
    await loadFileResults(file.path || path);
  } catch (error) {
    reportError(error);
  }
}

function showDocument(path, text) {
  const title = document.querySelector("#doc-title");
  const meta = document.querySelector("#doc-meta");
  const body = document.querySelector("#doc-body");
  const name = String(path || "").split("/").pop();
  const kind = fileKind(path);
  title.textContent = name;
  meta.textContent = kind === "html" ? "Rendered page" : "Formatted";
  closeMermaidScreen();
  body.replaceChildren();
  if (kind === "html") {
    const frame = document.createElement("iframe");
    frame.className = "doc-frame";
    frame.setAttribute("sandbox", "allow-scripts allow-popups");
    frame.setAttribute("referrerpolicy", "no-referrer");
    frame.title = name;
    frame.srcdoc = htmlWithDocBase(path, text);
    body.append(frame);
    return;
  }
  const article = document.createElement("article");
  article.className = "doc-markdown";
  article.innerHTML = renderMarkdown(text);
  article.addEventListener("click", (event) => {
    const link = event.target.closest("a");
    if (!link) return;
    const href = link.getAttribute("href") || "";
    if (!href || href.startsWith("#") || /^(https?:|mailto:)/i.test(href)) return;
    event.preventDefault();
    const next = resolveWorkspaceHref(path, href);
    if (next) openFile(next);
  });
  body.append(article);
  void renderMermaidDiagrams(article);
}

function resolveWorkspaceHref(from, href) {
  const clean = String(href || "").split("#")[0].split("?")[0].trim();
  if (!clean || clean.startsWith("//") || /^[a-z][a-z0-9+.-]*:/i.test(clean)) return "";
  const base = parentOf(from);
  const parts = (clean.startsWith("/") ? [] : (base === "." ? [] : base.split("/"))).concat(clean.split("/"));
  const stack = [];
  for (const part of parts) {
    if (!part || part === ".") continue;
    if (part === "..") {
      if (!stack.length) return "";
      stack.pop();
      continue;
    }
    stack.push(part);
  }
  return stack.join("/");
}

const docLinkBridge = `<script>
document.addEventListener("click", function (event) {
  var node = event.target;
  var link = node && node.closest ? node.closest("a") : null;
  if (!link) return;
  var raw = link.getAttribute("href") || "";
  if (!raw || raw.charAt(0) === "#") return;
  if (raw.slice(0, 2) === "//" || /^[a-z][a-z0-9+.-]*:/i.test(raw)) return;
  var url;
  try { url = new URL(link.href, document.baseURI); } catch (err) { return; }
  if (url.pathname.indexOf("/doc/") !== 0) return;
  event.preventDefault();
  var path = "";
  try { path = decodeURIComponent(url.pathname.slice(5)); } catch (err) { return; }
  parent.postMessage({ type: "dql-doc-link", path: path }, "*");
}, true);
</script>`;

function htmlWithDocBase(path, html) {
  const source = String(html ?? "");
  if (/<base[\s>]/i.test(source)) return source;
  const dir = parentOf(path);
  const prefix = dir === "." ? "" : dir.split("/").map((part) => encodeURIComponent(part)).join("/") + "/";
  const head = `<base href="/doc/${prefix}">` + docLinkBridge;
  if (/<head[^>]*>/i.test(source)) return source.replace(/<head[^>]*>/i, (tag) => tag + head);
  if (/<html[^>]*>/i.test(source)) return source.replace(/<html[^>]*>/i, (tag) => tag + "<head>" + head + "</head>");
  return "<head>" + head + "</head>" + source;
}

window.addEventListener("message", (event) => {
  const frame = document.querySelector(".doc-frame");
  if (!frame || event.source !== frame.contentWindow) return;
  const data = event.data;
  if (!data || data.type !== "dql-doc-link" || typeof data.path !== "string") return;
  const next = data.path.replace(/^\/+/, "");
  if (!next || next.split("/").some((part) => !part || part === "." || part === "..")) return;
  openFile(next);
});

const mermaidSources = new WeakMap();
let mermaidModule = null;
let mermaidTicket = 0;

async function loadMermaid() {
  if (!mermaidModule) {
    const mod = await import("mermaid");
    mermaidModule = mod.default;
  }
  return mermaidModule;
}

function cssToken(name) {
  return getComputedStyle(document.documentElement).getPropertyValue(name).trim();
}

function mermaidThemeVariables() {
  const scale = [
    cssToken("--paper"),
    cssToken("--teal-wash"),
    cssToken("--blue-wash"),
    cssToken("--amber-bg"),
    cssToken("--teal-soft"),
    cssToken("--paper-2"),
    cssToken("--selected"),
    cssToken("--hover"),
  ];
  const inks = [cssToken("--teal-ink"), cssToken("--blue-ink"), cssToken("--amber-ink"), cssToken("--text-secondary")];
  const text = cssToken("--text");
  const variables = {
    background: cssToken("--canvas"),
    mainBkg: cssToken("--paper"),
    secondBkg: cssToken("--paper-2"),
    primaryColor: cssToken("--paper"),
    secondaryColor: cssToken("--blue-wash"),
    tertiaryColor: cssToken("--amber-bg"),
    primaryBorderColor: cssToken("--line-control"),
    secondaryBorderColor: cssToken("--blue-ink"),
    tertiaryBorderColor: cssToken("--amber-ink"),
    primaryTextColor: text,
    secondaryTextColor: text,
    tertiaryTextColor: text,
    textColor: text,
    nodeTextColor: text,
    titleColor: text,
    lineColor: cssToken("--text-secondary"),
    defaultLinkColor: cssToken("--text-secondary"),
    nodeBkg: cssToken("--paper"),
    nodeBorder: cssToken("--line-control"),
    clusterBkg: cssToken("--teal-wash"),
    clusterBorder: cssToken("--teal-ink"),
    edgeLabelBackground: cssToken("--paper"),
    actorBkg: cssToken("--blue-wash"),
    actorBorder: cssToken("--blue-ink"),
    actorTextColor: text,
    actorLineColor: cssToken("--muted"),
    signalColor: cssToken("--text-secondary"),
    signalTextColor: text,
    labelBoxBkgColor: cssToken("--paper"),
    labelBoxBorderColor: cssToken("--line-control"),
    labelTextColor: text,
    noteBkgColor: cssToken("--amber-bg"),
    noteBorderColor: cssToken("--amber-ink"),
    noteTextColor: text,
    activationBkgColor: cssToken("--teal-wash"),
    activationBorderColor: cssToken("--teal-ink"),
    sequenceNumberColor: cssToken("--on-fill"),
    sectionBkgColor: cssToken("--teal-soft"),
    altSectionBkgColor: cssToken("--paper-2"),
    gridColor: cssToken("--line"),
    todayLineColor: cssToken("--amber-ink"),
    taskBkgColor: cssToken("--blue-wash"),
    taskBorderColor: cssToken("--blue-ink"),
    activeTaskBkgColor: cssToken("--teal-wash"),
    activeTaskBorderColor: cssToken("--teal-ink"),
    doneTaskBkgColor: cssToken("--paper-2"),
    doneTaskBorderColor: cssToken("--line-control"),
    critBkgColor: cssToken("--danger-wash"),
    critBorderColor: cssToken("--danger"),
    useGradient: true,
    gradientStart: cssToken("--line-control"),
    gradientStop: cssToken("--line"),
    dropShadow: `drop-shadow(1px 2px 2px ${cssToken("--shadow-pop")})`,
    filterColor: cssToken("--shadow"),
  };
  scale.forEach((color, index) => {
    variables[`cScale${index}`] = color;
    variables[`cScaleLabel${index}`] = text;
    variables[`pie${index + 1}`] = inks[index % inks.length];
  });
  return variables;
}

const mermaidScreen = document.querySelector("#mermaid-screen");
const mermaidStage = document.querySelector("#mermaid-screen-stage");
const mermaidCanvas = document.querySelector("#mermaid-screen-canvas");
const mermaidZoomLabel = document.querySelector("#mermaid-zoom-label");
let mermaidScreenBlock = null;
let mermaidScreenScale = 1;
let mermaidScreenFit = 1;
let mermaidScreenBase = { w: 1, h: 1 };
let mermaidX = 0;
let mermaidY = 0;
let mermaidPan = null;

function closeMermaidScreen() {
  if (mermaidScreen?.open) mermaidScreen.close();
}

function mountMermaidScreen(svg, source) {
  const clone = svg.cloneNode(true);
  clone.classList.remove("chain");
  for (const el of clone.querySelectorAll(".hot, .pinned")) {
    el.classList.remove("hot");
    el.classList.remove("pinned");
  }
  // Mermaid sets an inline max-width to the viewBox size. That beats the
  // stylesheet, so the canvas can grow while the drawing stays put.
  clone.style.maxWidth = "none";
  clone.style.width = "100%";
  clone.style.height = "100%";
  mermaidCanvas.replaceChildren(clone);
  if (source && /^\s*(?:flowchart|graph)\b/m.test(source)) highlightCallChain(clone, source);
  const box = svg.viewBox.baseVal;
  const rendered = svg.getBoundingClientRect();
  mermaidScreenBase = {
    w: box?.width || rendered.width || 1,
    h: box?.height || rendered.height || 1,
  };
}

function paintMermaid() {
  mermaidCanvas.style.width = `${mermaidScreenBase.w * mermaidScreenScale}px`;
  mermaidCanvas.style.height = `${mermaidScreenBase.h * mermaidScreenScale}px`;
  mermaidCanvas.style.transform = `translate(${mermaidX}px, ${mermaidY}px)`;
  const fit = mermaidScreenFit || mermaidScreenScale;
  mermaidZoomLabel.textContent = `${Math.round((mermaidScreenScale / fit) * 100)}%`;
}

function zoomMermaidAt(next, originX, originY) {
  // The percent label is relative to the fitted size. Clamp against that,
  // not a fixed viewBox scale: a small diagram is fitted above 8, so a
  // cap of 8 froze the wheel near 80%.
  const fit = mermaidScreenFit || mermaidScreenScale || 1;
  const scale = Math.min(fit * 32, Math.max(fit * 0.1, next));
  const ratio = scale / mermaidScreenScale;
  mermaidX = originX - (originX - mermaidX) * ratio;
  mermaidY = originY - (originY - mermaidY) * ratio;
  mermaidScreenScale = scale;
  paintMermaid();
}

function zoomMermaidBy(factor) {
  zoomMermaidAt(mermaidScreenScale * factor, mermaidStage.clientWidth / 2, mermaidStage.clientHeight / 2);
}

function fitMermaidScreen() {
  const availW = Math.max(mermaidStage.clientWidth - 48, 1);
  const availH = Math.max(mermaidStage.clientHeight - 48, 1);
  mermaidScreenFit = Math.min(availW / mermaidScreenBase.w, availH / mermaidScreenBase.h);
  mermaidScreenScale = mermaidScreenFit;
  mermaidX = (mermaidStage.clientWidth - mermaidScreenBase.w * mermaidScreenScale) / 2;
  mermaidY = (mermaidStage.clientHeight - mermaidScreenBase.h * mermaidScreenScale) / 2;
  paintMermaid();
}

function openMermaidScreen(block) {
  const svg = block.querySelector("svg");
  if (!svg || !mermaidScreen) return;
  mermaidScreenBlock = block;
  mountMermaidScreen(svg, mermaidSources.get(block) || "");
  if (!mermaidScreen.open) mermaidScreen.showModal();
  fitMermaidScreen();
}

function refreshOpenMermaidScreen() {
  if (!mermaidScreen?.open) return;
  const svg = mermaidScreenBlock?.isConnected ? mermaidScreenBlock.querySelector("svg") : null;
  if (!svg) {
    closeMermaidScreen();
    return;
  }
  const scale = mermaidScreenScale;
  const x = mermaidX;
  const y = mermaidY;
  mountMermaidScreen(svg, mermaidSources.get(mermaidScreenBlock) || "");
  mermaidScreenScale = scale;
  mermaidX = x;
  mermaidY = y;
  paintMermaid();
}

function attachMermaidExpand(block) {
  const svg = block.querySelector("svg");
  const frame = block.parentElement?.classList.contains("mermaid-frame") ? block.parentElement : null;
  if (!svg) {
    frame?.querySelector(".mermaid-expand")?.remove();
    return;
  }
  let host = frame;
  if (!host) {
    host = document.createElement("div");
    host.className = "mermaid-frame";
    block.replaceWith(host);
    host.append(block);
  }
  if (host.querySelector(".mermaid-expand")) return;
  const button = document.createElement("button");
  button.type = "button";
  button.className = "mermaid-expand";
  button.setAttribute("aria-label", "View diagram full screen");
  button.setAttribute("aria-haspopup", "dialog");
  button.setAttribute("aria-controls", "mermaid-screen");
  setTip(button, "Full screen");
  button.append(materialIcon("open_in_full"));
  button.addEventListener("click", () => openMermaidScreen(block));
  host.append(button);
}

function mermaidBackgroundEvent(event) {
  const target = event.target;
  if (!(target instanceof Element)) return false;
  if (target === mermaidStage || target === mermaidCanvas) return true;
  if (!mermaidCanvas.contains(target)) return false;
  const svg = mermaidCanvas.querySelector("svg");
  if (target === svg || target.closest(".background")) return true;
  return !target.closest("path, rect, circle, ellipse, line, polyline, polygon, text, tspan, foreignObject, image, use");
}

function endMermaidPan(event) {
  if (!mermaidPan || (event && event.pointerId !== mermaidPan.id)) return;
  mermaidPan = null;
  mermaidStage.classList.remove("is-panning");
}

if (mermaidScreen && mermaidStage && mermaidCanvas) {
  document.querySelector("#mermaid-zoom-in")?.addEventListener("click", () => zoomMermaidBy(1.25));
  document.querySelector("#mermaid-zoom-out")?.addEventListener("click", () => zoomMermaidBy(1 / 1.25));
  document.querySelector("#mermaid-zoom-fit")?.addEventListener("click", () => fitMermaidScreen());
  document.querySelector("#mermaid-screen-close")?.addEventListener("click", () => closeMermaidScreen());
  mermaidScreen.addEventListener("close", () => {
    mermaidScreenBlock = null;
    mermaidCanvas.replaceChildren();
  });
  document.addEventListener("keydown", (event) => {
    if (event.key !== "Escape" || !mermaidScreen.open) return;
    event.preventDefault();
    event.stopPropagation();
    closeMermaidScreen();
  }, true);
  mermaidScreen.addEventListener("keydown", (event) => {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      closeMermaidScreen();
    } else if (event.key === "+" || event.key === "=") {
      event.preventDefault();
      zoomMermaidBy(1.25);
    } else if (event.key === "-" || event.key === "_") {
      event.preventDefault();
      zoomMermaidBy(1 / 1.25);
    } else if (event.key === "0") {
      event.preventDefault();
      fitMermaidScreen();
    }
  });
  mermaidScreen.addEventListener("wheel", (event) => {
    if (!mermaidScreen.open) return;
    event.preventDefault();
    const rect = mermaidStage.getBoundingClientRect();
    zoomMermaidAt(
      mermaidScreenScale * Math.exp(-event.deltaY * 0.0015),
      event.clientX - rect.left,
      event.clientY - rect.top,
    );
  }, { passive: false });
  mermaidStage.addEventListener("pointerdown", (event) => {
    if (event.button !== 0 || !mermaidScreen.open || !mermaidBackgroundEvent(event)) return;
    event.preventDefault();
    mermaidPan = {
      id: event.pointerId,
      x: event.clientX,
      y: event.clientY,
      left: mermaidX,
      top: mermaidY,
    };
    mermaidStage.classList.add("is-panning");
    mermaidStage.setPointerCapture(event.pointerId);
  });
  mermaidStage.addEventListener("pointermove", (event) => {
    if (!mermaidPan || event.pointerId !== mermaidPan.id) return;
    mermaidX = mermaidPan.left + (event.clientX - mermaidPan.x);
    mermaidY = mermaidPan.top + (event.clientY - mermaidPan.y);
    paintMermaid();
  });
  mermaidStage.addEventListener("pointerup", endMermaidPan);
  mermaidStage.addEventListener("pointercancel", endMermaidPan);
}

async function renderMermaidDiagrams(article) {
  if (!article) return;
  const blocks = [...article.querySelectorAll("pre.mermaid")];
  if (!blocks.length) return;
  const ticket = ++mermaidTicket;
  for (const block of blocks) {
    if (!mermaidSources.has(block)) mermaidSources.set(block, block.textContent);
  }
  let mermaid;
  try {
    mermaid = await loadMermaid();
  } catch {
    return;
  }
  if (ticket !== mermaidTicket || !article.isConnected) return;
  mermaid.initialize({
    startOnLoad: false,
    theme: "base",
    securityLevel: "strict",
    themeVariables: mermaidThemeVariables(),
    htmlLabels: false,
    flowchart: {
      wrappingWidth: 120,
    },
  });
  for (const block of blocks) {
    const source = mermaidSources.get(block) || "";
    block.removeAttribute("data-processed");
    block.textContent = source;
    try {
      await mermaid.run({ nodes: [block] });
    } catch {
      block.textContent = source;
      continue;
    }
    if (ticket !== mermaidTicket || !article.isConnected) return;
    const svg = block.querySelector("svg");
    attachMermaidExpand(block);
    if (svg && /^\s*(?:flowchart|graph)\b/m.test(source)) highlightCallChain(svg, source);
  }
  if (ticket === mermaidTicket && article.isConnected) refreshOpenMermaidScreen();
}

function highlightCallChain(svg, source) {
  const edges = [];
  for (const line of source.split("\n")) {
    const match = line.match(/^\s*(\w+)(?:\[[^\]]*\])?\s+-->\s*(?:\|[^|]*\|\s*)?(\w+)/);
    if (match) edges.push([match[1], match[2]]);
  }
  const nodeEls = new Map();
  for (const node of svg.querySelectorAll("g.node")) {
    const match = node.id.match(/-flowchart-(.+)-\d+$/);
    if (match) nodeEls.set(match[1], node);
  }
  const outgoing = new Map();
  const incoming = new Map();
  for (const id of nodeEls.keys()) {
    outgoing.set(id, []);
    incoming.set(id, []);
  }
  const edgeEls = edges.map(([from, to]) => {
    outgoing.get(from)?.push(to);
    incoming.get(to)?.push(from);
    const marker = `L_${from}_${to}_`;
    return {
      from,
      to,
      path: [...svg.querySelectorAll("path.flowchart-link")].find((path) => path.id.includes(marker)),
      label: svg.querySelector(`.edgeLabel .label[data-id^="${marker}"]`)?.closest(".edgeLabel"),
    };
  });

  function walk(start, neighbors) {
    const seen = new Set();
    const stack = [...(neighbors.get(start) || [])];
    while (stack.length) {
      const id = stack.pop();
      if (seen.has(id)) continue;
      seen.add(id);
      stack.push(...(neighbors.get(id) || []));
    }
    return seen;
  }

  function clear() {
    svg.classList.remove("chain");
    for (const el of svg.querySelectorAll(".hot, .pinned")) {
      el.classList.remove("hot");
      el.classList.remove("pinned");
    }
  }

  let pinned = null;

  function nodeIdFrom(event) {
    const node = event.target.closest("g.node");
    if (!node) return null;
    const match = node.id.match(/-flowchart-(.+)-\d+$/);
    return match ? match[1] : null;
  }

  function show(id) {
    if (!nodeEls.has(id)) return;
    clear();
    const hot = walk(id, incoming);
    for (const next of walk(id, outgoing)) hot.add(next);
    hot.add(id);
    svg.classList.add("chain");
    for (const nodeId of hot) nodeEls.get(nodeId)?.classList.add("hot");
    if (pinned) nodeEls.get(pinned)?.classList.add("pinned");
    for (const edge of edgeEls) {
      if (!hot.has(edge.from) || !hot.has(edge.to)) continue;
      edge.path?.classList.add("hot");
      edge.label?.classList.add("hot");
    }
  }

  svg.addEventListener("mouseover", (event) => {
    if (pinned) return;
    const id = nodeIdFrom(event);
    if (id) show(id);
  });
  svg.addEventListener("mouseleave", () => {
    if (!pinned) clear();
  });
  svg.addEventListener("click", (event) => {
    const id = nodeIdFrom(event);
    if (!id) return;
    pinned = pinned === id ? null : id;
    if (pinned) show(pinned);
    else show(id);
  });
}

function renderMarkdown(source) {
  const lines = String(source ?? "").replace(/\r\n/g, "\n").split("\n");
  const html = [];
  let index = 0;
  while (index < lines.length) {
    const line = lines[index];
    if (!line.trim()) {
      index += 1;
      continue;
    }
    const fence = line.match(/^```(.*)$/);
    if (fence) {
      const body = [];
      index += 1;
      while (index < lines.length && !lines[index].startsWith("```")) {
        body.push(lines[index]);
        index += 1;
      }
      if (index < lines.length) index += 1;
      const lang = fence[1].trim().split(/\s+/)[0].toLowerCase();
      const code = escapeHtml(body.join("\n"));
      html.push(lang === "mermaid" ? '<pre class="mermaid">' + code + "</pre>" : "<pre><code>" + code + "</code></pre>");
      continue;
    }
    const heading = line.match(/^(#{1,6})\s+(.*)$/);
    if (heading) {
      const level = heading[1].length;
      html.push("<h" + level + ">" + inlineMarkdown(heading[2]) + "</h" + level + ">");
      index += 1;
      continue;
    }
    if (isTableStart(lines, index)) {
      const rows = [];
      while (index < lines.length && lines[index].includes("|")) {
        if (!isSeparatorRow(lines[index])) rows.push(splitTableRow(lines[index]));
        index += 1;
      }
      html.push(renderTable(rows));
      continue;
    }
    if (/^\s*[-*]\s+/.test(line)) {
      const items = [];
      while (index < lines.length && /^\s*[-*]\s+/.test(lines[index])) {
        items.push(lines[index].replace(/^\s*[-*]\s+/, ""));
        index += 1;
      }
      html.push("<ul>" + items.map((item) => "<li>" + inlineMarkdown(item) + "</li>").join("") + "</ul>");
      continue;
    }
    if (/^\s*\d+\.\s+/.test(line)) {
      const items = [];
      while (index < lines.length && /^\s*\d+\.\s+/.test(lines[index])) {
        items.push(lines[index].replace(/^\s*\d+\.\s+/, ""));
        index += 1;
      }
      html.push("<ol>" + items.map((item) => "<li>" + inlineMarkdown(item) + "</li>").join("") + "</ol>");
      continue;
    }
    const para = [];
    while (index < lines.length && lines[index].trim() && !markdownBlockStart(lines, index)) {
      para.push(lines[index].trim());
      index += 1;
    }
    html.push("<p>" + inlineMarkdown(para.join(" ")) + "</p>");
  }
  return html.join("");
}

function markdownBlockStart(lines, index) {
  const line = lines[index];
  return /^```/.test(line)
    || /^#{1,6}\s/.test(line)
    || /^\s*[-*]\s+/.test(line)
    || /^\s*\d+\.\s+/.test(line)
    || isTableStart(lines, index);
}

function isTableStart(lines, index) {
  return Boolean(lines[index] && lines[index].includes("|") && lines[index + 1] && isSeparatorRow(lines[index + 1]));
}

function isSeparatorRow(line) {
  const cells = splitTableRow(line);
  return cells.length > 0 && cells.every((cell) => /^:?-{3,}:?$/.test(cell));
}

function splitTableRow(line) {
  let text = line.trim();
  if (text.startsWith("|")) text = text.slice(1);
  if (text.endsWith("|")) text = text.slice(0, -1);
  return text.split("|").map((cell) => cell.trim());
}

function renderTable(rows) {
  if (!rows.length) return "";
  const head = rows[0].map((cell) => "<th>" + inlineMarkdown(cell) + "</th>").join("");
  const body = rows.slice(1).map((row) => {
    return "<tr>" + row.map((cell) => "<td>" + inlineMarkdown(cell) + "</td>").join("") + "</tr>";
  }).join("");
  return "<table><thead><tr>" + head + "</tr></thead><tbody>" + body + "</tbody></table>";
}

function inlineMarkdown(text) {
  const out = [];
  const pattern = /(`[^`]+`)|\[([^\]]+)\]\(([^)\s]+)\)|\*\*([^*]+)\*\*/g;
  let last = 0;
  let match;
  // biome-ignore lint/suspicious/noAssignInExpressions: the usual RegExp.exec loop
  while ((match = pattern.exec(text))) {
    out.push(escapeHtml(text.slice(last, match.index)));
    if (match[1]) out.push("<code>" + escapeHtml(match[1].slice(1, -1)) + "</code>");
    else if (match[2]) {
      const href = safeHref(match[3]);
      if (href) {
        const external = /^(https?:|mailto:)/i.test(href);
        const extra = external ? ' target="_blank" rel="noopener noreferrer"' : "";
        out.push('<a href="' + escapeHtml(href) + '"' + extra + ">" + escapeHtml(match[2]) + "</a>");
      } else out.push(escapeHtml(match[0]));
    } else out.push("<strong>" + escapeHtml(match[4]) + "</strong>");
    last = match.index + match[0].length;
  }
  out.push(escapeHtml(text.slice(last)));
  return out.join("");
}

function safeHref(url) {
  const value = String(url || "").trim();
  if (!value || /[\s<>"']/.test(value)) return "";
  if (value.startsWith("//")) return "";
  if (/^[a-z][a-z0-9+.-]*:/i.test(value) && !/^(https?:|mailto:)/i.test(value)) return "";
  return value;
}

function escapeHtml(text) {
  return String(text ?? "").replace(/[&<>"']/g, (ch) => ({
    "&": "&amp;",
    "<": "&lt;",
    ">": "&gt;",
    '"': "&quot;",
    "'": "&#39;",
  })[ch]);
}

async function loadFileRows() {
  const path = state.path;
  if (!dataFile(path)) return;
  const body = document.querySelector("#file-rows-body");
  document.querySelector("#file-rows-title").textContent = path.split("/").pop();
  document.querySelector("#file-rows-meta").textContent = "50 rows at a time";
  body.replaceChildren(note("Loading…", false));
  setFileSchema(null);
  try {
    const payload = await api(
      "/api/file-rows?path=" + encodeURIComponent(path) + "&page=" + state.filePage,
    );
    if (state.path !== path) return;
    state.fileHasMore = Boolean(payload.has_more);
    const start = payload.page * payload.page_size + (payload.items.length ? 1 : 0);
    const end = payload.page * payload.page_size + payload.items.length;
    document.querySelector("#file-page-label").textContent = payload.items.length
      ? "Showing " + start + "–" + end
      : "No rows";
    document.querySelector("#file-page-prev").disabled = payload.page <= 0;
    document.querySelector("#file-page-next").disabled = !state.fileHasMore;
    const rows = payload.items || [];
    body.replaceChildren(dataTable(rows, "file-rows-table", payload.columns));
    body.scrollTop = 0;
    setFileSchema(rows.length || (payload.columns || []).length ? {
      path,
      title: path.split("/").pop(),
    } : null);
  } catch (error) {
    if (state.path === path) {
      body.replaceChildren(note(error.message, true));
      setFileSchema(null);
    }
  }
}

function changeFilePage(delta) {
  const next = state.filePage + delta;
  if (next < 0 || (delta > 0 && !state.fileHasMore)) return;
  state.filePage = next;
  loadFileRows();
}

async function createFile() {
  await createNamedFile(".");
}

async function createNamedFile(dir) {
  const entered = await promptAction(
    dir === "." ? "New file path" : "New file name",
    dir === "." ? "queries/notes.dql" : "notes.dql",
    { okLabel: "Create" },
  );
  if (!entered || !entered.trim()) return;
  const path = dir === "." ? entered.trim() : joinPath(dir, entered.trim());
  try {
    const created = await api("/api/file", { method: "POST", body: { path } });
    expandParents(parentOf(created.path));
    await openFile(created.path);
  } catch (error) {
    reportError(error);
  }
}

async function createNamedFolder(dir) {
  const entered = await promptAction("New folder name", "folder", { okLabel: "Create" });
  if (!entered || !entered.trim()) return;
  const path = dir === "." ? entered.trim() : joinPath(dir, entered.trim());
  try {
    const created = await api("/api/mkdir", { method: "POST", body: { path } });
    expandParents(created.path);
    state.expanded.add(created.path);
    await refreshTree();
  } catch (error) {
    reportError(error);
  }
}

async function duplicateEntry(path) {
  try {
    await flushSave();
    const created = await api("/api/duplicate", { method: "POST", body: { path } });
    expandParents(parentOf(created.path));
    if (created.kind === "file") await openFile(created.path);
    else {
      state.expanded.add(created.path);
      await refreshTree();
    }
  } catch (error) {
    reportError(error);
  }
}

async function moveEntry(path) {
  const entered = await promptAction("Move to", path, { okLabel: "Move" });
  if (!entered || !entered.trim() || entered.trim() === path) return;
  try {
    await relocate(path, entered.trim());
  } catch (error) {
    reportError(error);
  }
}

async function deleteEntry(path, kind) {
  const label = path.split("/").pop();
  const message = kind === "dir" ? "Delete folder " + label + "?" : "Delete " + label + "?";
  if (!(await confirmAction(message, { title: "Delete", path, okLabel: "Delete", danger: true }))) return;
  clearTimeout(state.saveTimer);
  state.fileEpoch += 1;
  state.notedExternal = null;
  state.saveFlight = null;
  const removingOpen = state.path === path || (kind === "dir" && state.path.startsWith(path + "/"));
  if (removingOpen) {
    state.disk = null;
    setEditorText("");
    showOpenFile("");
  }
  try {
    await api("/api/delete", { method: "POST", body: { path } });
    await refreshTree();
  } catch (error) {
    reportError(error);
    await refreshTree();
  }
}

async function relocate(from, to) {
  await flushSave();
  const moved = await api("/api/move", { method: "POST", body: { from, to } });
  const openInside = state.path === from || (state.path && state.path.startsWith(from + "/"));
  if (openInside) {
    const nextPath = moved.path + state.path.slice(from.length);
    if (state.disk && state.disk.path === state.path) {
      state.disk = { ...state.disk, path: nextPath };
    }
    showOpenFile(nextPath);
  }
  remapExpanded(from, moved.path);
  expandParents(parentOf(moved.path));
  if (moved.kind === "dir") state.expanded.add(moved.path);
  await refreshTree();
}

function remapExpanded(from, to) {
  const next = new Set();
  for (const path of state.expanded) {
    if (path === from) next.add(to);
    else if (path.startsWith(from + "/")) next.add(to + path.slice(from.length));
    else next.add(path);
  }
  state.expanded = next;
}

function expandParents(path) {
  if (!path || path === ".") {
    state.expanded.add(".");
    return;
  }
  const parts = path.split("/");
  for (let i = 0; i < parts.length; i += 1) state.expanded.add(parts.slice(0, i + 1).join("/"));
}

function beginRename(path) {
  const button = [...treeEl.querySelectorAll(".node")].find((node) => node.dataset.path === path);
  if (!button || button.querySelector("input")) return;
  const name = path.split("/").pop();
  const input = document.createElement("input");
  input.id = "rename-input";
  input.className = "rename";
  input.value = name;
  input.spellcheck = false;
  input.setAttribute("aria-label", "Rename");
  const twist = button.querySelector(".twist");
  button.draggable = false;
  button.replaceChildren(twist, input);
  treeRenaming = true;
  input.focus();
  const dot = name.lastIndexOf(".");
  if (button.dataset.kind === "file" && dot > 0) input.setSelectionRange(0, dot);
  else input.select();
  let settled = false;
  const finish = async (commit) => {
    if (settled) return;
    settled = true;
    // The rename is decided, so repaints may replace the input again.
    treeRenaming = false;
    const nextName = input.value.trim();
    if (!commit || !nextName || nextName === name || /[\\/]/.test(nextName)) {
      if (state.tree) paintTree();
      else await refreshTree();
      return;
    }
    try {
      await relocate(path, joinPath(parentOf(path), nextName));
    } catch (error) {
      reportError(error);
      await refreshTree();
    }
  };
  input.addEventListener("keydown", (event) => {
    event.stopPropagation();
    if (event.key === "Enter") {
      event.preventDefault();
      finish(true);
    } else if (event.key === "Escape") {
      event.preventDefault();
      finish(false);
    }
  });
  input.addEventListener("blur", () => finish(true));
  input.addEventListener("click", (event) => event.stopPropagation());
  input.addEventListener("dblclick", (event) => event.stopPropagation());
  input.addEventListener("mousedown", (event) => event.stopPropagation());
}

function menuItems(target) {
  const dir = target.type === "dir" ? target.path : parentOf(target.path || ".");
  const items = [];
  const passive = target.type === "file" && viewOnlyFile(target.path);
  if (target.type === "file" && !passive) {
    items.push({ label: "Run file", icon: "forward", danger: true, run: () => openRunDialog(target.path, "file") }, "-");
  }
  if (target.type === "dir") {
    items.push({ label: "Run folder", icon: "forward", danger: true, run: () => openRunDialog(target.path, "dir") }, "-");
  }
  items.push(
    { label: "New file", run: () => createNamedFile(dir) },
    { label: "New folder", run: () => createNamedFolder(dir) },
  );
  if (!target.path || target.type === "root") {
    return items;
  }
  items.push(
    "-",
    { label: "Duplicate", run: () => duplicateEntry(target.path) },
    { label: "Rename", run: () => beginRename(target.path) },
    { label: "Move to…", run: () => moveEntry(target.path) },
  );
  if ((target.type === "file" && !passive) || target.type === "dir") {
    items.push({ label: "Clear results", run: () => clearFileResults(target.path) });
  }
  items.push(
    "-",
    { label: "Delete", danger: true, run: () => deleteEntry(target.path, target.type) },
  );
  return items;
}

const menuIds = {
  "Run file": "menu-run-file",
  "Run folder": "menu-run-folder",
  "New file": "menu-new-file",
  "New folder": "menu-new-folder",
  Duplicate: "menu-duplicate",
  Rename: "menu-rename",
  "Move to…": "menu-move",
  "Clear results": "menu-clear-results",
  Delete: "menu-delete",
};

const menuEl = document.querySelector("#file-menu");

const contextMenu = createContextMenu(menuEl, {
  ids: menuIds,
  icon: (name) => (name === "forward" ? fastForwardIcon() : document.createTextNode("")),
});
const showMenu = contextMenu.show;
const hideMenu = contextMenu.hide;
document.querySelector(".side").addEventListener("contextmenu", (event) => {
  if (state.mode !== "query" || event.target.closest(".node")) return;
  event.preventDefault();
  showMenu(event.clientX, event.clientY, menuItems({ type: "root", path: "." }));
});
treeEl.addEventListener("scroll", hideMenu);
treeEl.addEventListener("dragover", (event) => {
  if (!state.dragPath || (event.target.closest && event.target.closest(".node"))) return;
  if (parentOf(state.dragPath) === ".") return;
  event.preventDefault();
  treeEl.classList.add("drop-target");
  event.dataTransfer.dropEffect = "move";
});
treeEl.addEventListener("dragleave", (event) => {
  if (!treeEl.contains(event.relatedTarget)) treeEl.classList.remove("drop-target");
});
treeEl.addEventListener("drop", (event) => {
  if (event.target.closest && event.target.closest(".node")) return;
  event.preventDefault();
  treeEl.classList.remove("drop-target");
  dropOnto(state.dragPath || event.dataTransfer.getData("text/plain"), ".");
});

function scheduleSave() {
  clearTimeout(state.saveTimer);
  state.saveTimer = setTimeout(() => {
    flushSave().catch((error) => reportError(error));
  }, 400);
}

function flushSave() {
  const run = state.saveChain.then(() => flushSaveNow());
  state.saveChain = run.catch(() => {});
  return run;
}

async function flushSaveNow() {
  clearTimeout(state.saveTimer);
  if (!state.path || !state.disk || state.applyingDisk || viewOnlyFile(state.path)) return;
  const text = editorText();
  if (text === state.disk.text) return;
  const path = state.path;
  const base = state.disk.revision;
  const epoch = state.fileEpoch;
  state.saveFlight = { path, text };
  try {
    const saved = await api("/api/file", { method: "PUT", body: { path, text, base } });
    if (state.fileEpoch !== epoch || state.disk?.path !== path) return;
    state.disk = { path, text, revision: saved.revision || base };
    state.notedExternal = null;
    scheduleLint();
    if (editorText() !== text) scheduleSave();
  } catch (error) {
    if (error.payload?.conflict && state.fileEpoch === epoch && state.disk?.path === path) {
      await adoptExternal(path, error.payload, epoch);
      return;
    }
    if (state.fileEpoch === epoch) throw error;
  } finally {
    if (state.saveFlight && state.saveFlight.path === path && state.saveFlight.text === text) {
      state.saveFlight = null;
    }
  }
}

function editorText() {
  return editor.state.doc.toString();
}

const lintStatus = document.querySelector("#lint-status");
const lintMenu = document.querySelector("#lint-menu");
let lintGeneration = 0;
let lintIssues = [];
let resultPane = "result";
let runEpoch = 0;
let paneEpoch = -1;

function armRunPane() {
  runEpoch += 1;
}

function preferFreshResult() {
  if (paneEpoch !== runEpoch) resultPane = "result";
}

function scheduleLint() {
  const generation = ++lintGeneration;
  clearTimeout(state.lintTimer);
  state.lintTimer = setTimeout(() => lintEditor(generation), 400);
}

function applyLint(issues) {
  const list = Array.isArray(issues) ? issues : [];
  try {
    editor.dispatch({ effects: setLintIssues.of(list) });
  } catch (error) {
    console.error(error);
  }
  paintLint(list);
}

async function lintEditor(generation) {
  if (viewOnlyFile(state.path)) {
    applyLint([]);
    return;
  }
  const text = editorText();
  let report;
  try {
    report = await api("/api/lint", { method: "POST", body: { text } });
  } catch {
    return;
  }
  if (generation !== lintGeneration) return;
  applyLint(Array.isArray(report.issues) ? report.issues : []);
}

function placeLintMenu() {
  if (!lintMenu || !lintStatus) return;
  const rect = lintStatus.getBoundingClientRect();
  const menu = lintMenu.getBoundingClientRect();
  let top = rect.bottom + 6;
  let left = Math.max(8, rect.left);
  if (top + menu.height > window.innerHeight - 8) top = Math.max(8, rect.top - menu.height - 6);
  if (left + menu.width > window.innerWidth - 8) left = Math.max(8, window.innerWidth - menu.width - 8);
  lintMenu.style.top = `${top}px`;
  lintMenu.style.left = `${left}px`;
}

function hideLintMenu() {
  if (!lintMenu) return;
  if (lintMenu.matches(":popover-open")) lintMenu.hidePopover();
  lintMenu.hidden = true;
  lintStatus?.setAttribute("aria-expanded", "false");
}

function lintTag(label, warning) {
  const button = document.createElement("button");
  button.type = "button";
  button.className = warning ? "lint-tag is-warning" : "lint-tag";
  button.dataset.testid = warning ? "lint-tag-warning" : "lint-tag-error";
  button.setAttribute("role", "menuitem");
  button.textContent = label;
  button.addEventListener("click", () => {
    hideLintMenu();
    selectResultPane("lint");
    document.querySelector("#result-tab-lint")?.focus();
  });
  return button;
}

/** Screen readers hear lint changes from a status region, since an icon's label isn't announced. */
function setLintLive(text) {
  const live = document.getElementById("lint-live");
  if (live && live.textContent !== text) live.textContent = text;
}

function paintLint(issues) {
  lintIssues = issues;
  if (lintStatus && lintMenu) {
    const errors = issues.filter((issue) => issue.severity !== "warning");
    const warnings = issues.length - errors.length;
    if (!issues.length) {
      lintStatus.classList.add("hidden");
      lintStatus.classList.remove("is-warning");
      lintStatus.setAttribute("aria-label", "Lint");
      setLintLive("");
      setTip(lintStatus, "");
      lintMenu.replaceChildren();
      hideLintMenu();
    } else {
      const lead = errors[0] || issues[0];
      const errorLabel = errors.length === 1 ? "1 error" : `${errors.length} errors`;
      const warningLabel = warnings === 1 ? "1 warning" : `${warnings} warnings`;
      const summary = errors.length && warnings ? `${errorLabel}, ${warningLabel}` : errors.length ? errorLabel : warningLabel;
      lintStatus.classList.toggle("is-warning", errors.length === 0);
      lintStatus.classList.remove("hidden");
      lintStatus.setAttribute("aria-label", summary);
      setLintLive(summary);
      setTip(lintStatus, lead.message || summary);
      const tags = [];
      if (errors.length) tags.push(lintTag(errorLabel, false));
      if (warnings) tags.push(lintTag(warningLabel, true));
      lintMenu.replaceChildren(...tags);
      if (lintMenu.matches(":popover-open")) placeLintMenu();
    }
  }
  if (resultPane === "lint") renderActivePane();
}

lintMenu?.addEventListener("toggle", (event) => {
  const open = event.newState === "open";
  lintStatus?.setAttribute("aria-expanded", open ? "true" : "false");
  if (!open) return;
  lintMenu.hidden = false;
  hideLintTip();
  placeLintMenu();
});

function syncResultTabs() {
  for (const tab of document.querySelectorAll("#results .result-tab")) {
    const on = tab.dataset.pane === resultPane;
    tab.classList.toggle("is-active", on);
    tab.setAttribute("aria-selected", on ? "true" : "false");
  }
  resultBody?.setAttribute("aria-labelledby", `result-tab-${resultPane}`);
}

function selectResultPane(pane) {
  if (pane !== "result" && pane !== "history" && pane !== "lint") return;
  paneEpoch = runEpoch;
  resultPane = pane;
  renderActivePane();
}

document.querySelector("#results .result-tabs")?.addEventListener("click", (event) => {
  const tab = event.target.closest(".result-tab");
  if (!tab) return;
  selectResultPane(tab.dataset.pane);
});

function renderLint(host) {
  const panel = document.createElement("div");
  panel.className = "lint-panel";
  panel.dataset.testid = "lint-panel";
  if (!lintIssues.length) {
    const empty = document.createElement("p");
    empty.className = "lint-empty";
    empty.dataset.testid = "lint-empty";
    empty.textContent = "No issues";
    panel.append(empty);
    host.append(panel);
    return;
  }
  const doc = editor.state.doc;
  const sorted = lintIssues.slice().sort((left, right) => (Number(left.offset) || 0) - (Number(right.offset) || 0));
  for (const issue of sorted) {
    const offset = Math.max(0, Math.min(Number(issue.offset) || 0, doc.length));
    const line = doc.lineAt(offset);
    const warning = issue.severity === "warning";
    const row = document.createElement("button");
    row.type = "button";
    row.className = "lint-row" + (warning ? " is-warning" : " is-error");
    row.dataset.testid = "lint-row";
    row.dataset.offset = String(offset);
    const severity = document.createElement("span");
    severity.className = "lint-row-sev";
    severity.textContent = warning ? "Warning" : "Error";
    const where = document.createElement("span");
    where.className = "lint-row-where";
    where.textContent = `Line ${line.number}`;
    const message = document.createElement("span");
    message.className = "lint-row-msg";
    message.textContent = issue.message || (warning ? "Warning" : "Error");
    row.append(severity, where, message);
    row.addEventListener("click", () => {
      const cursor = Math.max(0, Math.min(offset, editor.state.doc.length));
      editor.focus();
      editor.dispatch({
        selection: { anchor: cursor },
        scrollIntoView: true,
      });
    });
    panel.append(row);
  }
  host.append(panel);
}

function materialIcon(name, className) {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("class", className ? `icon ${className}` : "icon");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("width", "14");
  svg.setAttribute("height", "14");
  svg.setAttribute("aria-hidden", "true");
  const use = document.createElementNS("http://www.w3.org/2000/svg", "use");
  use.setAttribute("href", `/vendor/icons/${name}.svg#icon`);
  svg.append(use);
  return svg;
}

function fastForwardIcon() {
  return materialIcon("fast_forward", "ff-icon");
}

function showOpenFile(path) {
  state.path = path || "";
  const name = document.querySelector("#file-name");
  let text = name.querySelector(".file-name-text");
  if (!text) {
    text = document.createElement("span");
    text.className = "file-name-text";
    name.replaceChildren(text);
  }
  const viewOnly = viewOnlyFile(state.path);
  text.textContent = state.path ? state.path.split("/").pop() : "No file open";
  setTip(name, viewOnly ? "View only" : "");
  name.classList.toggle("is-open", Boolean(state.path));
  setViewOnly(viewOnly);
  const running = !stopButton.classList.contains("hidden");
  runButton.disabled = viewOnly || running;
  runButton.classList.toggle("hidden", viewOnly || running);
  runFileButton.classList.toggle("hidden", !state.path || viewOnly);
  runFileButton.disabled = !state.path || viewOnly || runButton.disabled;
  if (!state.path) {
    state.entries = [];
    showResults([]);
  }
  syncClearResults();
  refreshQueryKinds();
}

function syncClearResults() {
  const open = Boolean(state.path) && !viewOnlyFile(state.path);
  clearResultsButton.classList.toggle("hidden", !open);
  clearResultsButton.disabled = !open || runButton.disabled;
}

let resultsRequest = 0;

async function loadFileResults(path) {
  const request = ++resultsRequest;
  if (!path) {
    state.entries = [];
    showResults([]);
    return;
  }
  const payload = await api("/api/query-results?path=" + encodeURIComponent(path));
  if (request !== resultsRequest || path !== state.path) return;
  state.entries = payload.results || [];
  showResults(state.entries);
}

async function clearFileResults(path) {
  // The editor Run button is also disabled for a view-only file. Clearing a
  // folder, or another .dql file, must still work. A run in progress must not.
  if (!path || !stopButton.classList.contains("hidden")) return;
  try {
    const payload = await api("/api/query-results/clear", { method: "POST", body: { path } });
    const cleared = payload.paths || [];
    if (state.path && cleared.includes(state.path)) {
      state.entries = [];
      showResults([]);
    }
  } catch (error) {
    reportError(error);
  }
}

async function storeQueryResult(path, query, result, success) {
  if (!path) {
    preferFreshResult();
    showResults([{ query, result, success }]);
    return;
  }
  await api("/api/query-results", {
    method: "POST",
    body: { path, query, result, success: Boolean(success) },
  });
  if (path === state.path) {
    preferFreshResult();
    await loadFileResults(path);
  }
}

function resultList(result) {
  if (Array.isArray(result)) return result;
  if (result && typeof result === "object") return [result];
  return [];
}

async function storeStatementResults(path, text, results) {
  const spans = statementSpans(text || "");
  const entries = results.map((result, index) => {
    const span = spans[index];
    const sliced = span ? String(text || "").slice(span.from, span.to).trim() : "";
    return {
      query: String(result.statement || sliced || "").trim(),
      result,
      success: Boolean(result.ok),
    };
  });
  if (!path) {
    preferFreshResult();
    showResults(entries);
    return;
  }
  for (const entry of entries) {
    await api("/api/query-results", {
      method: "POST",
      body: { path, query: entry.query, result: entry.result, success: entry.success },
    });
  }
  if (path === state.path) {
    preferFreshResult();
    await loadFileResults(path);
  }
}

let resultPin = null;

function releaseResultPin() {
  if (!resultPin) return;
  resultPin.abort();
  resultPin = null;
}

// History is oldest-first, so the latest result is last. A trailing spacer
// makes a short last result able to sit at the top of the pane; scrolling
// up uncovers the older results above it.
function pinLatestResult() {
  releaseResultPin();
  const latest = resultBody.querySelector(".query-result:last-of-type");
  if (!latest) return;
  const shell = latest.querySelector(".result-shell") || latest;
  const spacer = document.createElement("div");
  spacer.className = "result-scroll-spacer";
  spacer.setAttribute("aria-hidden", "true");
  resultBody.append(spacer);
  const controller = new AbortController();
  resultPin = controller;
  let stick = true;
  let fitting = false;
  const metrics = () => {
    const style = getComputedStyle(shell);
    const marginTop = parseFloat(style.marginTop) || 0;
    const marginBottom = parseFloat(style.marginBottom) || 0;
    return {
      marginTop,
      block: marginTop + shell.offsetHeight + marginBottom,
      top: Math.max(0, shell.offsetTop - marginTop),
    };
  };
  const fit = () => {
    fitting = true;
    const { block, top } = metrics();
    spacer.style.height = Math.max(0, resultBody.clientHeight - block) + "px";
    if (stick && Math.abs(resultBody.scrollTop - top) > 1) resultBody.scrollTop = top;
    fitting = false;
  };
  resultBody.addEventListener("scroll", () => {
    if (fitting) return;
    stick = Math.abs(resultBody.scrollTop - metrics().top) <= 2;
  }, { signal: controller.signal, passive: true });
  const observer = new ResizeObserver(() => fit());
  controller.signal.addEventListener("abort", () => observer.disconnect());
  observer.observe(resultBody);
  observer.observe(shell);
  fit();
}

function setResultCount() {
  if (resultPane === "lint") {
    const total = lintIssues.length;
    resultCount.textContent = total === 1 ? "1 issue" : total + " issues";
    return;
  }
  const historyCount = state.entries.length + state.mcpReads.length;
  const total = resultPane === "history" ? historyCount : (state.entries.length ? 1 : 0);
  resultCount.textContent = total === 1 ? "1 result" : total + " results";
}

function showResults(entries) {
  state.entries = Array.isArray(entries) ? entries.slice() : [];
  renderActivePane();
}

function renderActivePane() {
  releaseResultPin();
  syncResultTabs();
  setResultCount();
  resultBody.replaceChildren();
  closeSchemaIfResult();
  closeRowPop();
  resultMeta.textContent = "";
  if (resultPane === "lint") {
    renderLint(resultBody);
    return;
  }
  const visible = resultPane === "history"
    ? state.entries.concat(state.mcpReads)
    : state.entries.slice(-1);
  if (!visible.length) return;
  const latestItems = state.entries.reduce((found, item, itemIndex) => (
    resultList(item.result).some((part) => part && part.ok && part.kind === "items" && !listedItemTables(part))
      ? itemIndex
      : found
  ), -1);
  visible.forEach((entry, visibleIndex) => {
    const index = resultPane === "history" ? visibleIndex : state.entries.length - 1;
    const block = document.createElement("section");
    block.className = "query-result" + (entry.success ? "" : " is-error");
    block.dataset.testid = "query-result";
    const body = document.createElement("div");
    renderResults(resultList(entry.result), body, index === latestItems, entry.id || "");
    block.append(queryShell(entry.query, body));
    resultBody.append(block);
  });
  if (resultPane === "history" && visible.length > 1) pinLatestResult();
}

function setEditorText(text, options = {}) {
  const current = editorText();
  if (current === text) return;
  let anchor = 0;
  if (options.keepCursor) {
    const head = editor.state.selection.main.head;
    const limit = Math.min(head, current.length, text.length);
    let index = 0;
    while (index < limit && current[index] === text[index]) index += 1;
    anchor = index;
  }
  state.suppressSave = true;
  editor.dispatch({
    changes: { from: 0, to: editor.state.doc.length, insert: text },
    selection: { anchor },
    annotations: Transaction.addToHistory.of(false),
  });
  state.suppressSave = false;
}

function startEvents() {
  if (state.eventsLive || state.eventsStarted) return;
  state.eventsStarted = true;
  void readEvents();
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "visible" && !state.eventsLive) {
      void catchUpFiles();
    }
  });
}

async function readEvents() {
  let delay = 500;
  let reconnecting = false;
  while (state.eventsStarted) {
    state.eventsLive = false;
    try {
      const response = await fetchServer(
        "/api/events?id=" + encodeURIComponent(state.clientId),
        { headers: { Accept: "text/event-stream" } },
      );
      if (response.status === 401) return;
      if (!response.ok || !response.body) throw new Error("event stream " + response.status);
      if (reconnecting) await catchUpFiles();
      reconnecting = true;
      state.eventsLive = true;
      delay = 500;
      await readEventStream(response.body);
    } catch (error) {
      if (error && error.serverAway) {
        /* fetch already opened the retry dialog */
      }
    }
    state.eventsLive = false;
    await new Promise((resolve) => setTimeout(resolve, delay));
    delay = Math.min(delay * 2, 8000);
  }
}

async function readEventStream(body) {
  const reader = body.getReader();
  const decoder = new TextDecoder();
  let buffer = "";
  while (true) {
    const { value, done } = await reader.read();
    if (done) return;
    buffer += decoder.decode(value, { stream: true });
    let split = buffer.indexOf("\n\n");
    while (split >= 0) {
      handleEventFrame(buffer.slice(0, split));
      buffer = buffer.slice(split + 2);
      split = buffer.indexOf("\n\n");
    }
  }
}

function handleEventFrame(frame) {
  let event = "message";
  const data = [];
  for (const line of frame.split("\n")) {
    if (!line || line.startsWith(":")) continue;
    if (line.startsWith("event:")) event = line.slice(6).trim();
    else if (line.startsWith("data:")) data.push(line.slice(5).replace(/^ /, ""));
  }
  if (!data.length) return;
  let payload = {};
  try {
    payload = JSON.parse(data.join("\n"));
  } catch {
    return;
  }
  if (event === "tree") {
    refreshTree().catch((error) => reportError(error));
  } else if (event === "tables") {
    const names = Array.isArray(payload.tables)
      ? payload.tables.filter((name) => typeof name === "string" && name)
      : [];
    for (const name of names) {
      refreshOneTable(name).catch((error) => reportError(error));
    }
  } else if (event === "presence") {
    renderPresence(payload.clients || []);
    aiPage?.setClients(payload.clients || []);
  } else if (event === "file") {
    void onFileEvent(payload);
  } else if (event === "grants") {
    loadTables().catch((error) => reportError(error));
    if (!document.querySelector("#grant-panel").hidden) {
      openGrantPanel().catch((error) => reportError(error));
    }
    aiPage?.refresh().catch((error) => reportError(error));
  } else if (event === "grant-request") {
    onGrantRequest(payload);
  } else if (event === "mcp") {
    paintMcpToggle(Boolean(payload.enabled));
  } else if (event === "cache-key") {
    state.cacheKey?.unlocked();
  } else if (event === "mcp-read") {
    appendMcpRead(payload);
  }
}

function appendMcpRead(payload) {
  const table = String(payload.table || "").trim();
  if (!table) return;
  const rows = Number(payload.rows) || 0;
  const when = new Date().toLocaleTimeString(undefined, {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
  const text = `MCP read ${table}: ${rows} ${rows === 1 ? "row" : "rows"}`;
  state.mcpReads.push({
    query: text,
    success: true,
    mcp: true,
    result: {
      ok: true,
      kind: "status",
      message: `${text} · ${when}`,
      statement: text,
    },
  });
  if (resultPane === "history") renderActivePane();
  aiPage?.paintReads();
}

async function catchUpFiles() {
  try {
    await refreshTree();
  } catch (error) {
    reportError(error);
  }
  await pullOpenFile();
}

async function onFileEvent(payload) {
  const path = payload.path;
  if (!path || state.disk?.path !== path || dataFile(path)) return;
  if (state.saveFlight && state.saveFlight.path === path) return;
  if (payload.revision && payload.revision === state.disk.revision) return;
  if (payload.revision === "missing") {
    await adoptExternal(path, { missing: true, text: "", revision: "missing", path }, state.fileEpoch);
    return;
  }
  await pullOpenFile();
}

function watchIsCurrent(path, epoch, seen, watchId) {
  return state.watchSeq === watchId
    && state.fileEpoch === epoch
    && state.disk?.path === path
    && state.disk?.revision === seen
    && !state.saveFlight
    && !state.applyingDisk;
}

async function pullOpenFile() {
  const path = state.disk?.path;
  if (!path || dataFile(path) || state.applyingDisk || state.saveFlight || state.adopting) return;
  const epoch = state.fileEpoch;
  const seen = state.disk.revision;
  const watchId = ++state.watchSeq;
  let file;
  try {
    file = await api("/api/file?path=" + encodeURIComponent(path));
  } catch (error) {
    if (!watchIsCurrent(path, epoch, seen, watchId)) return;
    if (error.payload?.missing) {
      if (docFile(path)) {
        state.fileEpoch += 1;
        state.disk = null;
        showOpenFile("");
        setMode("query");
        void refreshTree();
        return;
      }
      await adoptExternal(path, { missing: true, text: "", revision: "missing", path }, epoch);
    }
    return;
  }
  if (!watchIsCurrent(path, epoch, seen, watchId)) return;
  if (docFile(path)) {
    if (!file.revision || file.revision === seen) {
      state.notedExternal = null;
      return;
    }
    state.disk = { path, text: file.text, revision: file.revision };
    state.notedExternal = null;
    if (state.path === path) showDocument(path, file.text);
    return;
  }
  if (!file.revision || file.revision === seen) {
    state.notedExternal = null;
    return;
  }
  await adoptExternal(path, file, epoch);
}

async function adoptExternal(path, file, epoch) {
  if (state.fileEpoch !== epoch || state.disk?.path !== path) return;
  const missing = Boolean(file.missing);
  const diskText = missing ? "" : String(file.text ?? "");
  const incomingRevision = missing ? "missing" : String(file.revision || "");
  const edited = editorText();
  const baseText = state.disk?.text ?? "";
  if (!missing && diskText === edited) {
    state.disk = { path, text: diskText, revision: incomingRevision };
    state.notedExternal = null;
    scheduleLint();
    return;
  }
  const unsaved = edited !== baseText;
  if (unsaved && incomingRevision && incomingRevision === state.notedExternal) return;
  if (state.adopting) {
    state.adoptQueued = { path, file, epoch };
    return;
  }
  state.adopting = true;
  state.applyingDisk = true;
  try {
    if (unsaved) {
      const patch = unifiedDiff(baseText, diskText, path);
      state.patches.push({
        path,
        patch: patch || (missing
          ? "The file was removed on disk.\n"
          : "The file changed on disk.\n"),
        missing,
      });
      if (state.patches.length > 20) state.patches.shift();
      state.notedExternal = incomingRevision;
      syncPatchRecall();
      showPatchModal(state.patches.length - 1);
      scheduleLint();
      return;
    }
    clearTimeout(state.saveTimer);
    state.notedExternal = null;
    if (missing) {
      state.fileEpoch += 1;
      state.disk = null;
      state.saveFlight = null;
      setEditorText("");
      showOpenFile("");
      scheduleLint();
      void refreshTree();
    } else {
      state.disk = { path, text: diskText, revision: incomingRevision };
      setEditorText(diskText, { keepCursor: true });
      scheduleLint();
    }
  } finally {
    state.applyingDisk = false;
    state.adopting = false;
    const queued = state.adoptQueued;
    state.adoptQueued = null;
    if (queued && queued.epoch === state.fileEpoch && state.disk?.path === queued.path) {
      await adoptExternal(queued.path, queued.file, queued.epoch);
    }
  }
}

function syncPatchRecall() {
  const button = document.querySelector("#patch-recall");
  const count = state.patches.length;
  button.classList.toggle("hidden", count === 0);
  button.textContent = count === 1 ? "Unsaved patch" : count + " unsaved patches";
}

function showPatchModal(index) {
  const entry = state.patches[index];
  if (!entry) return;
  state.patchIndex = index;
  const title = document.querySelector("#patch-pop-title");
  const note = document.querySelector("#patch-pop-note");
  title.textContent = entry.missing ? "File removed on disk" : "File changed on disk";
  note.textContent = entry.missing
    ? entry.path + " was removed. Your editor still has your unsaved edits. This patch is what was on disk, kept in this tab."
    : entry.path + " changed on disk. Your editor still has your unsaved edits. This patch is that change, kept in this tab.";
  document.querySelector("#patch-pop-body").textContent = entry.patch;
  const many = state.patches.length > 1;
  document.querySelector(".patch-pop-nav").hidden = !many;
  document.querySelector("#patch-prev").hidden = !many;
  document.querySelector("#patch-next").hidden = !many;
  document.querySelector("#patch-count").hidden = !many;
  document.querySelector("#patch-count").textContent = (index + 1) + " of " + state.patches.length;
  const dialog = document.querySelector("#patch-pop");
  if (!dialog.open) dialog.showModal();
}

document.querySelector("#patch-pop-close").addEventListener("click", () => {
  document.querySelector("#patch-pop").close();
});
document.querySelector("#patch-recall").addEventListener("click", () => {
  showPatchModal(state.patches.length - 1);
});
document.querySelector("#patch-prev").addEventListener("click", () => {
  showPatchModal(Math.max(0, state.patchIndex - 1));
});
document.querySelector("#patch-next").addEventListener("click", () => {
  showPatchModal(Math.min(state.patches.length - 1, state.patchIndex + 1));
});
document.querySelector("#patch-copy").addEventListener("click", async () => {
  const text = document.querySelector("#patch-pop-body").textContent || "";
  const button = document.querySelector("#patch-copy");
  try {
    await navigator.clipboard.writeText(text);
    button.textContent = "Copied";
  } catch {
    button.textContent = "Copy failed";
  }
  setTimeout(() => {
    button.textContent = "Copy patch";
  }, 1200);
});

let presenceKey = "";
let presenceTipAnchor = null;

function renderPresence(clients) {
  const host = document.querySelector("#presence");
  const mark = document.querySelector(".brand-mark");
  const bar = document.querySelector("header.top");
  const key = state.clientId + "\n" + clients.map((client) => [client.id, client.kind, client.label, client.color].join("\t")).join("\n");
  if (key === presenceKey) return;
  presenceKey = key;
  hidePresenceTip();
  host.replaceChildren();
  mark.querySelector(".presence-icon")?.remove();
  const labels = [];
  let selfClient = null;
  for (const client of clients) {
    const self = client.id === state.clientId && client.kind !== "mcp";
    const label = client.label || (client.kind === "mcp" ? "M" : "W");
    const name = self ? label + ", this window" : label;
    labels.push(label);
    const icon = document.createElement("span");
    icon.className = "presence-icon" + (self ? " is-self" : "");
    icon.dataset.kind = client.kind;
    icon.dataset.label = label;
    icon.role = "listitem";
    if (client.kind === "mcp") {
      icon.tabIndex = 0;
      icon.style.setProperty("--ping", client.color || "var(--teal-ink)");
      icon.addEventListener("click", (event) => {
        event.stopPropagation();
        hidePresenceTip();
        openGrantPanel().catch((error) => reportError(error));
      });
      icon.addEventListener("keydown", (event) => {
        if (event.key !== "Enter" && event.key !== " ") return;
        event.preventDefault();
        openGrantPanel().catch((error) => reportError(error));
      });
    }
    icon.setAttribute("aria-label", name);
    icon.setAttribute("aria-describedby", "presence-tip");
    icon.style.background = client.color || "#64748b";
    icon.textContent = label;
    if (self) {
      selfClient = client;
      mark.prepend(icon);
    } else {
      host.append(icon);
    }
  }
  host.setAttribute("aria-label", labels.length ? "Connected: " + labels.join(", ") : "Connected clients");
  syncGrantPing(grantPingRequests);
  fillPresenceTip(clients, selfClient);
  if (selfClient && selfClient.label) {
    document.title = "dqlrs: " + selfClient.label;
    bar.dataset.identity = selfClient.label;
    bar.style.setProperty("--identity", selfClient.color || "#64748b");
  }
}

function fillPresenceTip(clients, selfClient) {
  const tip = document.querySelector("#presence-tip");
  tip.replaceChildren();
  const count = document.createElement("p");
  count.className = "presence-tip-count";
  count.textContent = clients.length === 1 ? "1 client connected" : clients.length + " clients connected";
  tip.append(count);
  if (selfClient && selfClient.label) {
    const self = document.createElement("p");
    self.className = "presence-tip-self";
    self.textContent = "This window is " + selfClient.label;
    tip.append(self);
  }
  const groups = [
    ["Web", clients.filter((client) => client.kind !== "mcp")],
    ["MCP", clients.filter((client) => client.kind === "mcp")],
  ];
  for (const [name, group] of groups) {
    if (!group.length) continue;
    const line = document.createElement("p");
    line.className = "presence-tip-kind";
    line.textContent = name + ": " + group.map((client) => client.label || name[0]).join(", ");
    tip.append(line);
  }
}

document.querySelector("#grant-panel-close").addEventListener("click", () => {
  document.querySelector("#grant-panel").hidden = true;
});

let grantPanelGrants = [];
let grantPingRequests = [];

function syncGrantPing(requests) {
  const waiting = waitingLabels(requests);
  for (const icon of document.querySelectorAll(".presence-icon[data-kind='mcp']")) {
    const label = icon.dataset.label || icon.textContent || "M";
    const ping = waiting.has(label);
    icon.classList.toggle("is-ping", ping);
    const base = label;
    icon.setAttribute("aria-label", ping ? base + ", access requested" : base);
  }
}

function onGrantRequest(payload) {
  const requests = Array.isArray(payload.requests) ? payload.requests : [];
  grantPingRequests = requests;
  syncGrantPing(requests);
  aiPage?.setAccess({ requests });
  const panel = document.querySelector("#grant-panel");
  if (panel.hidden) return;
  renderGrantPanel({ requests, grants: grantPanelGrants });
}

async function openGrantPanel() {
  const payload = await api("/api/mcp-access");
  const requests = Array.isArray(payload.requests) ? payload.requests : [];
  grantPingRequests = requests;
  syncGrantPing(requests);
  renderGrantPanel(payload);
  document.querySelector("#grant-panel").hidden = false;
}

function renderGrantPanel(payload) {
  // The AI page lists the same requests and grants; its buttons come back here too.
  aiPage?.setAccess(payload);
  const body = document.querySelector("#grant-panel-body");
  body.replaceChildren();
  const requests = Array.isArray(payload.requests) ? payload.requests : [];
  if (Array.isArray(payload.grants)) grantPanelGrants = payload.grants;
  const grants = grantPanelGrants;
  if (!requests.length) {
    const empty = document.createElement("p");
    empty.className = "grant-meta";
    empty.textContent = "No pending requests.";
    body.append(empty);
  }
  for (const request of requests) {
    body.append(renderGrantRequest(request));
  }
  const grantedHead = document.createElement("p");
  grantedHead.className = "grant-section";
  grantedHead.textContent = "Granted";
  body.append(grantedHead);
  if (!grants.length) {
    const empty = document.createElement("p");
    empty.className = "grant-meta";
    empty.textContent = "No grants yet.";
    body.append(empty);
  }
  for (const grant of grants) {
    const row = document.createElement("div");
    row.className = "grant-granted";
    const text = document.createElement("p");
    text.textContent = `${grant.table} · MCP read · ${grant.granted}`;
    row.append(text);
    body.append(row);
  }
}

function renderGrantRequest(request) {
  const block = document.createElement("div");
  block.className = "grant-request";
  const who = document.createElement("p");
  who.className = "grant-meta";
  const gone = request.connected ? "" : " · no longer connected";
  who.textContent = `${request.label || "M"} · ${request.id}${gone}`;
  const query = highlightedQuery(request.query || "", "grant-query");
  query.dataset.testid = "grant-query";
  block.append(who, query);
  // The rows first, then what the check found in them.
  const rows = Array.isArray(request.rows) ? request.rows : [];
  if (rows.length) {
    block.append(renderGrantRows(rows, request.total));
  }
  if (request.classification && request.classification.line) {
    const opaque = Array.isArray(request.classification.opaque) && request.classification.opaque.length > 0;
    const clear = String(request.classification.line).startsWith("No sensitive") && !opaque;
    block.append(noteCard(request.classification.line, clear ? "info" : "alert"));
  }
  const actions = document.createElement("div");
  actions.className = "grant-actions";
  const run = document.createElement("button");
  run.type = "button";
  run.className = "btn";
  run.textContent = request.status === "ran" ? "Run again" : "Run";
  run.addEventListener("click", () => {
    run.disabled = true;
    api("/api/mcp-access/run", { method: "POST", body: { request: request.id } })
      .then((payload) => renderGrantPanel(payload))
      .catch((error) => reportError(error))
      .finally(() => {
        run.disabled = false;
      });
  });
  actions.append(run);
  if (request.status === "ran") {
    const grant = document.createElement("button");
    grant.type = "button";
    grant.className = "btn btn-primary";
    grant.textContent = "Grant";
    grant.addEventListener("click", () => {
      api("/api/mcp-access/grant", { method: "POST", body: { request: request.id } })
        .then((payload) => renderGrantPanel(payload))
        .catch((error) => reportError(error));
    });
    actions.append(grant);
  }
  const deny = document.createElement("button");
  deny.type = "button";
  deny.className = "btn";
  deny.textContent = "Deny";
  deny.addEventListener("click", () => {
    api("/api/mcp-access/deny", { method: "POST", body: { request: request.id } })
      .then((payload) => renderGrantPanel(payload))
      .catch((error) => reportError(error));
  });
  actions.append(deny);
  block.append(actions);
  return block;
}

function renderGrantRows(rows, total) {
  const wrap = document.createElement("div");
  const frame = document.createElement("div");
  frame.className = "grant-rows result-body result-table";
  frame.append(dataTable(rows));
  wrap.append(frame);
  // The server sends every row a grant would cover, so the person can scroll through all of them.
  const more = document.createElement("p");
  more.className = "grant-meta";
  more.dataset.testid = "grant-row-count";
  more.textContent =
    typeof total === "number" && total > rows.length
      ? `Showing ${rows.length} of ${total} rows`
      : `All ${rows.length} ${rows.length === 1 ? "row" : "rows"} the grant covers`;
  wrap.append(more);
  return wrap;
}

function hidePresenceTip() {
  presenceTipAnchor = null;
  const tip = document.querySelector("#presence-tip");
  if (tip) tip.hidden = true;
}

function placePresenceTip(icon) {
  const tip = document.querySelector("#presence-tip");
  if (!tip || !tip.childElementCount) return;
  tip.hidden = false;
  presenceTipAnchor = icon;
  const rect = icon.getBoundingClientRect();
  const box = tip.getBoundingClientRect();
  let top = rect.bottom + 8;
  let left = rect.left > window.innerWidth * 0.6 ? rect.right - box.width : rect.left;
  if (top + box.height > window.innerHeight - 8) top = Math.max(8, rect.top - box.height - 8);
  left = Math.max(8, Math.min(left, window.innerWidth - box.width - 8));
  tip.style.top = top + "px";
  tip.style.left = left + "px";
}

let presenceTipTimer = 0;
document.addEventListener("mouseover", (event) => {
  const icon = event.target.closest && event.target.closest(".presence-icon");
  if (!icon || icon === presenceTipAnchor) return;
  clearTimeout(presenceTipTimer);
  presenceTipTimer = setTimeout(() => {
    if (icon.isConnected) placePresenceTip(icon);
  }, tipDelay(icon));
});

document.addEventListener("mouseout", (event) => {
  const icon = event.target.closest && event.target.closest(".presence-icon");
  if (!icon || icon.contains(event.relatedTarget)) return;
  clearTimeout(presenceTipTimer);
  if (presenceTipAnchor === icon) hidePresenceTip();
});

function currentRunRange() {
  const selection = editor.state.selection.main;
  return runTarget(editor.state.doc.toString(), selection.head, selection.anchor);
}

function paintRunMarks() {
  editor.dispatch({
    effects: setRunStatuses.of(markersForRunStatus(editor.state.doc, runMarks)),
  });
}

function markStatement(from, status) {
  if (typeof from !== "number") return;
  const existing = runMarks.find((mark) => mark.from === from);
  if (existing) existing.status = status;
  else runMarks.push({ from, status });
  paintRunMarks();
  if (status === "error") scrollEditorTo(from);
}

function statementCodePos(pos) {
  const src = editor.state.doc.toString();
  const start = Math.max(0, Math.min(pos, src.length));
  let i = start;
  while (i < src.length) {
    const ch = src[i];
    const nxt = src[i + 1] || "";
    if (ch === "-" && nxt === "-") {
      while (i < src.length && src[i] !== "\n") i += 1;
      if (src[i] === "\n") i += 1;
      continue;
    }
    if (ch === ";") return start;
    if (!/\s/.test(ch)) return i;
    i += 1;
  }
  return start;
}

function scrollEditorTo(pos) {
  if (typeof pos !== "number") return;
  const clamped = statementCodePos(pos);
  const place = () => {
    const block = editor.lineBlockAt(clamped);
    const scroller = editor.scrollDOM;
    const line = Math.max(1, block.bottom - block.top);
    const top = block.top - Math.max(0, (scroller.clientHeight - line) / 2);
    scroller.scrollTop = Math.max(0, top);
  };
  editor.dispatch({
    selection: { anchor: clamped },
    scrollIntoView: true,
    effects: EditorView.scrollIntoView(clamped, { y: "center" }),
  });
  place();
  requestAnimationFrame(place);
}

function changesSchema(statement) {
  const stripped = String(statement || "").replace(/--[^\n]*/g, " ").trim();
  return /^(?:create|drop|alter)\s+table\b/i.test(stripped);
}

function invalidateCatalog() {
  state.catalog = null;
  catalogPromise = null;
  catalogRequest += 1;
}

async function ensureCatalog() {
  if (state.catalog) return state.catalog;
  if (catalogPromise) return catalogPromise;
  const request = ++catalogRequest;
  catalogPromise = api("/api/tables")
    .then((payload) => {
      if (request !== catalogRequest) return state.catalog || [];
      state.catalog = payload.tables || [];
      return state.catalog;
    })
    .finally(() => {
      if (request === catalogRequest) catalogPromise = null;
    });
  return catalogPromise;
}

function siteAt(pos) {
  const src = editor.state.doc.toString();
  const end = Math.max(0, Math.min(pos, src.length));
  let start = 0;
  let quote = null;
  let comment = false;
  for (let i = 0; i < end; i += 1) {
    const ch = src[i];
    const nxt = src[i + 1] || "";
    if (comment) {
      if (ch === "\n") comment = false;
      continue;
    }
    if (quote) {
      if (ch === "\\") i += 1;
      else if (ch === quote) quote = null;
      continue;
    }
    if (ch === "-" && nxt === "-") {
      comment = true;
      i += 1;
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
      continue;
    }
    if (ch === ";") start = i + 1;
  }
  if (quote || comment) return null;
  const statement = src.slice(start, end);
  const table = statement.match(/(?:^|[\s(,])(?:from|into)\s+([A-Za-z_][A-Za-z0-9_.-]*)?$/i);
  if (table) return { kind: "table", prefix: table[1] || "" };
  const key = statement.match(/(?:^|[\s(,])(?:where|and|or)\s+([A-Za-z_][A-Za-z0-9_.-]*)?$/i);
  if (!key) return null;
  const named = statement.match(/\b(?:from|into)\s+([A-Za-z_][A-Za-z0-9_.-]*)/i);
  if (!named) return null;
  return { kind: "key", prefix: key[1] || "", table: named[1] };
}

function suggestionsFor(tables, site) {
  const needle = site.prefix.toLowerCase();
  if (site.kind === "table") {
    return tables
      .filter((table) => table.name.toLowerCase().startsWith(needle))
      .slice(0, 50)
      .map((table) => ({ name: table.name, role: "" }));
  }
  const wanted = site.table.toLowerCase();
  const found = tables.find((table) => table.name === site.table)
    || tables.find((table) => table.name.toLowerCase() === wanted);
  return ((found && found.keys) || [])
    .filter((key) => String(key.name || "").toLowerCase().startsWith(needle))
    .slice(0, 50)
    .map((key) => ({ name: key.name, role: key.role || "" }));
}

function scheduleComplete() {
  const pos = editor.state.selection.main.head;
  const site = siteAt(pos);
  if (!site) {
    closeComplete();
    return;
  }
  const seq = ++completeSeq;
  ensureCatalog().then((tables) => {
    if (seq !== completeSeq) return;
    const nowPos = editor.state.selection.main.head;
    const now = siteAt(nowPos);
    if (!now || now.kind !== site.kind || now.prefix !== site.prefix || now.table !== site.table) return;
    const items = suggestionsFor(tables, now);
    if (!items.length) {
      closeComplete();
      return;
    }
    openComplete(items, now, nowPos);
  }).catch(() => {
    if (seq === completeSeq) closeComplete();
  });
}

function openComplete(items, site, pos) {
  completeItems = items;
  completeIndex = Math.min(completeIndex, items.length - 1);
  if (!completeReplace || completeReplace.prefix !== site.prefix || completeReplace.kind !== site.kind) {
    completeIndex = 0;
  }
  completeReplace = { from: pos - site.prefix.length, to: pos, prefix: site.prefix, kind: site.kind };
  completeList.replaceChildren();
  items.forEach((item, index) => {
    const option = document.createElement("button");
    option.type = "button";
    option.className = "complete-option";
    option.dataset.testid = "complete-option";
    option.setAttribute("role", "option");
    const name = document.createElement("span");
    name.className = "complete-name";
    name.textContent = item.name;
    option.append(name);
    if (item.role) {
      const role = document.createElement("span");
      role.className = "complete-role";
      role.textContent = item.role;
      option.append(role);
    }
    option.addEventListener("mousedown", (event) => {
      event.preventDefault();
      completeIndex = index;
    });
    option.addEventListener("click", () => acceptComplete());
    completeList.append(option);
  });
  placeComplete(pos);
  paintCompleteSelection();
}

function placeComplete(pos) {
  const coords = editor.coordsAtPos(pos);
  if (!coords) {
    closeComplete();
    return;
  }
  completeList.hidden = false;
  const width = completeList.offsetWidth;
  const height = completeList.offsetHeight;
  let left = coords.left;
  let top = coords.bottom + 4;
  if (left + width > window.innerWidth - 8) left = Math.max(8, window.innerWidth - width - 8);
  if (top + height > window.innerHeight - 8) top = Math.max(8, coords.top - height - 4);
  completeList.style.left = left + "px";
  completeList.style.top = top + "px";
}

function paintCompleteSelection() {
  const options = [...completeList.children];
  options.forEach((option, index) => {
    option.setAttribute("aria-selected", index === completeIndex ? "true" : "false");
  });
  const selected = options[completeIndex];
  if (!selected) return;
  const top = selected.offsetTop;
  const bottom = top + selected.offsetHeight;
  if (top < completeList.scrollTop) completeList.scrollTop = top;
  else if (bottom > completeList.scrollTop + completeList.clientHeight) {
    completeList.scrollTop = bottom - completeList.clientHeight;
  }
}

function moveComplete(delta) {
  if (completeList.hidden || !completeItems.length) return false;
  completeIndex = (completeIndex + delta + completeItems.length) % completeItems.length;
  paintCompleteSelection();
  return true;
}

function acceptComplete() {
  if (completeList.hidden || !completeItems.length || !completeReplace) return false;
  const name = completeItems[completeIndex].name;
  const { from, to } = completeReplace;
  skipComplete = true;
  editor.dispatch({
    changes: { from, to, insert: name },
    selection: { anchor: from + name.length },
  });
  skipComplete = false;
  closeComplete();
  return true;
}

function dismissComplete() {
  if (completeList.hidden) return false;
  closeComplete();
  return true;
}

function closeComplete() {
  completeSeq += 1;
  completeItems = [];
  completeIndex = 0;
  completeReplace = null;
  if (!completeList) return;
  completeList.replaceChildren();
  completeList.hidden = true;
}

document.addEventListener("mousedown", (event) => {
  if (!completeList || completeList.hidden) return;
  if (completeList.contains(event.target) || editor.dom.contains(event.target)) return;
  closeComplete();
});
editor.scrollDOM.addEventListener("scroll", () => {
  if (completeList.hidden || !completeReplace) return;
  placeComplete(completeReplace.to);
});

function showProgress(done, total) {
  runProgress.hidden = false;
  if (typeof total === "number" && total > 0) {
    runProgress.max = total;
    runProgress.value = Math.min(Math.max(0, done || 0), total);
    resultMeta.textContent = runProgress.value + " / " + total;
  } else {
    runProgress.removeAttribute("value");
    runProgress.removeAttribute("max");
    resultMeta.textContent = "Running…";
  }
}

function hideProgress() {
  runProgress.hidden = true;
  runProgress.removeAttribute("value");
  runProgress.removeAttribute("max");
}

async function readNdjson(response, onEvent) {
  if (!response.ok) {
    const payload = await response.json().catch(() => ({}));
    throw tokenError(response, payload);
  }
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let buffer = "";
  while (true) {
    const { value, done } = await reader.read();
    buffer += decoder.decode(value || new Uint8Array(), { stream: !done });
    let newline = buffer.indexOf("\n");
    while (newline >= 0) {
      const line = buffer.slice(0, newline).trim();
      buffer = buffer.slice(newline + 1);
      if (line) onEvent(JSON.parse(line));
      newline = buffer.indexOf("\n");
    }
    if (done) break;
  }
  if (buffer.trim()) onEvent(JSON.parse(buffer.trim()));
}

async function runSelection() {
  await flushSave();
  const range = currentRunRange();
  const dql = range ? editor.state.sliceDoc(range.from, range.to) : "";
  await runDocuments([{ text: dql, path: state.path, base: range ? range.from : 0 }]);
}

// --- Run files dialog ----------------------------------------------------------------
// "Run file" and "Run folder" in the tree menu list the files first, as a tree, and run
// them after a confirm. Each file gets a dot (waiting, running, ok, error, not run) and a
// summary; the header totals queries, reads, writes, successes, failures, and capacity.

const runPop = document.querySelector("#run-pop");
const runPopTitle = document.querySelector("#run-pop-title");
const runPopKicker = document.querySelector("#run-pop-kicker");
const runPopSummary = document.querySelector("#run-pop-summary");
const runPopTotals = document.querySelector("#run-pop-totals");
const runPopBody = document.querySelector("#run-pop-body");
const runPopStatus = document.querySelector("#run-pop-status");
const runPopStart = document.querySelector("#run-pop-start");
const runPopCancel = document.querySelector("#run-pop-cancel");
const runPopStop = document.querySelector("#run-pop-stop");
const runPopScroll = document.querySelector("#run-pop-scroll");
let runDialog = null;
// Run is Ctrl+Enter (⌘+Enter on a Mac), as in the editor. Esc cancels, stops a run, or closes.
runPopStart.setAttribute("aria-keyshortcuts", macShortcut ? "Meta+Enter" : "Control+Enter");

function setRunPopLabel(button, text) {
  button.querySelector(".btn-label").textContent = text;
}

async function runTargetDocuments(path, kind) {
  if (kind === "dir") return folderDocuments(path);
  const text = path === state.path
    ? editorText()
    : (await api("/api/file?path=" + encodeURIComponent(path))).text;
  return [{ text, path, base: path === state.path ? 0 : null }];
}

/** Open the run dialog for a file or folder from the tree menu.
 * A view-only file disables the editor Run button. That must not block Run file
 * or Run folder, which run other .dql files. A run already in progress still does. */
async function openRunDialog(path, kind) {
  if (!stopButton.classList.contains("hidden") || !path) return;
  await flushSave();
  let documents;
  try {
    documents = await runTargetDocuments(path, kind);
  } catch (error) {
    reportError(error);
    return;
  }
  const files = documents.map((doc) => ({
    doc,
    statements: statementSpans(doc.text || "").length,
    counts: emptyCounts(),
    status: "waiting",
    error: "",
    row: null,
  }));
  runDialog = { path, kind, files, counts: emptyCounts(), running: false, done: false };
  runPopKicker.textContent = kind === "dir" ? "Run folder" : "Run file";
  runPopTitle.textContent = kind === "dir" ? (path === "." ? "Workspace" : path) : path;
  const runnable = files.filter((file) => file.statements > 0);
  const queries = runnable.reduce((sum, file) => sum + file.statements, 0);
  runPopSummary.textContent = runnable.length
    ? `${amountPhrase(runnable.length, "file", "files")} · ${amountPhrase(queries, "query", "queries")}. Files run one at a time, in this order, and stop at the first failure.`
    : "No .dql file here has a statement to run.";
  for (const file of files) if (!file.statements) file.status = "skipped";
  runPopTotals.hidden = true;
  runPopTotals.replaceChildren();
  runPopBody.replaceChildren(buildRunTree(path, kind, files, { tip: setTip }));
  runPopStatus.textContent = "";
  runPopStart.hidden = false;
  runPopStart.disabled = !runnable.length;
  setRunPopLabel(runPopStart, runnable.length === 1 ? "Run 1 file" : `Run ${runnable.length} files`);
  setRunPopLabel(runPopCancel, "Cancel");
  runPopCancel.hidden = false;
  runPopStop.hidden = true;
  runPop.showModal();
  runPopScroll.scrollTop = 0;
  (runnable.length ? runPopStart : runPopCancel).focus();
}

function runDialogFile(doc) {
  return runDialog?.files.find((file) => file.doc === doc) || null;
}

async function startRunDialog() {
  if (!runDialog || runDialog.running || runDialog.done) return;
  const dialog = runDialog;
  dialog.running = true;
  runPopStart.hidden = true;
  runPopCancel.hidden = true;
  runPopStop.hidden = false;
  runPopStatus.textContent = "Running…";
  renderRunTotals(runPopTotals, dialog.counts);
  // A single file opens in the editor first, so its statements get run marks there too.
  if (dialog.kind !== "dir") {
    const file = dialog.files[0];
    if (file.doc.path !== state.path) await openFile(file.doc.path);
    if (state.path === file.doc.path) file.doc = { text: editorText(), path: state.path, base: 0 };
  }
  armRunPane();
  await runDocuments(dialog.files.map((file) => file.doc), {
    fileStart(doc) {
      const file = runDialogFile(doc);
      if (!file) return;
      file.status = "running";
      paintRunFile(file, { tip: setTip });
      file.row?.scrollIntoView({ block: "nearest" });
    },
    result(doc, result) {
      const file = runDialogFile(doc);
      if (!file) return;
      addResultCounts(file.counts, result);
      addResultCounts(dialog.counts, result);
      if (!result.ok) file.error = result.error || result.message || "failed";
      paintRunFile(file, { tip: setTip });
      renderRunTotals(runPopTotals, dialog.counts);
    },
    fileEnd(doc, results, errorMessage) {
      const file = runDialogFile(doc);
      if (!file) return;
      if (errorMessage) file.error = errorMessage;
      const failed = Boolean(errorMessage) || !results.length || results.some((item) => !item.ok);
      file.status = failed ? "error" : "ok";
      paintRunFile(file, { tip: setTip });
    },
  });
  for (const file of dialog.files) {
    if (file.status === "running") {
      file.status = "error";
      file.error = file.error || "Stopped before the file finished";
    } else if (file.status === "waiting") {
      file.status = "skipped";
    }
    paintRunFile(file, { tip: setTip });
  }
  dialog.running = false;
  dialog.done = true;
  renderRunTotals(runPopTotals, dialog.counts);
  const ran = dialog.files.filter((file) => file.status === "ok" || file.status === "error").length;
  const failed = dialog.files.filter((file) => file.status === "error").length;
  const notRun = dialog.files.filter((file) => file.status === "skipped" && file.statements).length;
  const status = failed
    ? `${amountPhrase(failed, "file", "files")} failed of ${ran} run${notRun ? `; ${notRun} not run` : ""}.`
    : `Ran ${amountPhrase(ran, "file", "files")}.`;
  runPopStatus.textContent = status.charAt(0).toUpperCase() + status.slice(1);
  runPopStop.hidden = true;
  runPopCancel.hidden = false;
  setRunPopLabel(runPopCancel, "Close");
  runPopCancel.focus();
}

runPopStart.addEventListener("click", () => {
  void startRunDialog();
});
runPopCancel.addEventListener("click", () => runPop.close());
document.querySelector("#run-pop-close").addEventListener("click", () => {
  if (runDialog?.running) return;
  runPop.close();
});
runPopStop.addEventListener("click", stopRun);
runPop.addEventListener("keydown", (event) => {
  if (event.key !== "Enter" || !(macShortcut ? event.metaKey : event.ctrlKey)) return;
  event.preventDefault();
  if (!runPopStart.hidden && !runPopStart.disabled) void startRunDialog();
});
runPop.addEventListener("cancel", (event) => {
  // Escape during a run stops it (the window handler); the dialog stays to show the result.
  if (runDialog?.running) event.preventDefault();
});
runPop.addEventListener("close", () => {
  if (!runDialog?.running) runDialog = null;
});

async function folderDocuments(path) {
  const root = await api("/api/tree");
  const folder = findTreeNode(root, path);
  if (!folder) return [];
  const documents = [];
  for (const file of dqlFilesUnder(folder)) {
    const text = file.path === state.path
      ? editorText()
      : (await api("/api/file?path=" + encodeURIComponent(file.path))).text;
    documents.push({
      text,
      path: file.path,
      base: file.path === state.path ? 0 : null,
    });
  }
  return documents;
}

function findTreeNode(node, path) {
  if (!node) return null;
  if (node.path === path) return node;
  for (const child of node.children || []) {
    const found = findTreeNode(child, path);
    if (found) return found;
  }
  return null;
}

function dqlFilesUnder(node) {
  const children = node.children || [];
  const files = children.filter((child) => child.type === "file" && dqlFile(child.path));
  const nested = children.filter((child) => child.type === "dir").flatMap(dqlFilesUnder);
  return files.concat(nested);
}

// hooks: optional { fileStart(doc), result(doc, result), fileEnd(doc, results, errorMessage) },
// called as each file runs. The run files dialog uses them for its dots and totals.
async function runDocuments(documents, hooks = {}) {
  const runnable = documents.filter((doc) => statementSpans(doc.text || "").length);
  if (!runnable.length) {
    hideProgress();
    runMarks = [];
    paintRunMarks();
    setRunningFile("");
    if (!state.entries.length) {
      resultMeta.textContent = "Nothing to run";
      releaseResultPin();
      resultBody.replaceChildren();
      closeSchemaIfResult();
      closeRowPop();
    }
    return;
  }
  setRunBusy(true);
  resultMeta.textContent = "Running…";
  closeSchemaIfResult();
  closeRowPop();
  showProgress(null, null);
  let touchedShown = false;
  let active = null;
  try {
    for (const doc of runnable) {
      setRunningFile(doc.path || "");
      const marked = typeof doc.base === "number";
      const origins = marked ? statementSpans(doc.text).map((span) => doc.base + span.from) : [];
      if (marked) {
        runMarks = origins.length ? [{ from: origins[0], status: "running" }] : [];
        paintRunMarks();
      }
      const results = [];
      active = { doc, results };
      hooks.fileStart?.(doc);
      const response = await postRun(doc);
      await readNdjson(response, (event) => {
        if (event.event === "error") throw new Error(event.error || "failed");
        if (event.event === "statement") {
          markStatement(origins[event.index], "running");
          showProgress(null, null);
          return;
        }
        if (event.event === "progress") {
          showProgress(event.done, event.total);
          return;
        }
        if (event.event === "result") {
          const result = event.result || {};
          results.push(result);
          hooks.result?.(doc, result);
          markStatement(origins[event.index], result.ok ? "ok" : "error");
          if (result.ok && changesSchema(result.statement)) invalidateCatalog();
        }
      });
      await storeStatementResults(doc.path || "", doc.text, results);
      hooks.fileEnd?.(doc, results, null);
      const failed = results.findIndex((item) => !item.ok);
      if (marked && failed >= 0) scrollEditorTo(origins[failed]);
      if ((doc.path || "") === state.path) touchedShown = true;
      if (!results.length || results.some((item) => !item.ok)) break;
    }
  } catch (error) {
    if (error && (error.serverAway || error.cancelled)) return;
    if (isUnreachable(error)) {
      showServerAway();
      return;
    }
    const running = runMarks.find((mark) => mark.status === "running");
    if (running) {
      running.status = "error";
      paintRunMarks();
      scrollEditorTo(running.from);
    }
    const doc = active ? active.doc : runnable[0];
    const done = active ? active.results : [];
    if (doc) hooks.fileEnd?.(doc, done, error.message || "failed");
    if (doc) {
      try {
        if (done.length) await storeStatementResults(doc.path || "", doc.text, done);
        const spans = statementSpans(doc.text || "");
        const span = spans[done.length];
        const query = span ? doc.text.slice(span.from, span.to).trim() : "";
        await storeQueryResult(doc.path || "", query, {
          statement: query,
          ok: false,
          kind: "text",
          message: error.message,
          error: error.message,
        }, false);
        if (span && typeof doc.base === "number") scrollEditorTo(doc.base + span.from);
        if ((doc.path || "") === state.path) touchedShown = true;
      } catch (storeError) {
        resultMeta.textContent = "";
        resultBody.append(note(storeError.message || error.message, true));
      }
    } else {
      resultMeta.textContent = "";
      resultBody.append(note(error.message, true));
    }
  } finally {
    setRunningFile("");
    hideProgress();
    setRunBusy(false);
    if (state.path && !touchedShown) {
      try {
        await loadFileResults(state.path);
      } catch {
        /* the finished runs are already on disk */
      }
    }
  }
}

function renderResults(results, host, markTable = !host, resultId = "") {
  const target = host || resultBody;
  target.replaceChildren();
  if (!host) {
    closeSchemaIfResult();
    closeRowPop();
  }
  const dataItems = results.filter((item) => item.ok && item.kind === "items" && !listedItemTables(item));
  let explainSteps = 0;
  let otherNotes = 0;
  let listedTables = 0;
  let itemCards = 0;
  let itemRows = 0;
  for (const item of results) {
    if (item.ok && item.kind === "help") {
      otherNotes += 1;
      target.append(helpCard(item.help, item.message));
      continue;
    }
    if (item.ok && item.kind === "items") {
      const listed = listedItemTables(item);
      if (listed) {
        otherNotes += 1;
        listedTables = listed.tables.length;
        target.append(intelligentSummary(listed.note, listed.summary, listed.tables, listed.cache));
        continue;
      }
      const rows = item.items || [];
      const tableName = tableNameFromStatement(item.statement);
      const last = markTable && item === dataItems[dataItems.length - 1];
      target.append(resultCard({
        source: "result",
        resultId: resultId || item.id || "",
        title: tableName || "Result",
        statement: item.statement || "",
        rows,
        columns: item.columns || [],
        keys: [],
        elapsedMs: item.elapsed_ms,
        readUnits: item.read_units,
        writeUnits: item.write_units,
      }, last ? "result-table" : ""));
      itemCards += 1;
      itemRows += rows.length;
      continue;
    }
    const plan = item.ok && item.kind === "schema" ? parseExplainPlan(item.message || "") : null;
    if (plan) {
      explainSteps += plan.length;
      target.append(explainPlan(plan));
      continue;
    }
    const listed = item.ok && (item.kind === "schema" || item.kind === "text")
      ? parseLsMessage(item.message || "")
      : null;
    if (listed && listed.description) {
      otherNotes += 1;
      target.append(describeCard(listed.description, listed.note, listed.cache));
      continue;
    }
    if (listed && (listed.tables.length || listed.note)) {
      otherNotes += 1;
      listedTables = listed.tables.length;
      target.append(intelligentSummary(listed.note, listed.summary, listed.tables, listed.cache));
      continue;
    }
    otherNotes += 1;
    const row = note(resultLabel(item), !item.ok);
    if (item.ok && item.kind === "affected") row.classList.add("ok");
    appendCapacity(row, item.read_units, item.write_units);
    target.append(row);
  }
  if (itemCards > 1) return itemCards + " results";
  if (itemCards === 1) return itemRows + (itemRows === 1 ? " row" : " rows");
  if (listedTables > 0) return listedTables + (listedTables === 1 ? " table" : " tables");
  if (explainSteps > 0 && otherNotes === 0) return explainSteps + (explainSteps === 1 ? " step" : " steps");
  const summary = results.length ? "" : "Nothing to run";
  if (!host) resultMeta.textContent = summary;
  return summary;
}

function listedItemTables(item) {
  const listed = parseLsMessage(item.message || "");
  return listed && listed.tables.length ? listed : null;
}

function tableNameFromStatement(statement) {
  const stripped = String(statement || "").replace(/--[^\n]*/g, " ");
  const match = stripped.match(/^\s*(?:analyze\s+)?(?:select|scan)\s+[\s\S]*?\s+from\s+([A-Za-z_][A-Za-z0-9_.-]*)\b/i);
  return match ? match[1] : "";
}

function resultCard(snapshot, tableId) {
  const card = document.createElement("section");
  card.className = "result-card";
  card.dataset.testid = "result-card";
  if (snapshot.title) card.dataset.table = snapshot.title;
  const head = document.createElement("header");
  head.className = "result-card-head";
  const title = document.createElement("span");
  title.className = "result-card-title";
  const name = document.createElement("h2");
  name.className = "result-card-name";
  name.textContent = snapshot.title;
  title.append(name);
  if (snapshot.resultId && schemaColumns(snapshot.rows, snapshot.columns, snapshot.keys).length) {
    const button = schemaIconButton("Show result structure");
    button.classList.add("result-schema");
    button.addEventListener("click", () => openSchema({ resultId: snapshot.resultId }, button));
    title.append(button);
  }
  const meta = document.createElement("span");
  meta.className = "result-card-meta";
  const count = (snapshot.rows || []).length;
  meta.textContent = count + (count === 1 ? " row" : " rows");
  title.append(meta);
  const capacity = formatCapacity(snapshot.readUnits, snapshot.writeUnits);
  if (capacity) title.append(statChip(capacity, "result-card-capacity", "Consumed capacity"));
  const elapsed = formatElapsed(snapshot.elapsedMs);
  if (elapsed) title.append(statChip(elapsed, "result-card-time"));
  head.append(title);
  const body = document.createElement("div");
  body.className = "result-card-body";
  body.append(dataTable(snapshot.rows, tableId, snapshot.columns));
  const face = document.createElement("div");
  face.className = "result-card-face";
  face.append(head, body);
  card.append(face);
  return card;
}

/** The capacity pill after a result line, such as "2 rows inserted", when it used any units. */
function appendCapacity(row, readUnits, writeUnits) {
  const capacity = formatCapacity(readUnits, writeUnits);
  if (!capacity) return;
  // The text keeps its own element, so it reads (and copies) apart from the pill.
  const label = document.createElement("span");
  label.className = "note-label";
  label.dataset.testid = "result-note-label";
  label.append(...row.childNodes);
  row.append(label);
  const stats = document.createElement("span");
  stats.className = "note-stats";
  stats.append(statChip(capacity, "result-note-capacity", "Consumed capacity"));
  row.append(stats);
}

/** A stat pill. `label` is a tooltip, only for a value that is not obvious from its text. */
function statChip(text, testId, label = "") {
  const chip = document.createElement("span");
  chip.className = "result-card-stat";
  chip.dataset.testid = testId;
  if (label) setTip(chip, label);
  chip.textContent = text;
  return chip;
}

function formatElapsed(value) {
  if (!Number.isFinite(value)) return "";
  const ms = Math.max(0, Math.round(value));
  if (ms < 1000) return ms + " ms";
  const seconds = ms / 1000;
  const digits = seconds < 10 ? 1 : 0;
  return seconds.toFixed(digits).replace(/\.0$/, "") + " s";
}

function formatCapacity(readUnits, writeUnits) {
  const parts = [];
  const read = capacityText(readUnits);
  const write = capacityText(writeUnits);
  if (read) parts.push(read + " RCU");
  if (write) parts.push(write + " WCU");
  return parts.join(" · ");
}

function capacityText(value) {
  if (!Number.isFinite(value) || value <= 0) return "";
  const text = formatUnits(value);
  return text === "0" ? "" : text;
}

function queryShell(queryText, content) {
  const shell = document.createElement("div");
  shell.className = "result-shell";
  const visuals = [...content.children];
  const text = String(queryText || "").trim();
  const helpOnly = visuals.length > 0 && visuals.every((node) => node.classList.contains("help-card"));
  if (!text || !visuals.length || helpOnly) {
    shell.append(visuals.length === 1 ? visuals[0] : content);
    return shell;
  }
  const visual = visuals.length === 1 ? visuals[0] : content;
  if (visuals.length !== 1) visual.classList.add("result-query-host");
  const host = visual.classList.contains("result-card")
    ? visual.querySelector(".result-card-face") || visual
    : visual;
  if (host.classList.contains("note")) {
    const inner = document.createElement("div");
    inner.className = "note-text";
    while (host.firstChild) inner.append(host.firstChild);
    host.append(inner);
    host.classList.add("result-query-host");
  }
  const query = highlightedQuery(text, "result-card-query");
  query.dataset.testid = "result-card-query";
  query.hidden = true;
  shell.append(queryToggle(query, host), visual);
  return shell;
}

function queryToggle(query, host) {
  const button = document.createElement("button");
  button.type = "button";
  button.className = "result-query-toggle";
  button.dataset.testid = "result-query-toggle";
  setTip(button, "Show query");
  button.setAttribute("aria-label", "Show query");
  button.setAttribute("aria-expanded", "false");
  button.addEventListener("click", (event) => {
    event.stopPropagation();
    const open = query.hidden;
    if (open) host.prepend(query);
    else query.remove();
    query.hidden = !open;
    button.closest(".result-shell").classList.toggle("is-query-open", open);
    button.setAttribute("aria-expanded", open ? "true" : "false");
    const label = open ? "Hide query" : "Show query";
    setTip(button, label);
    button.setAttribute("aria-label", label);
  });
  return button;
}

function schemaIconButton(label) {
  const button = document.createElement("button");
  button.type = "button";
  button.className = "schema-btn";
  setTip(button, label);
  button.setAttribute("aria-label", label);
  button.setAttribute("aria-haspopup", "dialog");
  button.setAttribute("aria-controls", "schema-pop");
  button.setAttribute("aria-expanded", "false");
  button.append(materialIcon("table_chart"));
  return button;
}

function parseExplainPlan(message) {
  const lines = message.split("\n").map((line) => line.trim()).filter(Boolean);
  if (!lines.length) return null;
  const steps = [];
  for (const line of lines) {
    const match = line.match(/^([a-z][a-z0-9_]*)\s+(\S+)(?:\s+(\{.*\}))?$/);
    if (!match) return null;
    const fields = match[3] ? parseExplainFields(match[3]) : [];
    if (!fields) return null;
    steps.push({ operation: match[1], target: match[2], fields });
  }
  return steps;
}

function parseExplainFields(text) {
  if (!text.startsWith("{") || !text.endsWith("}")) return null;
  const fields = [];
  let index = 1;
  const end = text.length - 1;
  while (index < end) {
    while (index < end && (text[index] === " " || text[index] === ",")) index += 1;
    if (index >= end) break;
    if (text[index] !== "'") return null;
    index += 1;
    let key = "";
    while (index < end && text[index] !== "'") {
      key += text[index];
      index += 1;
    }
    if (text[index] !== "'") return null;
    index += 1;
    if (text.slice(index, index + 2) !== ": ") return null;
    index += 2;
    if (text[index] !== '"') return null;
    index += 1;
    let value = "";
    while (index < end) {
      if (text[index] === "\\") {
        const next = text[index + 1] || "";
        value += next === "n" ? "\n" : next === "r" ? "\r" : next === "t" ? "\t" : next;
        index += 2;
        continue;
      }
      if (text[index] === '"') {
        index += 1;
        break;
      }
      value += text[index];
      index += 1;
    }
    fields.push({ key, value });
  }
  return fields;
}

// Pretty labels and JSON keys share this order. Fields that are absent are
// skipped. Any other detail keeps its source order after these.
const EXPLAIN_FIELD_ORDER = [
  ["index", "index"],
  ["attributes", "projection expression"],
  ["key_condition", "key condition expression"],
  ["filter", "filter expression"],
  ["attribute_names", "attribute names"],
  ["expression_values", "attribute values"],
];

function explainRows(step) {
  const byKey = new Map(step.fields.map((field) => [field.key, field.value]));
  const used = new Set();
  const rows = [];
  if (step.target) rows.push({ label: "table name", value: step.target });
  for (const [key, label] of EXPLAIN_FIELD_ORDER) {
    if (!byKey.has(key)) continue;
    used.add(key);
    rows.push({ label, value: byKey.get(key) });
  }
  for (const field of step.fields) {
    if (used.has(field.key)) continue;
    rows.push({ label: field.key.replaceAll("_", " "), value: field.value });
  }
  if (step.operation) rows.push({ label: "operation", value: step.operation });
  return rows;
}

/** The plan card. `head: false` leaves out the "Explain" title and JSON box, for a host that has
 * its own (the table query pane puts the JSON box on its tab bar). */
function explainPlan(steps, { head: withHead = true } = {}) {
  const card = document.createElement("section");
  card.className = "explain";
  card.dataset.testid = "explain-plan";
  const showJson = localStorage.getItem(EXPLAIN_JSON_KEY) === "1";
  if (showJson) card.classList.add("raw");
  const head = document.createElement("div");
  head.className = "explain-head";
  const title = document.createElement("span");
  title.textContent = "Explain";
  const toggle = document.createElement("label");
  toggle.className = "explain-raw";
  const input = document.createElement("input");
  input.type = "checkbox";
  input.dataset.testid = "explain-raw";
  input.checked = showJson;
  input.setAttribute("aria-label", "Show raw JSON");
  const caption = document.createElement("span");
  caption.textContent = "JSON";
  toggle.append(input, caption);
  head.append(title, toggle);
  input.addEventListener("change", () => {
    card.classList.toggle("raw", input.checked);
    localStorage.setItem(EXPLAIN_JSON_KEY, input.checked ? "1" : "0");
  });
  const json = document.createElement("pre");
  json.className = "explain-json";
  json.dataset.testid = "explain-json";
  json.textContent = JSON.stringify(steps.map((step) => {
    const row = {};
    for (const field of explainRows(step)) row[field.label] = field.value;
    return row;
  }), null, 2);
  card.append(...(withHead ? [head] : []), json);
  for (const step of steps) {
    const row = document.createElement("div");
    row.className = "explain-step";
    row.dataset.testid = "explain-step";
    const op = document.createElement("div");
    op.className = "explain-op";
    const badge = document.createElement("span");
    badge.className = "explain-badge";
    badge.dataset.testid = "explain-op";
    badge.textContent = step.operation.replaceAll("_", " ");
    op.append(badge);
    const rows = explainRows(step);
    const tableName = rows.find((field) => field.label === "table name");
    const indexName = rows.find((field) => field.label === "index");
    if (tableName) {
      const name = document.createElement("span");
      name.className = "explain-target";
      name.dataset.testid = "explain-target";
      name.textContent = tableName.value;
      op.append(name);
    }
    if (indexName) {
      const index = document.createElement("span");
      index.className = "explain-index";
      index.dataset.testid = "explain-index";
      index.textContent = indexName.value;
      op.append(index);
    }
    row.append(op);
    const fields = rows.filter((field) => field.label !== "table name" && field.label !== "index");
    if (fields.length) {
      const list = document.createElement("dl");
      list.className = "explain-fields";
      for (const field of fields) {
        const term = document.createElement("dt");
        term.textContent = field.label;
        const detail = document.createElement("dd");
        detail.textContent = field.value;
        list.append(term, detail);
      }
      row.append(list);
    }
    card.append(row);
  }
  return card;
}

function describeCard(description, note, cache) {
  const card = document.createElement("section");
  card.className = "describe";
  card.dataset.testid = "result-note";
  if (note) card.append(matchNote(note));

  const head = document.createElement("header");
  head.className = "describe-head";
  const title = document.createElement("h2");
  title.className = "describe-name";
  title.textContent = description.name;
  head.append(title);
  if (description.type && description.type !== "DYNAMODB") {
    const kind = document.createElement("span");
    kind.className = "table-kind";
    kind.dataset.kind = description.type === "LOCALTABLE" ? "local" : "temp";
    kind.textContent = description.type === "LOCALTABLE" ? "local" : "temp";
    head.append(kind);
  }
  const aside = document.createElement("div");
  aside.className = "describe-head-aside";
  if (cache) aside.append(cacheHint(cache));
  if (description.status) {
    const status = document.createElement("span");
    status.className = "describe-status " + statusClass(description.status);
    status.textContent = description.status;
    aside.append(status);
  }
  if (aside.childNodes.length) head.append(aside);
  card.append(head);

  const stats = [
    ["Items", description.items],
    ["Size", description.size],
    ["Read", description.read],
    ["Write", description.write],
  ].filter(([, value]) => value);
  if (stats.length) {
    const list = document.createElement("dl");
    list.className = "describe-stats";
    for (const [label, value] of stats) {
      const item = document.createElement("div");
      const term = document.createElement("dt");
      term.textContent = label;
      const detail = document.createElement("dd");
      detail.textContent = value;
      item.append(term, detail);
      list.append(item);
    }
    card.append(list);
  }

  const keys = document.createElement("div");
  keys.className = "describe-keys";
  if (description.hashKey) keys.append(describeKey("hash", "Hash Key", description.hashKey));
  if (description.rangeKey) keys.append(describeKey("range", "Range Key", description.rangeKey));
  if (keys.childNodes.length) card.append(keys);

  if (description.localIndexes && description.localIndexes.length) {
    card.append(describeIndexes("Local indexes", "describe-local-indexes", [
      ["Name", "name", "name"],
      ["Hash", "hash"],
      ["Range", "range"],
      ["Projection", "projection"],
    ], description.localIndexes));
  }
  if (description.globalIndexes && description.globalIndexes.length) {
    card.append(describeIndexes("Global indexes", "describe-global-indexes", [
      ["Name", "name", "name"],
      ["Projection", "projection"],
      ["Read", "read", "num"],
      ["Write", "write", "num"],
      ["Hash key", "hashKey", "key"],
      ["Range key", "rangeKey", "key"],
      ["Status", "status", "status"],
    ], description.globalIndexes));
  }
  if (description.extra) {
    const extra = document.createElement("pre");
    extra.className = "describe-extra";
    extra.textContent = description.extra;
    card.append(extra);
  }
  if (description.schema) card.append(highlightedQuery(description.schema));
  return card;
}

function describeIndexes(title, testId, columns, rows) {
  const section = document.createElement("section");
  section.className = "describe-indexes";
  section.dataset.testid = testId;
  const heading = document.createElement("h3");
  heading.textContent = title;
  section.append(heading);
  const wrap = document.createElement("div");
  wrap.className = "describe-tables-wrap";
  const table = document.createElement("table");
  table.className = "describe-tables";
  const head = document.createElement("tr");
  for (const [label, , kind] of columns) {
    const cell = document.createElement("th");
    if (kind === "num") cell.className = "num";
    cell.textContent = label;
    head.append(cell);
  }
  const thead = document.createElement("thead");
  thead.append(head);
  const body = document.createElement("tbody");
  for (const row of rows) {
    const tr = document.createElement("tr");
    for (const [, key, kind] of columns) {
      tr.append(describeIndexCell(row[key], kind));
    }
    body.append(tr);
  }
  table.append(thead, body);
  wrap.append(table);
  section.append(wrap);
  return section;
}

function describeIndexCell(value, kind) {
  const cell = document.createElement("td");
  if (kind === "num") {
    cell.className = "num";
    cell.textContent = value || "—";
    return cell;
  }
  if (kind === "status") {
    const status = document.createElement("span");
    status.className = "describe-status " + statusClass(value);
    status.textContent = value || "";
    cell.append(status);
    return cell;
  }
  if (kind === "key") {
    cell.className = "describe-index-key";
    if (!value || !value.name) {
      cell.textContent = "—";
      return cell;
    }
    const name = document.createElement("span");
    name.className = "describe-index-key-name";
    name.textContent = value.name;
    cell.append(name);
    if (value.type) {
      const type = document.createElement("span");
      type.className = "describe-index-key-type";
      type.textContent = value.type;
      cell.append(type);
    }
    return cell;
  }
  if (kind === "name") cell.className = "describe-table-name";
  cell.textContent = value || "—";
  return cell;
}

function intelligentSummary(note, summary, tables, cache) {
  const card = document.createElement("section");
  card.className = "describe";
  card.dataset.testid = "result-note";
  if (note || cache) card.append(describeChrome(note, cache));
  if (tables && tables.length) card.append(summaryTable(tables));
  else {
    const body = document.createElement("pre");
    body.className = "describe-summary";
    body.textContent = summary;
    card.append(body);
  }
  return card;
}

function summaryTable(tables) {
  const wrap = document.createElement("div");
  wrap.className = "describe-tables-wrap";
  const table = document.createElement("table");
  table.className = "describe-tables";
  const columns = [
    ["Name", "name", false],
    ["Items", "items", true],
    ["Read", "read", true],
    ["Write", "write", true],
    ["Status", "status", false],
    ["Size", "size", true],
  ];
  const head = document.createElement("tr");
  for (const [label, , numeric] of columns) {
    const cell = document.createElement("th");
    if (numeric) cell.className = "num";
    cell.textContent = label;
    head.append(cell);
  }
  const thead = document.createElement("thead");
  thead.append(head);
  const body = document.createElement("tbody");
  for (const row of tables) {
    const tr = document.createElement("tr");
    for (const [, key, numeric] of columns) {
      const cell = document.createElement("td");
      if (key === "name") {
        cell.className = "describe-table-name";
        cell.textContent = row.name;
      } else if (key === "status") {
        const status = document.createElement("span");
        status.className = "describe-status " + statusClass(row.status);
        status.textContent = row.status;
        cell.append(status);
      } else {
        if (numeric) cell.className = "num";
        cell.textContent = row[key] === "-" ? "—" : row[key];
      }
      tr.append(cell);
    }
    body.append(tr);
  }
  table.append(thead, body);
  wrap.append(table);
  return wrap;
}

function describeChrome(note, cache) {
  const row = document.createElement("div");
  row.className = "describe-chrome";
  if (note) row.append(matchNote(note));
  if (cache) row.append(cacheHint(cache));
  return row;
}

function cacheHint(text) {
  const hint = document.createElement("span");
  hint.className = "describe-cache";
  hint.tabIndex = 0;
  hint.dataset.testid = "cache-hint";
  if (/^cache refresh failed\b/i.test(text)) hint.classList.add("is-warning");
  hint.setAttribute("aria-label", text);
  hint.append(cacheIcon(), cacheTip(text));
  return hint;
}

function cacheIcon() {
  const icon = document.createElement("span");
  icon.className = "describe-cache-icon";
  icon.setAttribute("aria-hidden", "true");
  icon.append(materialIcon("schedule"));
  return icon;
}

function cacheTip(text) {
  const tip = document.createElement("span");
  tip.className = "describe-cache-tip";
  tip.setAttribute("role", "tooltip");
  tip.textContent = text;
  return tip;
}

function sidebarMatchNote(text) {
  const note = document.createElement("p");
  note.className = "table-match-note";
  note.dataset.testid = "intelligent-match";
  setTip(note, text);
  const kind = String(text).match(/so showing (similar names and related keys|similar names|related keys)\.$/);
  note.textContent = kind ? kind[1][0].toUpperCase() + kind[1].slice(1) : text;
  return note;
}

function matchNote(text) {
  const note = document.createElement("p");
  note.className = "describe-match-note";
  note.dataset.testid = "intelligent-match";
  note.append(matchMark());
  const quoted = String(text).match(/^(No exact match for )("[^"]*")(, so showing (?:similar names and related keys|similar names|related keys)\.)$/);
  if (!quoted) {
    note.append(document.createTextNode(text));
    return note;
  }
  const pattern = document.createElement("span");
  pattern.className = "describe-match-pattern";
  pattern.textContent = quoted[2];
  note.append(document.createTextNode(quoted[1]), pattern, document.createTextNode(quoted[3]));
  return note;
}

function matchMark() {
  const icon = document.createElement("span");
  icon.className = "describe-match-mark";
  icon.setAttribute("aria-hidden", "true");
  icon.append(materialIcon("search"));
  return icon;
}

function describeKey(role, label, key) {
  const row = document.createElement("div");
  row.className = "describe-key";
  row.dataset.key = role;
  row.append(keyIcon(role, label));
  const nameLabel = document.createElement("span");
  nameLabel.className = "describe-key-label";
  nameLabel.textContent = label;
  const name = document.createElement("span");
  name.className = "describe-key-name";
  name.textContent = key.name;
  row.append(nameLabel, name);
  if (key.type) {
    const type = document.createElement("span");
    type.className = "describe-key-type";
    type.textContent = key.type;
    row.append(type);
  }
  return row;
}

function statusClass(status) {
  const key = String(status).toLowerCase();
  if (key === "active") return "is-active";
  if (key === "deleting") return "is-deleting";
  if (key === "creating" || key === "updating") return "is-updating";
  return "";
}

function helpCard(page, fallback) {
  const card = document.createElement("article");
  card.className = "help-card";
  card.dataset.testid = "help-card";
  const blocks = page && Array.isArray(page.blocks) ? page.blocks : null;
  if (!blocks) {
    card.append(note(fallback || "help", false));
    return card;
  }
  const title = document.createElement("h2");
  title.className = "help-title";
  title.textContent = page.title || "HELP";
  card.append(title);
  for (const block of blocks) {
    if (block.kind === "heading") {
      const heading = document.createElement("h3");
      heading.className = "help-heading";
      heading.textContent = block.text || "";
      card.append(heading);
    } else if (block.kind === "code") {
      const code = highlightedQuery(block.text || "", "help-code");
      code.dataset.testid = "help-code";
      card.append(code);
    } else if (block.kind === "entry") {
      const row = document.createElement("div");
      row.className = "help-entry";
      const name = document.createElement("span");
      name.className = "tok-keyword";
      name.textContent = block.name || "";
      const summary = document.createElement("span");
      summary.textContent = block.summary || "";
      row.append(name, summary);
      card.append(row);
    } else {
      const prose = document.createElement("p");
      prose.className = "help-prose";
      prose.textContent = block.text || "";
      card.append(prose);
    }
  }
  return card;
}

function highlightedQuery(text, className) {
  const pre = document.createElement("pre");
  pre.className = (className || "describe-query") + " dql-code";
  pre.dataset.testid = className ? "schema-query" : "describe-query";
  for (const part of highlightParts(text)) {
    if (!part.style) {
      pre.append(part.text);
      continue;
    }
    const span = document.createElement("span");
    span.className = "tok-" + part.style.replaceAll(".", "-");
    span.textContent = part.text;
    pre.append(span);
  }
  return pre;
}

function note(text, isError) {
  const div = document.createElement("div");
  div.className = "note" + (isError ? " error" : "");
  div.dataset.testid = "result-note";
  div.textContent = text;
  return div;
}

function dataTable(rows, tableId, columns) {
  if (!rows.length) return note("No rows", false);
  const keys = tableColumns(rows, columns);
  const table = document.createElement("table");
  if (tableId) table.id = tableId;
  const head = document.createElement("tr");
  head.append(rowPeekCell("th"));
  for (const column of keys) {
    const cell = document.createElement("th");
    paintKeyColumn(cell, column);
    const label = document.createElement("span");
    label.className = "col-label";
    const name = document.createElement("span");
    name.textContent = column.name;
    label.append(name);
    for (const icon of keyIcons(column)) label.append(icon);
    cell.append(label);
    head.append(cell);
  }
  const thead = document.createElement("thead");
  thead.append(head);
  const body = document.createElement("tbody");
  for (const row of rows) {
    const tr = document.createElement("tr");
    tr.append(rowPeekCell("td", row, keys));
    for (const column of keys) {
      const cell = document.createElement("td");
      paintKeyColumn(cell, column);
      const value = row[column.name];
      cell.append(document.createTextNode(value === null || value === undefined ? "" : typeof value === "object" ? JSON.stringify(value) : String(value)));
      tr.append(cell);
    }
    body.append(tr);
  }
  table.append(thead, body);
  return table;
}

function paintKeyColumn(cell, column) {
  const tableKey = column.table || "";
  const indexKey = column.index || "";
  if (tableKey && indexKey) cell.classList.add("col-both");
  else if (tableKey) cell.classList.add("col-table");
  else if (indexKey) cell.classList.add("col-index");
}

function keyIcons(column) {
  const icons = [];
  const hash = column.table === "hash" || column.index === "hash";
  const range = column.table === "range" || column.index === "range";
  if (hash) icons.push(keyIcon("hash", keyTitle(column, "hash")));
  if (range) icons.push(keyIcon("range", keyTitle(column, "range")));
  return icons;
}

function keyTitle(column, role) {
  const parts = [];
  if (column.table === role) parts.push(role === "hash" ? "Table hash key" : "Table range key");
  if (column.index === role) parts.push(role === "hash" ? "Index hash key" : "Index range key");
  return parts.join(", ");
}

function tableKeyLine(keys) {
  const line = document.createElement("span");
  line.className = "keys";
  const listed = Array.isArray(keys) ? keys : [];
  for (const key of listed) {
    if (!key || !key.name) continue;
    if (line.childNodes.length) {
      const sep = document.createElement("span");
      sep.className = "key-sep";
      sep.textContent = "·";
      line.append(sep);
    }
    const pair = document.createElement("span");
    pair.className = "key-pair";
    if (key.role === "hash" || key.role === "range") {
      pair.append(keyIcon(key.role, key.role === "hash" ? "Hash key" : "Range key"));
    }
    const name = document.createElement("span");
    name.textContent = key.name;
    pair.append(name);
    line.append(pair);
  }
  return line;
}

function keyIcon(role, title) {
  const icon = document.createElement("span");
  icon.className = "key-icon";
  icon.dataset.key = role;
  setTip(icon, title);
  icon.setAttribute("role", "img");
  icon.setAttribute("aria-label", title);
  icon.append(materialIcon(role === "hash" ? "tag" : "swap_vert"));
  return icon;
}

function tableColumns(rows, columns) {
  const present = [];
  for (const row of rows) {
    for (const key of Object.keys(row)) {
      if (!present.includes(key)) present.push(key);
    }
  }
  const described = new Map();
  if (Array.isArray(columns)) {
    for (const column of columns) {
      const name = typeof column === "string" ? column : column && column.name;
      if (name) described.set(name, typeof column === "string" ? { name } : column);
    }
  }
  const ordered = [];
  for (const name of described.keys()) {
    if (present.includes(name) && !ordered.includes(name)) ordered.push(name);
  }
  if (!ordered.length) {
    return present.map((name) => ({ name }));
  }
  const extra = present.filter((key) => !ordered.includes(key));
  extra.sort((left, right) => left.localeCompare(right));
  return ordered.concat(extra).map((name) => described.get(name) || { name });
}

function closeSchemaIfResult() {
  if (schemaPop.open && state.schemaKind === "result") schemaPop.close();
}

function setBrowserSchema(snapshot) {
  state.browserSchema = snapshot;
  syncSchemaButton(rowsSchemaBtn, snapshot);
  if (!snapshot && rowsSchemaBtn.getAttribute("aria-expanded") === "true") schemaPop.close();
}

function setFileSchema(snapshot) {
  state.fileSchema = snapshot;
  syncSchemaButton(fileSchemaBtn, snapshot);
  if (!snapshot && fileSchemaBtn.getAttribute("aria-expanded") === "true") schemaPop.close();
}

function syncSchemaButton(button, snapshot) {
  button.classList.toggle("hidden", !snapshot);
  if (!snapshot) button.setAttribute("aria-expanded", "false");
}

function schemaColumns(rows, columns, keys) {
  const described = [];
  const seen = new Set();
  function add(column) {
    const name = typeof column === "string" ? column : column && column.name;
    if (!name || seen.has(name)) return;
    seen.add(name);
    described.push(typeof column === "string" ? { name } : column);
  }
  if (Array.isArray(columns)) {
    for (const column of columns) add(column);
  }
  if (Array.isArray(keys)) {
    for (const key of keys) {
      if (!key || !key.name) continue;
      add({
        name: key.name,
        table: key.role === "hash" || key.role === "range" ? key.role : undefined,
      });
    }
  }
  const present = [];
  for (const row of rows || []) {
    for (const name of Object.keys(row)) {
      if (!present.includes(name)) present.push(name);
    }
  }
  const extra = present.filter((name) => !seen.has(name));
  extra.sort((left, right) => left.localeCompare(right));
  return described.concat(extra.map((name) => ({ name })));
}

function roleLabels(column) {
  const labels = [];
  if (column.table === "hash") labels.push("Hash key");
  if (column.table === "range") labels.push("Range key");
  if (column.index === "hash") labels.push("Index hash");
  if (column.index === "range") labels.push("Index range");
  return labels;
}

function formatSample(value) {
  if (value === null || value === undefined) return "";
  return typeof value === "object" ? JSON.stringify(value) : String(value);
}

async function openSchema(request, button) {
  if (!request) return;
  const params = new URLSearchParams();
  if (request.resultId) params.set("result", request.resultId);
  else if (request.table) params.set("table", request.table);
  else if (request.path) params.set("path", request.path);
  else return;
  let payload;
  try {
    payload = await api("/api/structure?" + params.toString());
  } catch (error) {
    reportError(error);
    return;
  }
  const columns = Array.isArray(payload.columns) ? payload.columns : [];
  const inspected = columns.map((column) => ({
    column: {
      name: column.name,
      table: column.table || "",
      index: column.index || "",
    },
    name: column.name,
    kinds: column.kinds || [],
    present: column.present,
    total: column.total,
    sample: column.sample,
  }));
  const rowCount = Number(payload.rows) || 0;
  const browser = payload.kind === "table";
  const file = payload.kind === "file";
  state.schemaKind = browser ? "browser" : (payload.kind || "result");
  for (const other of document.querySelectorAll(".schema-btn")) {
    other.setAttribute("aria-expanded", other === button ? "true" : "false");
  }
  schemaPopKicker.textContent = browser ? "Table structure" : "Result structure";
  schemaPopInfo.classList.toggle("hidden", browser);
  const info = file
    ? "Based on every row in the file."
    : "Based on this query result, not the entire table.";
  setTip(schemaPopInfo, info);
  schemaPopInfo.setAttribute("aria-label", info);
  schemaPopTitle.textContent = payload.title || (browser ? "Table" : "Result");
  schemaPopSummary.textContent = inspected.length
    + (inspected.length === 1 ? " column" : " columns")
    + " · "
    + rowCount
    + (rowCount === 1 ? " row" : " rows")
    + (browser ? " on this page" : "");
  schemaPopKeys.replaceChildren();
  const keyChips = [];
  for (const item of inspected) {
    const role = item.column.table;
    if (role === "hash" || role === "range") {
      keyChips.push({ name: item.name, role });
    }
  }
  for (const key of keyChips) {
    const chip = document.createElement("span");
    chip.className = "schema-key-chip";
    chip.dataset.role = key.role;
    chip.append(keyIcon(key.role, key.role === "hash" ? "Hash key" : "Range key"));
    const label = document.createElement("span");
    label.textContent = key.name;
    chip.append(label);
    schemaPopKeys.append(chip);
  }
  fillSchemaQuery(browser || file ? "" : payload.statement);
  // Definition and Result structure share one scrolling body, so they move as one surface.
  if (browser) {
    schemaPopBody.replaceChildren(
      schemaDefinitionSection(payload.createQuery, payload.definition, payload.definitionSource),
      schemaResultSection(inspected),
    );
  } else {
    schemaPopBody.replaceChildren(schemaTable(inspected));
  }
  schemaPopFoot.hidden = browser;
  schemaPopFoot.textContent = browser
    ? ""
    : file
      ? "Types come from the whole file. No extra query was run."
      : "Types come from this result. No extra query was run.";
  schemaPop.showModal();
  schemaPopBody.scrollTop = 0;
  schemaPopBody.scrollLeft = 0;
}

function fillSchemaQuery(statement) {
  const text = String(statement || "").trim();
  schemaPopQuery.replaceChildren();
  if (!text) {
    schemaPopQuery.hidden = true;
    return;
  }
  schemaPopQuery.append(highlightedQuery(text, "schema-pop-query-text"));
  schemaPopQuery.hidden = false;
}

const DEFINITION_SOURCES = {
  cache: "From the schema cache, saved when this table was created or last described in dqlrs.",
  local: "From this local table's file, read when the table was created or last loaded.",
  temp: "From this temp table's query. It stays in memory until dqlrs exits.",
};

function schemaDefinitionSection(createQuery, rows, definitionSource) {
  const section = document.createElement("section");
  section.className = "schema-section";
  section.dataset.testid = "schema-definition";
  const heading = document.createElement("h3");
  heading.textContent = "Definition";
  const source = document.createElement("p");
  source.className = "schema-section-note";
  source.textContent = DEFINITION_SOURCES[definitionSource] || DEFINITION_SOURCES.cache;
  const query = document.createElement("div");
  query.className = "schema-definition-query";
  query.dataset.testid = "schema-create-query";
  const text = String(createQuery || "").trim();
  if (!text) {
    const missing = document.createElement("p");
    missing.className = "schema-section-empty";
    missing.textContent = "The schema cache does not have a create query for this table yet.";
    query.append(missing);
  } else {
    query.append(highlightedQuery(text, "schema-pop-query-text"));
  }
  const columns = document.createElement("div");
  columns.className = "schema-definition-columns";
  columns.dataset.testid = "schema-definition-columns";
  const listed = Array.isArray(rows) ? rows : [];
  if (!listed.length) {
    const missing = document.createElement("p");
    missing.className = "schema-section-empty";
    missing.textContent = "The schema cache does not have a definition for this table yet.";
    columns.append(missing);
  } else {
    columns.append(definitionTable(listed));
  }
  section.append(heading, source, query, columns);
  return section;
}

function definitionTable(rows) {
  const table = document.createElement("table");
  table.className = "schema-grid";
  const head = document.createElement("tr");
  for (const label of ["Column", "Type", "Role", "Index"]) {
    const cell = document.createElement("th");
    cell.scope = "col";
    cell.textContent = label;
    head.append(cell);
  }
  const thead = document.createElement("thead");
  thead.append(head);
  const body = document.createElement("tbody");
  for (const row of rows) {
    const tr = document.createElement("tr");
    tr.dataset.column = row.name;
    const name = document.createElement("td");
    name.className = "schema-name";
    name.textContent = row.name || "";
    const type = document.createElement("td");
    const types = document.createElement("span");
    types.className = "schema-types";
    types.append(schemaTypeChip(row.type || "empty", row.type || "—"));
    type.append(types);
    const role = schemaRoleCell(definitionColumn(row));
    const index = document.createElement("td");
    if (row.index) {
      index.textContent = row.index;
    } else {
      const empty = document.createElement("span");
      empty.className = "schema-role-muted";
      empty.textContent = "—";
      index.append(empty);
    }
    tr.append(name, type, role, index);
    body.append(tr);
  }
  table.append(thead, body);
  return table;
}

function definitionColumn(row) {
  if (row.role === "hash" || row.role === "range") return { table: row.role, index: "" };
  if (row.role === "index-hash") return { table: "", index: "hash" };
  if (row.role === "index-range") return { table: "", index: "range" };
  return { table: "", index: "" };
}

function schemaRoleCell(column) {
  const role = document.createElement("td");
  const labels = roleLabels(column);
  if (labels.length) {
    const line = document.createElement("span");
    line.className = "schema-role";
    for (const icon of keyIcons(column)) line.append(icon);
    const text = document.createElement("span");
    text.textContent = labels.join(", ");
    line.append(text);
    role.append(line);
  } else {
    const empty = document.createElement("span");
    empty.className = "schema-role-muted";
    empty.textContent = "—";
    role.append(empty);
  }
  return role;
}

function schemaResultSection(inspected) {
  const section = document.createElement("section");
  section.className = "schema-section";
  section.dataset.testid = "schema-result";
  const heading = document.createElement("h3");
  heading.textContent = "Result structure";
  section.append(
    heading,
    noteCard(
      "Types and metrics come from the data fetched so far. No extra queries were run, so this is a partial structure.",
      "info",
    ),
    schemaTable(inspected),
  );
  return section;
}

function schemaTable(inspected) {
  if (!inspected.length) return note("No columns", false);
  const table = document.createElement("table");
  table.id = "schema-table";
  const head = document.createElement("tr");
  for (const label of ["Column", "Type", "Role", "Present", "Sample"]) {
    const cell = document.createElement("th");
    cell.scope = "col";
    cell.textContent = label;
    head.append(cell);
  }
  const thead = document.createElement("thead");
  thead.append(head);
  const body = document.createElement("tbody");
  for (const item of inspected) {
    const tr = document.createElement("tr");
    tr.dataset.column = item.name;
    const name = document.createElement("td");
    name.className = "schema-name";
    name.textContent = item.name;
    const type = document.createElement("td");
    const types = document.createElement("span");
    types.className = "schema-types";
    if (item.kinds.length) {
      for (const kind of item.kinds) types.append(schemaTypeChip(kind));
    } else {
      types.append(schemaTypeChip("empty", "—"));
    }
    type.append(types);
    const role = schemaRoleCell(item.column);
    const present = document.createElement("td");
    present.append(schemaPresent(item.present, item.total));
    const sample = document.createElement("td");
    sample.className = "schema-sample";
    const sampleText = formatSample(item.sample);
    sample.textContent = sampleText;
    setTip(sample, sampleText);
    tr.append(name, type, role, present, sample);
    body.append(tr);
  }
  table.append(thead, body);
  return table;
}

function schemaTypeChip(kind, label) {
  const chip = document.createElement("span");
  chip.className = "schema-type";
  chip.dataset.kind = kind;
  chip.textContent = label || kind;
  return chip;
}

function schemaPresent(present, total) {
  const wrap = document.createElement("span");
  wrap.className = "schema-present";
  if (!total) {
    const empty = document.createElement("span");
    empty.className = "schema-role-muted";
    empty.textContent = "—";
    wrap.append(empty);
    return wrap;
  }
  const bar = document.createElement("span");
  bar.className = "schema-present-bar" + (present < total ? " is-sparse" : "");
  const fill = document.createElement("span");
  fill.style.width = Math.round((present / total) * 100) + "%";
  bar.append(fill);
  const label = document.createElement("span");
  label.textContent = present + "/" + total;
  wrap.append(bar, label);
  return wrap;
}

const tableFetchTokens = new Map();

function byTableName(left, right) {
  if (left.name < right.name) return -1;
  if (left.name > right.name) return 1;
  return 0;
}

function nameMatchesPattern(pattern, name) {
  if (!pattern) return true;
  const source = "^" + pattern.replace(/[.+^${}()|[\]\\]/g, "\\$&").replaceAll("*", ".*").replaceAll("?", ".") + "$";
  return new RegExp(source).test(name);
}

async function refreshOneTable(name) {
  if (state.mode !== "tables") return;
  state.listGeneration += 1;
  const token = (tableFetchTokens.get(name) || 0) + 1;
  tableFetchTokens.set(name, token);
  let payload;
  try {
    payload = await api("/api/tables?name=" + encodeURIComponent(name));
  } catch (error) {
    if (tableFetchTokens.get(name) !== token) return;
    reportError(error);
    return;
  }
  if (tableFetchTokens.get(name) !== token || state.mode !== "tables") return;
  const found = (payload.tables || []).find((table) => table.name === name) || null;
  mergeListedTable(name, found);
}

function mergeListedTable(name, table) {
  const pattern = document.querySelector("#table-search").value.trim();
  const had = state.listedTables.some((row) => row.name === name);
  const listed = state.listedTables.filter((row) => row.name !== name);
  if (table && (had || nameMatchesPattern(pattern, name))) {
    listed.push(table);
    listed.sort(byTableName);
  }
  state.listedTables = listed;
  if (!pattern) state.catalog = listed.slice();
  else if (table) rememberCatalog(table);
  else forgetCatalog(name);
  const selectedGone = state.table === name && !listed.some((row) => row.name === name);
  if (selectedGone) {
    state.table = listed[0] ? listed[0].name : "";
    state.page = 0;
    state.tableDql = "";
    state.tableRead = null;
    if (state.table) tableQuery.reset(listedTable(state.table));
    else tableQuery.reset(null);
  } else if (state.table === name) {
    tableQuery.updateTable(listedTable(name));
  }
  paintTableList();
  if (selectedGone) {
    if (state.table) {
      rowsCache.beginRun(state.table, state.tableDql);
      loadRows();
    } else clearRows();
  }
}

function rememberCatalog(table) {
  if (!Array.isArray(state.catalog)) return;
  const next = state.catalog.filter((row) => row.name !== table.name);
  next.push(table);
  next.sort(byTableName);
  state.catalog = next;
}

function forgetCatalog(name) {
  if (!Array.isArray(state.catalog)) return;
  state.catalog = state.catalog.filter((row) => row.name !== name);
}

function paintTableList() {
  const list = document.querySelector("#table-list");
  const pattern = document.querySelector("#table-search").value.trim();
  list.replaceChildren();
  if (state.tableListNote) list.append(sidebarMatchNote(state.tableListNote));
  if (!state.listedTables.length) {
    list.append(note(pattern ? "No tables match " + pattern : "No tables", false));
    return;
  }
  paintTables(list, state.listedTables);
}

async function loadTables(options = {}) {
  const refresh = Boolean(options.refresh);
  const background = Boolean(options.background);
  const poll = Boolean(options.poll);
  const request = ++state.tablesRequest;
  const generation = state.listGeneration;
  const pattern = document.querySelector("#table-search").value.trim();
  const list = document.querySelector("#table-list");
  const refreshButton = document.querySelector("#refresh-tables");
  const showBusy = !poll && !background && (refresh || !list.hasChildNodes());
  if (showBusy) {
    refreshButton.disabled = true;
    refreshButton.classList.toggle("is-busy", refresh);
    refreshButton.setAttribute("aria-busy", refresh ? "true" : "false");
    list.replaceChildren(note("Loading…", false));
  }
  try {
    const query = new URLSearchParams({ pattern });
    if (refresh) query.set("refresh", "1");
    if (background) query.set("async", "1");
    const payload = await api("/api/tables?" + query.toString());
    if (request !== state.tablesRequest || generation !== state.listGeneration) return;
    renderCacheHint(payload.cache);
    watchCacheRefresh(payload.cache);
    state.tableListNote = payload.note || "";
    state.listedTables = payload.tables || [];
    if (!pattern) state.catalog = state.listedTables;
    else if (refresh) state.catalog = null;
    const previous = state.table;
    const previousDql = state.tableDql;
    if (!state.listedTables.some((table) => table.name === state.table)) {
      state.table = state.listedTables[0] ? state.listedTables[0].name : "";
      state.page = 0;
      state.tableDql = "";
      state.tableRead = null;
    }
    paintTableList();
    if (!state.table) {
      tableQuery.reset(null);
      clearRows();
      return;
    }
    if (state.table !== previous) tableQuery.reset(listedTable(state.table));
    else tableQuery.updateTable(listedTable(state.table));
    if (state.table !== previous || state.tableDql !== previousDql) {
      rowsCache.beginRun(state.table, state.tableDql);
    }
    await loadRows();
  } catch (error) {
    if (request !== state.tablesRequest || generation !== state.listGeneration) return;
    list.replaceChildren(note(error.message, true));
  } finally {
    if (request === state.tablesRequest) {
      refreshButton.disabled = false;
      refreshButton.classList.remove("is-busy");
      refreshButton.setAttribute("aria-busy", "false");
    }
  }
}

function cacheAgeLabel(savedAtMs) {
  if (!savedAtMs) return "";
  const elapsed = Math.max(0, Math.floor((Date.now() - savedAtMs) / 1000));
  if (elapsed < 5) return "just now";
  if (elapsed < 60) return elapsed + "s ago";
  const minutes = Math.floor(elapsed / 60);
  if (elapsed < 3600) return minutes + " min ago";
  const hours = Math.floor(elapsed / 3600);
  if (elapsed < 86400) return hours + " hr ago";
  const days = Math.floor(elapsed / 86400);
  return days + (days === 1 ? " day ago" : " days ago");
}

function renderCacheHint(cache) {
  state.cacheStatusRequest += 1;
  const node = document.querySelector("#table-cache");
  if (!node) return;
  const detail = cache && cache.text ? cache.text : "";
  const age = cacheAgeLabel(cache && cache.savedAtMs) || (detail ? "just now" : "");
  const label = age ? "(" + age + ")" : "";
  node.querySelector(".table-cache-age").textContent = label;
  node.querySelector(".table-cache-tip").textContent = detail;
  node.classList.toggle("hidden", !label || state.mode !== "tables");
  node.classList.toggle("is-refreshing", Boolean(cache && cache.refreshing));
  renderSettingsCacheAge(cache);
}

function renderSettingsCacheAge(cache) {
  const node = document.querySelector("#settings-cache-age");
  if (!node) return;
  const age = cacheAgeLabel(cache && cache.savedAtMs);
  const detail = cache && cache.text ? cache.text : "";
  node.textContent = age ? "(" + age + ")" : "not cached";
  setTip(node, detail || "No table list cached.");
  node.classList.toggle("is-refreshing", Boolean(cache && cache.refreshing));
}

async function refreshSettingsCacheAge() {
  const request = ++state.cacheStatusRequest;
  try {
    const cache = await api("/api/table-cache");
    if (request !== state.cacheStatusRequest) return;
    renderSettingsCacheAge(cache);
  } catch (error) {
    if (request !== state.cacheStatusRequest) return;
    const node = document.querySelector("#settings-cache-age");
    node.textContent = "unavailable";
    setTip(node, error.message);
    node.classList.remove("is-refreshing");
  }
}

function watchCacheRefresh(cache) {
  clearTimeout(state.cachePoll);
  if (!cache || !cache.refreshing) return;
  state.cachePoll = setTimeout(() => loadTables({ poll: true }), 700);
}

function tableKind(table) {
  return table.kind || "dynamodb";
}

function tableMarker(kind) {
  if (kind !== "local" && kind !== "temp") return null;
  const mark = document.createElement("span");
  mark.className = "table-kind";
  mark.dataset.kind = kind;
  mark.textContent = kind;
  return mark;
}

function mcpMarker() {
  const mark = document.createElement("span");
  mark.className = "table-kind";
  mark.dataset.kind = "mcp";
  mark.textContent = "mcp";
  setTip(mark, "An agent can read these rows until the server stops.");
  return mark;
}

function tableButton(table) {
  const button = document.createElement("button");
  button.type = "button";
  button.id = "table-" + table.name.replaceAll(/[^A-Za-z0-9_-]/g, "_");
  button.className = "table-row" + (table.name === state.table ? " selected" : "");
  const title = document.createElement("span");
  title.className = "table-name";
  const name = document.createElement("strong");
  name.textContent = table.name;
  title.append(name);
  const marker = tableMarker(tableKind(table));
  if (marker) title.append(marker);
  if (table.granted) title.append(mcpMarker());
  button.append(title, tableKeyLine(table.keys));
  button.addEventListener("click", () => selectTable(table.name));
  return button;
}

function paintTables(list, tables) {
  if (!state.groupTables) {
    for (const table of tables) list.append(tableButton(table));
    return;
  }
  const groups = [
    ["local", "Local"],
    ["temp", "Temp"],
    ["dynamodb", "DynamoDB"],
  ];
  for (const [kind, label] of groups) {
    const rows = tables.filter((table) => tableKind(table) === kind);
    if (!rows.length) continue;
    const head = document.createElement("div");
    head.className = "table-group";
    head.textContent = label;
    list.append(head);
    for (const table of rows) list.append(tableButton(table));
  }
}

function listedTable(name) {
  return state.listedTables.find((table) => table.name === name) || { name, keys: [], indexes: [], attributes: [] };
}

function selectTable(name) {
  if (state.table === name && state.page === 0) return;
  const switched = state.table !== name;
  state.table = name;
  state.page = 0;
  if (switched) {
    state.tableDql = "";
    state.tableRead = null;
    tableQuery.reset(listedTable(name));
    rowsCache.beginRun(state.table, state.tableDql);
  }
  for (const button of document.querySelectorAll("#table-list .table-row")) {
    button.classList.toggle("selected", button.id === "table-" + name.replaceAll(/[^A-Za-z0-9_-]/g, "_"));
  }
  loadRows();
}

function rowPeekCell(tag, row, columns) {
  const cell = document.createElement(tag);
  cell.className = "row-peek";
  if (tag === "th") cell.setAttribute("aria-hidden", "true");
  else cell.append(rowPeekButton(row, columns));
  return cell;
}

function rowPeekButton(row, columns) {
  const button = document.createElement("button");
  button.type = "button";
  button.className = "row-peek-btn";
  button.dataset.testid = "row-peek";
  setTip(button, "Show row JSON");
  button.setAttribute("aria-label", "Show row JSON");
  button.setAttribute("aria-haspopup", "dialog");
  button.setAttribute("aria-controls", "row-pop");
  button.append(materialIcon("visibility"));
  button.addEventListener("click", (event) => {
    event.stopPropagation();
    openRowJson(row, columns);
  });
  return button;
}

function openRowJson(row, columns) {
  const ordered = orderedRow(row, columns);
  const titleColumn = rowPopupTitleColumn(ordered, columns);
  rowPopTitle.textContent = titleColumn
    ? titleColumn.name + " = " + ordered[titleColumn.name]
    : "Row";
  fillRowKeyChips(ordered, columns, titleColumn);
  rowPopBody.replaceChildren(highlightedJson(JSON.stringify(ordered, null, 2)));
  rowPop.showModal();
}

function closeRowPop() {
  if (rowPop.open) rowPop.close();
}

function orderedRow(row, columns) {
  const out = {};
  const seen = new Set();
  for (const column of columns) {
    if (Object.hasOwn(row, column.name)) {
      out[column.name] = row[column.name];
      seen.add(column.name);
    }
  }
  for (const key of Object.keys(row)) {
    if (!seen.has(key)) out[key] = row[key];
  }
  return out;
}

function rowPopupTitleColumn(row, columns) {
  const hash = columns.find((column) => column.table === "hash");
  const preferred = hash ? [hash, ...columns] : columns;
  for (const column of preferred) {
    const value = row[column.name];
    if (typeof value === "string" && value && value.length <= 48) return column;
  }
  return null;
}

function fillRowKeyChips(row, columns, titleColumn) {
  rowPopKeys.replaceChildren();
  for (const column of columns) {
    if (titleColumn && column.name === titleColumn.name) continue;
    if (!isKeyColumn(column)) continue;
    if (!Object.hasOwn(row, column.name)) continue;
    rowPopKeys.append(rowKeyChip(column, row[column.name]));
  }
}

function isKeyColumn(column) {
  return column.table === "hash" || column.table === "range"
    || column.index === "hash" || column.index === "range";
}

function rowKeyChip(column, value) {
  const chip = document.createElement("span");
  chip.className = "schema-key-chip";
  chip.dataset.testid = "row-key-chip";
  const role = rowChipRole(column);
  if (role) chip.dataset.role = role;
  for (const icon of keyIcons(column)) chip.append(icon);
  const label = document.createElement("span");
  label.textContent = column.name + " = " + chipValue(value);
  chip.append(label);
  return chip;
}

function rowChipRole(column) {
  if (column.table && column.index) return "both";
  if (column.table === "hash" || column.table === "range") return column.table;
  if (column.index === "hash" || column.index === "range") return "index";
  return "";
}

function chipValue(value) {
  if (value === null) return "null";
  const text = typeof value === "object" ? JSON.stringify(value) : String(value);
  return text.length > 48 ? text.slice(0, 47) + "…" : text;
}

function highlightedJson(text) {
  const pre = document.createElement("pre");
  pre.className = "row-json";
  pre.dataset.testid = "row-json";
  for (const part of jsonParts(text)) {
    if (!part.style) {
      pre.append(part.text);
      continue;
    }
    const span = document.createElement("span");
    span.className = "tok-" + part.style;
    span.textContent = part.text;
    pre.append(span);
  }
  return pre;
}

function jsonParts(text) {
  const parts = [];
  const pattern = /"(?:\\.|[^"\\])*"|-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?|true|false|null|[{}[\],:]|\s+/g;
  let last = 0;
  for (const match of text.matchAll(pattern)) {
    if (match.index > last) parts.push({ text: text.slice(last, match.index) });
    const token = match[0];
    let style = "";
    if (token.startsWith('"')) {
      style = /^\s*:/.test(text.slice(match.index + token.length)) ? "key" : "string";
    } else if (token === "true" || token === "false") style = "bool";
    else if (token === "null") style = "null";
    else if (/^-?\d/.test(token)) style = "number";
    else if (!/^\s+$/.test(token)) style = "operator";
    parts.push(style ? { text: token, style } : { text: token });
    last = match.index + token.length;
  }
  if (last < text.length) parts.push({ text: text.slice(last) });
  return parts;
}

function clearRows() {
  rowsCache.clear();
  document.querySelector("#rows-title").textContent = "";
  document.querySelector("#rows-meta").textContent = "";
  document.querySelector("#page-label").textContent = "";
  document.querySelector("#page-prev").disabled = true;
  document.querySelector("#page-next").disabled = true;
  document.querySelector("#rows-body").replaceChildren();
  setBrowserSchema(null);
  document.querySelector("#table-query-stats").replaceChildren();
}

function rowAttributeNames(payload) {
  const names = [];
  for (const column of payload.columns || []) {
    const name = typeof column === "string" ? column : column && column.name;
    if (name) names.push(name);
  }
  for (const row of payload.items || []) {
    if (row && typeof row === "object") names.push(...Object.keys(row));
  }
  return names;
}

function paintRowPage(payload) {
  const body = document.querySelector("#rows-body");
  state.hasMore = Boolean(payload.has_more);
  const start = payload.page * payload.page_size + (payload.items.length ? 1 : 0);
  const end = payload.page * payload.page_size + payload.items.length;
  document.querySelector("#page-label").textContent = payload.items.length
    ? "Showing " + start + "–" + end
    : "No rows";
  document.querySelector("#page-prev").disabled = payload.page <= 0;
  document.querySelector("#page-next").disabled = !state.hasMore;
  const rows = payload.items || [];
  tableQuery.addAttributes(rowAttributeNames(payload));
  body.replaceChildren(dataTable(rows, "rows-table", payload.columns));
  body.scrollTop = 0;
  paintRowStats(payload);
  setBrowserSchema(rows.length || (payload.columns || []).length ? {
    table: payload.name || state.table,
    title: payload.name || state.table,
  } : null);
}

// Next to Run: Cancel while a page loads, then the page's rows, capacity, and time as pills.
const tableQueryCancel = document.querySelector("#table-query-cancel");
const tableQueryStats = document.querySelector("#table-query-stats");
let rowsAbort = null;

function paintRowStats(payload) {
  const chips = [];
  if (payload) {
    const count = (payload.items || []).length;
    chips.push(statChip(count + (count === 1 ? " row" : " rows"), "table-query-count"));
    const capacity = formatCapacity(payload.read_units, payload.write_units);
    if (capacity) chips.push(statChip(capacity, "table-query-capacity", "Consumed capacity"));
    const elapsed = formatElapsed(payload.elapsed_ms);
    if (elapsed) chips.push(statChip(elapsed, "table-query-time"));
  }
  tableQueryStats.replaceChildren(...chips);
}

// The Count pill, with the read's capacity and time: the Scan or Query as count(*).
function paintCountStats(payload) {
  const count = Number(payload.count) || 0;
  const chips = [statChip("Count " + count.toLocaleString(), "table-query-total", "Items the read matches")];
  const capacity = formatCapacity(payload.read_units, payload.write_units);
  if (capacity) chips.push(statChip(capacity, "table-query-capacity", "Consumed capacity"));
  const elapsed = formatElapsed(payload.elapsed_ms);
  if (elapsed) chips.push(statChip(elapsed, "table-query-time"));
  tableQueryStats.replaceChildren(...chips);
}

// Tables and indexes ("table" or "table/index") whose Scan count the user agreed to in this page;
// the server stops asking for them.
const countConfirmed = new Set();
const countPop = document.querySelector("#count-pop");

/**
 * The confirmation text for a Scan count of `table`, or of its index `index` when one is named,
 * which holds about `items` items (or null when that can't be told).
 */
function countConfirmNote(table, index, items) {
  const what = index ? `The ${index} index on ${table}` : table;
  const whole = index ? "the whole index" : "the whole table";
  const size =
    items == null
      ? `dqlrs can't tell how many items ${index ? `the ${index} index on ${table}` : table} holds.`
      : `${what} holds about ${Number(items).toLocaleString()} items, as DynamoDB last reported (it updates this about every six hours).`;
  return `${size} A Scan count reads every item, whatever the filters, so it costs about as much read capacity as reading ${whole}.`;
}

/** What a Count agreement covers: the table, or one of its indexes. */
function countScope(read) {
  const index = read.source && read.source !== "-" ? read.source : "";
  return index ? `${read.table}/${index}` : read.table;
}

/** Ask before a Scan count reads a big table or index. Resolves true to go ahead. */
function askCountConfirm(table, index, items) {
  document.querySelector("#count-pop-title").textContent = index
    ? "Count reads the whole index"
    : "Count reads the whole table";
  document.querySelector("#count-pop-note").textContent = countConfirmNote(table, index, items);
  return new Promise((resolve) => {
    const go = document.querySelector("#count-pop-go");
    const cancel = document.querySelector("#count-pop-cancel");
    const finish = (answer) => {
      go.removeEventListener("click", onGo);
      cancel.removeEventListener("click", onCancel);
      countPop.removeEventListener("close", onClose);
      if (countPop.open) countPop.close();
      resolve(answer);
    };
    const onGo = () => finish(true);
    const onCancel = () => finish(false);
    const onClose = () => finish(false);
    go.addEventListener("click", onGo);
    cancel.addEventListener("click", onCancel);
    countPop.addEventListener("close", onClose);
    countPop.showModal();
    cancel.focus();
  });
}

// Count reads every matching item, so it shares Cancel with a page load. A page still loading
// is dropped here only: an /api/stop now could land after the count starts and stop it instead.
async function countRows(read) {
  if (!read || !state.table) return;
  if (rowsAbort) {
    const loading = rowsAbort;
    setRowsLoading(null);
    loading.byUser = true;
    loading.abort();
  }
  const table = state.table;
  const controller = new AbortController();
  setRowsLoading(controller);
  try {
    const scope = countScope(read);
    const confirmed = countConfirmed.has(scope);
    const payload = await api("/api/count", { method: "POST", body: { read, confirmed }, signal: controller.signal });
    if (rowsAbort === controller) setRowsLoading(null);
    if (state.table !== table) return;
    if (payload.confirm) {
      // A Scan of a big table, or one of unknown size: nothing ran yet.
      if (!(await askCountConfirm(read.table, payload.index || "", payload.items))) return;
      countConfirmed.add(scope);
      await countRows(read);
      return;
    }
    paintCountStats(payload);
  } catch (error) {
    if (rowsAbort === controller) setRowsLoading(null);
    if (controller.signal.aborted || state.table !== table) return;
    tableQueryStats.replaceChildren(statChip(error.message, "table-query-count-error"));
  }
}

function setRowsLoading(controller) {
  rowsAbort = controller;
  tableQueryCancel.hidden = !controller;
  if (controller) tableQueryStats.replaceChildren();
}

function cancelRows() {
  if (!rowsAbort) return;
  const controller = rowsAbort;
  setRowsLoading(null);
  controller.byUser = true;
  controller.abort();
  // The server stops the read like an editor run's Stop.
  api("/api/stop", { method: "POST" }).catch(() => {});
}

tableQueryCancel.addEventListener("click", cancelRows);
document.querySelector("#tables-view").addEventListener("keydown", (event) => {
  if (event.key !== "Escape" || !rowsAbort) return;
  event.preventDefault();
  cancelRows();
});

async function loadRows() {
  closeRowPop();
  if (rowsAbort) {
    rowsAbort.abort();
    setRowsLoading(null);
  }
  if (!state.table) return;
  const body = document.querySelector("#rows-body");
  document.querySelector("#rows-title").textContent = state.table;
  document.querySelector("#rows-meta").textContent = "50 rows at a time";
  const table = state.table;
  const dql = state.tableDql;
  const read = state.tableRead;
  const page = state.page;
  const cached = rowsCache.get(table, dql, page);
  if (cached) {
    paintRowPage(cached);
    return;
  }
  const generation = rowsCache.generation;
  body.replaceChildren(note("Loading…", false));
  setBrowserSchema(null);
  const controller = new AbortController();
  setRowsLoading(controller);
  try {
    // A read from the picker goes as JSON; the server builds and runs it. With no read, the
    // table's first pages.
    const payload = read
      ? await api("/api/rows", { method: "POST", body: { read, page }, signal: controller.signal })
      : await api("/api/rows?" + new URLSearchParams({ table, page: String(page) }).toString(), {
        signal: controller.signal,
      });
    if (rowsAbort === controller) setRowsLoading(null);
    if (rowsCache.generation !== generation) return;
    rowsCache.set(table, dql, page, payload);
    if (state.table === table && state.tableDql === dql && state.page === page) {
      paintRowPage(payload);
    }
  } catch (error) {
    if (rowsAbort === controller) setRowsLoading(null);
    if (controller.signal.aborted) {
      // Cancel leaves a note; a newer read that replaced this one paints its own rows.
      if (controller.byUser) body.replaceChildren(note("Read cancelled.", false));
      return;
    }
    if (rowsCache.generation !== generation) return;
    if (state.table === table && state.tableDql === dql && state.page === page) {
      body.replaceChildren(note(error.message, true));
      setBrowserSchema(null);
    }
  }
}

function changePage(delta) {
  const next = state.page + delta;
  if (next < 0 || (delta > 0 && !state.hasMore)) return;
  state.page = next;
  loadRows();
}

function isUnreachable(error) {
  if (!error || error.serverAway) return Boolean(error && error.serverAway);
  const message = String(error.message || "");
  return error instanceof TypeError
    || /failed to fetch|networkerror|network request failed|load failed/i.test(message);
}

function serverAwayError() {
  const error = new Error("The server went away.");
  error.serverAway = true;
  return error;
}

function reportError(error) {
  if (error && error.serverAway) return;
  window.alert(error.message);
}

const confirmAction = createConfirmDialog();
const promptAction = createPromptDialog();

const serverPop = document.querySelector("#server-pop");
const serverStatus = document.querySelector("#server-pop-status");
const serverRetry = document.querySelector("#server-retry");

function showServerAway() {
  if (serverPop.open) return;
  serverStatus.textContent = "";
  serverPop.showModal();
}

serverPop.addEventListener("cancel", (event) => {
  event.preventDefault();
});

serverRetry.addEventListener("click", () => {
  void retryServer();
});

async function retryServer() {
  serverRetry.disabled = true;
  serverStatus.textContent = "Checking…";
  try {
    const response = await fetch("/api/config", { cache: "no-store" });
    if (!response.ok) throw new Error(String(response.status));
    await response.json().catch(() => ({}));
    serverPop.close();
    serverStatus.textContent = "";
    if (!state.booted) await boot();
  } catch {
    serverStatus.textContent = "Still unavailable.";
  } finally {
    serverRetry.disabled = false;
  }
}

// POST /api/run. A run that grants MCP read access stops before anything runs (409) until the
// person confirms the tables here; agents cannot confirm, since /api/* is browser-only. An agent
// can write a GRANT into a .dql file; the person still decides (attack 06).
async function postRun(doc) {
  const send = (confirmGrants) => fetchServer("/api/run", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    // The server resolves ./ paths in SAVE, LOAD, and local tables against this file's folder.
    body: JSON.stringify({ dql: doc.text, path: doc.path || "", confirm_grants: confirmGrants }),
  });
  const response = await send(false);
  if (response.status !== 409) return response;
  const payload = await response.json().catch(() => ({}));
  if (payload.confirm !== "grant") throw new Error(payload.error || "run refused");
  const tables = (payload.tables || []).join(", ");
  const where = doc.path ? ` in ${doc.path}` : "";
  const confirmed = await confirmAction(
    `This run${where} will let agents read every row of ${tables}. Look at who wrote that part of the file before you run it.`,
    { title: "Let agents read these rows?", okLabel: "Run and allow reading", danger: true },
  );
  if (!confirmed) {
    const cancelled = new Error("cancelled");
    cancelled.cancelled = true;
    throw cancelled;
  }
  return send(true);
}

async function fetchServer(url, options) {
  try {
    return await fetch(url, options);
  } catch (error) {
    if (isUnreachable(error)) {
      showServerAway();
      throw serverAwayError();
    }
    throw error;
  }
}

async function api(url, options = {}) {
  const response = await fetchServer(url, {
    method: options.method || "GET",
    headers: options.body ? { "Content-Type": "application/json" } : undefined,
    body: options.body ? JSON.stringify(options.body) : undefined,
    signal: options.signal,
  });
  const payload = await response.json().catch(() => ({}));
  if (!response.ok) throw tokenError(response, payload);
  return payload;
}
