// Table browser read picker: SCAN/SELECT from source, keys, filters, and order.

import { closeDetachedCombos, createCombo } from "./combo.js";
import { highlightParts } from "./dql-tokens.js";

export const COMPARE_OPS = [
  { id: "eq", label: "=", dql: "=" },
  { id: "ne", label: "≠", dql: "<>" },
  { id: "lt", label: "<", dql: "<" },
  { id: "le", label: "≤", dql: "<=" },
  { id: "gt", label: ">", dql: ">" },
  { id: "ge", label: "≥", dql: ">=" },
  { id: "between", label: "between", dql: "BETWEEN", values: 2 },
];

export const FUNCTION_OPS = [
  { id: "begins_with", label: "begins with", dql: "begins_with", fn: true },
  { id: "contains", label: "contains", dql: "contains", fn: true },
  { id: "exists", label: "exists", dql: "attribute_exists", fn: true, values: 0 },
  { id: "not_exists", label: "not exists", dql: "attribute_not_exists", fn: true, values: 0 },
  { id: "attribute_type", label: "type is", dql: "attribute_type", fn: true, type: true },
  { id: "size", label: "size", dql: "size", fn: true, size: true },
];

export const SIZE_COMPARE_OPS = COMPARE_OPS.filter((op) => op.id !== "between");

export const KEY_HASH_OPS = COMPARE_OPS.filter((op) => op.id === "eq");
export const KEY_RANGE_OPS = [
  ...COMPARE_OPS.filter((op) => op.id !== "ne"),
  FUNCTION_OPS.find((op) => op.id === "begins_with"),
];
export const KEY_SCAN_OPS = [
  ...COMPARE_OPS,
  FUNCTION_OPS.find((op) => op.id === "begins_with"),
];
export const FILTER_OPS = [...COMPARE_OPS, ...FUNCTION_OPS];

export const ATTR_TYPES = ["S", "N", "B", "BOOL", "NULL", "L", "M", "SS", "NS", "BS"];



/**
 * Pieces of the Keys box text for highlighting, covering every character in order:
 * `{ text, kind, key }`. `key` numbers each key (a lone value or a tuple) from 0, so keys can
 * alternate colors. `kind` is "hash" or "range" for values, "tuple" for a key's parentheses,
 * "punct" for commas and the parentheses around a list of tuples, "error" for what cannot be
 * a key (a tuple with three or more parts, an unclosed quote, an extra ")"), or "" for space.
 */
export function keyHighlightSpans(text) {
  const src = String(text || "");
  const tokens = [];
  let i = 0;
  while (i < src.length) {
    const ch = src[i];
    if (ch === "(" || ch === ")" || ch === ",") {
      tokens.push({ t: ch, s: i, e: i + 1 });
      i += 1;
    } else if (/\s/.test(ch)) {
      let j = i;
      while (j < src.length && /\s/.test(src[j])) j += 1;
      tokens.push({ t: "ws", s: i, e: j });
      i = j;
    } else if (ch === "'" || ch === '"') {
      let j = i + 1;
      let closed = false;
      while (j < src.length) {
        if (src[j] === ch && src[j + 1] === ch) {
          j += 2;
          continue;
        }
        j += 1;
        if (src[j - 1] === ch) {
          closed = true;
          break;
        }
      }
      tokens.push({ t: "v", s: i, e: j, bad: !closed });
      i = j;
    } else {
      let j = i;
      while (j < src.length && !"(),\n\r".includes(src[j])) j += 1;
      let end = j;
      while (end > i && /\s/.test(src[end - 1])) end -= 1;
      tokens.push({ t: "v", s: i, e: end });
      if (end < j) tokens.push({ t: "ws", s: end, e: j });
      i = j;
    }
  }

  // Group tokens by parentheses: a group holds values, nested groups, and separators.
  let at = 0;
  const readGroup = (open) => {
    const node = { open, close: null, items: [] };
    while (at < tokens.length) {
      const token = tokens[at];
      at += 1;
      if (token.t === "(") node.items.push(readGroup(token));
      else if (token.t === ")") {
        if (open) {
          node.close = token;
          return node;
        }
        node.items.push({ stray: token });
      } else node.items.push(token);
    }
    return node;
  };
  const root = readGroup(null);

  const kinds = new Map();
  const keyOf = new Map();
  let keyIndex = 0;
  const mark = (token, kind, key = null) => {
    if (!token) return;
    kinds.set(token, kind);
    if (key !== null) keyOf.set(token, key);
  };
  const isGroup = (item) => item && item.items;
  const visitList = (node) => {
    for (const item of node.items) {
      if (item.stray) mark(item.stray, "error");
      else if (isGroup(item)) visitGroup(item);
      else if (item.t === "v") {
        mark(item, item.bad ? "error" : "hash", keyIndex);
        keyIndex += 1;
      } else if (item.t === ",") mark(item, "punct");
    }
  };
  const visitGroup = (group) => {
    if (group.items.some(isGroup)) {
      // A list of tuples: its own parentheses are punctuation.
      mark(group.open, "punct");
      mark(group.close, group.close ? "punct" : null);
      visitList(group);
      return;
    }
    const values = group.items.filter((item) => item.t === "v");
    const key = keyIndex;
    keyIndex += 1;
    const tooMany = values.length > 2 || !group.close;
    mark(group.open, tooMany ? "error" : "tuple", key);
    mark(group.close, tooMany ? "error" : "tuple", key);
    values.forEach((value, index) => {
      mark(value, tooMany || value.bad ? "error" : index === 0 ? "hash" : "range", key);
    });
    for (const item of group.items) {
      if (item.t === "," || item.t === "ws") mark(item, item.t === "," ? "punct" : "", key);
    }
  };
  visitList(root);

  return tokens.map((token) => ({
    text: src.slice(token.s, token.e),
    kind: kinds.get(token) || "",
    key: keyOf.has(token) ? keyOf.get(token) : null,
  }));
}

export function batchKeyHint(table, sourceName) {
  const source = sourceOf(table, sourceName, "query");
  const hash = source.hashKey || "hash";
  if (source.rangeKey) {
    return `${hash} keys, or (${hash}, ${source.rangeKey}) pairs`;
  }
  return `${hash} keys: a, b, c`;
}

export function opById(id, ops) {
  return (ops || FILTER_OPS).find((op) => op.id === id) || COMPARE_OPS[0];
}

export function opsFor(kind, role, mode) {
  if (kind === "filter") return FILTER_OPS;
  if (mode === "query" && role === "hash") return KEY_HASH_OPS;
  if (mode === "query") return KEY_RANGE_OPS;
  return KEY_SCAN_OPS;
}

/**
 * The source menu's values: "" is "--" (no USING; dqlrs picks an index itself), TABLE_SOURCE
 * ("-") is the table (`USING -` turns that off), and anything else names an index (`USING name`).
 * Keys mode reads by primary key, where the table and "--" are the same read (KEYS IN).
 */
export const TABLE_SOURCE = "-";

export function tableSource(table) {
  const keys = Array.isArray(table && table.keys) ? table.keys : [];
  const hash = keys.find((key) => key.role === "hash");
  const range = keys.find((key) => key.role === "range");
  return {
    name: "",
    kind: "table",
    hashKey: hash ? hash.name : "",
    rangeKey: range ? range.name : "",
  };
}

export function listedIndexes(table) {
  return Array.isArray(table && table.indexes) ? table.indexes : [];
}

export function availableSources(table, mode) {
  const sources = [tableSource(table), { ...tableSource(table), name: TABLE_SOURCE }];
  for (const index of listedIndexes(table)) {
    if (mode === "scan" && index.kind === "local") continue;
    sources.push({
      name: index.name,
      kind: index.kind || "global",
      hashKey: index.hashKey || "",
      rangeKey: index.rangeKey || "",
    });
  }
  return sources;
}

export function sourceOf(table, sourceName, mode) {
  const sources = availableSources(table, mode);
  return sources.find((source) => source.name === (sourceName || "")) || sources[0];
}

export function sourceKeys(table, sourceName, mode) {
  const source = sourceOf(table, sourceName, mode);
  const keys = [];
  if (source.hashKey) keys.push({ name: source.hashKey, role: "hash" });
  if (source.rangeKey && source.rangeKey !== source.hashKey) {
    keys.push({ name: source.rangeKey, role: "range" });
  }
  return keys;
}

export function attributeType(table, extra, name) {
  const listed = Array.isArray(table && table.attributes) ? table.attributes : [];
  const hit = listed.find((attr) => attr.name === name);
  if (hit && hit.type) return hit.type;
  const extras = extra instanceof Map ? extra : null;
  return extras && extras.get(name) || "";
}

export function roleLabel(role) {
  if (role === "hash") return "hash";
  if (role === "range") return "range";
  if (role === "index-hash") return "index hash";
  if (role === "index-range") return "index range";
  return "";
}

export function attributeLabel(item) {
  const role = roleLabel(item && item.role);
  const name = item && item.name ? item.name : "";
  return role ? `${name} (${role})` : name;
}

export function filterAttributes(table, extraNames) {
  const names = [];
  const seen = new Set();
  const add = (name, type, role) => {
    if (!name || seen.has(name)) return;
    seen.add(name);
    names.push({ name, type: type || "", role: role || "" });
  };
  for (const key of sourceKeys(table, "", "query")) {
    add(key.name, attributeType(table, extraNames, key.name), key.role);
  }
  for (const index of listedIndexes(table)) {
    add(index.hashKey, attributeType(table, extraNames, index.hashKey), "index-hash");
    add(index.rangeKey, attributeType(table, extraNames, index.rangeKey), "index-range");
  }
  const listed = Array.isArray(table && table.attributes) ? table.attributes : [];
  for (const attr of listed) add(attr.name, attr.type);
  const extras = extraNames instanceof Map ? extraNames.keys() : extraNames || [];
  for (const name of extras) add(name, extraNames instanceof Map ? extraNames.get(name) : "");
  return names;
}

export function keyAttributeSuggestions(table, sourceName, mode, extraNames) {
  const names = [];
  const seen = new Set();
  const add = (name, role) => {
    if (!name || seen.has(name)) return;
    seen.add(name);
    names.push({
      name,
      type: attributeType(table, extraNames, name),
      role: role || "",
    });
  };
  for (const key of sourceKeys(table, sourceName, mode)) add(key.name, key.role);
  for (const attr of filterAttributes(table, extraNames)) {
    add(attr.name, attr.role);
  }
  return names;
}

export function defaultReadState() {
  return {
    source: "",
    mode: "scan",
    order: "forward",
    keys: [],
    filters: [],
    batchKeys: "",
  };
}

/**
 * A Scan has no key conditions in DynamoDB: every condition is a filter. Key rows a Query left
 * behind become filters, ahead of the others, so the statement stays the same.
 */
function scanConditions(next) {
  const moved = next.keys
    .filter((row) => (row.attribute || "").trim())
    .map((row) => ({ ...row, role: "", locked: false }));
  next.filters = [...moved, ...next.filters];
  next.keys = [];
  return next;
}

/**
 * Back in Query mode, a filter on one of the source's keys becomes that key's condition again,
 * when its op is one a key condition allows. A Query's filter cannot name a key attribute.
 * Returns the attribute names it moved.
 */
function promoteKeyFilters(table, next) {
  const moved = [];
  for (const key of sourceKeys(table, next.source, next.mode)) {
    if (next.keys.some((row) => row.attribute === key.name)) continue;
    const allowed = new Set(opsFor("key", key.role, "query").map((op) => op.id));
    const index = next.filters.findIndex((row) => row.attribute === key.name && allowed.has(row.op));
    if (index < 0) continue;
    const [row] = next.filters.splice(index, 1);
    const promoted = { ...row, role: key.role, sizeOp: "" };
    if (key.role === "hash") next.keys.unshift(promoted);
    else next.keys.push(promoted);
    moved.push(key.name);
  }
  return moved;
}

/** The note shown when filters moved to Key conditions, or "" when none did. */
export function promotedNote(names) {
  if (!names || !names.length) return "";
  const list = names.join(" and ");
  return `${list} moved to Key conditions: a Query can't filter on its keys.`;
}

export function ensureQueryKeys(table, state) {
  const next = {
    ...state,
    keys: (state.keys || []).map((row) => ({ ...row })),
    filters: (state.filters || []).map((row) => ({ ...row })),
  };
  delete next.promoted;
  if (next.mode === "scan") return scanConditions(next);
  if (next.mode === "query") {
    const moved = promoteKeyFilters(table, next);
    // Read once by the panel, which says the rows moved; never sent to the server.
    if (moved.length) next.promoted = moved;
  }
  if (next.mode !== "query") {
    for (const row of next.keys) row.locked = false;
    return next;
  }
  const keys = sourceKeys(table, next.source, next.mode);
  const hash = keys.find((key) => key.role === "hash");
  if (!hash) {
    if (!next.keys.length) {
      next.keys = [
        { id: "hash", attribute: "", op: "eq", value: "", value2: "", role: "hash", locked: false },
      ];
    }
    return next;
  }
  const existing = next.keys.find((row) => row.attribute === hash.name);
  if (existing) {
    existing.role = "hash";
    existing.op = "eq";
    existing.locked = true;
    return next;
  }
  next.keys = [
    { id: "hash", attribute: hash.name, op: "eq", value: "", value2: "", role: "hash", locked: true },
    ...next.keys,
  ];
  return next;
}

function option(select, value, label, selected) {
  const node = document.createElement("option");
  node.value = value;
  node.textContent = label;
  if (selected) node.selected = true;
  select.append(node);
}

function fillSelect(select, items, selected) {
  const wanted = selected || "";
  if (select.setItems) {
    const list = items.map((item) => ({ value: item.value, label: item.label }));
    if (wanted && !list.some((item) => item.value === wanted)) list.push({ value: wanted, label: wanted });
    select.setItems(list, wanted);
    return;
  }
  select.replaceChildren();
  for (const item of items) {
    option(select, item.value, item.label, item.value === wanted);
  }
  if (wanted && ![...select.options].some((node) => node.value === wanted)) {
    option(select, wanted, wanted, true);
  }
  select.value = wanted;
}

/** The attribute box's suggestions: each name once, with its key role as a hint. */
export function attributeItems(items) {
  const list = [];
  const seen = new Set();
  for (const item of items || []) {
    if (!item || !item.name || seen.has(item.name)) continue;
    seen.add(item.name);
    list.push({ value: item.name, label: item.name, hint: roleLabel(item.role) });
  }
  return list;
}

/** A combo in place of a <select> written in the page, keeping its id and label. */
function comboFor(select) {
  const combo = createCombo({ label: select.getAttribute("aria-label") || "" });
  combo.id = select.id;
  select.replaceWith(combo);
  return combo;
}

function paintPreview(node, text) {
  node.replaceChildren();
  if (!text) return;
  for (const part of highlightParts(text)) {
    if (!part.style) {
      node.append(part.text);
      continue;
    }
    const span = document.createElement("span");
    span.className = "tok-" + part.style.replaceAll(".", "-");
    span.textContent = part.text;
    node.append(span);
  }
}

function newRow(attribute, op, extra) {
  return {
    id: "r" + Math.random().toString(36).slice(2, 9),
    attribute: attribute || "",
    op: op || "eq",
    value: "",
    value2: "",
    role: "",
    locked: false,
    ...extra,
  };
}

// The Keys box interface keys-editor.js also provides, over a plain textarea.
function textareaKeysEditor(textarea) {
  return {
    get value() {
      return textarea.value;
    },
    set value(text) {
      textarea.value = text;
    },
    set placeholder(text) {
      textarea.placeholder = text;
    },
    focus: () => textarea.focus(),
    hasFocus: () => document.activeElement === textarea,
    onInput: (listener) => textarea.addEventListener("input", listener),
  };
}

/**
 * The read the browser sends: what the picker holds, for `POST /api/table-read`, `/api/rows`,
 * and `/api/explain`. The server looks up the table's definition itself.
 */
export function readRequest(table, state, extra) {
  const current = ensureQueryKeys(table, state || defaultReadState());
  const strip = (row) => ({
    attribute: row.attribute || "",
    op: row.op || "eq",
    value: String(row.value ?? ""),
    value2: String(row.value2 ?? ""),
    role: row.role || "",
    sizeOp: row.sizeOp || "",
  });
  return {
    table: (table && table.name) || "",
    mode: current.mode,
    source: current.source || "",
    order: current.order || "forward",
    keys: (current.keys || []).map(strip),
    filters: (current.filters || []).map(strip),
    batchKeys: current.batchKeys || "",
    extra: extra instanceof Map ? [...extra.keys()] : [...(extra || [])],
  };
}

// How long the preview waits after the last keystroke before it asks the server.
const PREVIEW_DELAY_MS = 120;

export function attachTableQuery(host, handlers = {}) {
  const onRun = handlers.onRun || (() => {});
  const onChange = handlers.onChange || (() => {});
  const onCount = handlers.onCount || null;
  // `preview(read)` resolves to `{ dql, error, keysLeftOut }` from the server, which builds every
  // statement. Without it there is no preview and Run stays off.
  const previewRead = handlers.preview || null;
  let table = null;
  let extra = new Map();
  let state = defaultReadState();
  let ran = "";
  let focusAttr = "";

  const sourceSelect = comboFor(host.querySelector("#table-query-source"));
  const scanBtn = host.querySelector("#table-query-scan");
  const queryBtn = host.querySelector("#table-query-query");
  const keysModeBtn = host.querySelector("#table-query-keys-mode");
  const orderGroup = host.querySelector("#table-query-order");
  const forwardBtn = host.querySelector("#table-query-forward");
  const reverseBtn = host.querySelector("#table-query-reverse");
  const runBtn = host.querySelector("#table-query-run");
  const countBtn = host.querySelector("#table-query-count-run");
  const addKey = host.querySelector("#table-query-add-key");
  const addFilter = host.querySelector("#table-query-add-filter");
  const keySection = host.querySelector("#table-query-key-section");
  const filterSection = host.querySelector("#table-query-filter-section");
  const keyHost = host.querySelector("#table-query-keys");
  const filterHost = host.querySelector("#table-query-filters");
  const batchSection = host.querySelector("#table-query-batch");
  // The Keys box. app.js passes a CodeMirror editor (keys-editor.js) through
  // handlers.createKeysEditor; without one, the plain textarea stands in.
  const batchTextarea = host.querySelector("#table-query-batch-keys");
  const batchInput = handlers.createKeysEditor
    ? handlers.createKeysEditor(batchTextarea, { submit: () => host.querySelector("#table-query-run")?.click() })
    : textareaKeysEditor(batchTextarea);
  const batchHint = host.querySelector("#table-query-batch-hint");
  const preview = host.querySelector("#table-query-dql");
  const errorNode = host.querySelector("#table-query-error");
  // Says when filters on the source's keys moved to Key conditions. It clears on the next redraw.
  const movedNote = document.createElement("p");
  movedNote.className = "table-query-moved";
  movedNote.dataset.testid = "table-query-moved";
  movedNote.setAttribute("role", "status");
  movedNote.hidden = true;
  host.querySelector("#table-query-keys").after(movedNote);

  function currentSource() {
    return sourceOf(table, state.source, state.mode);
  }

  function unusedKeys() {
    const used = new Set((state.keys || []).map((row) => row.attribute));
    return sourceKeys(table, state.source, state.mode).filter((key) => !used.has(key.name));
  }

  function syncModeButtons() {
    const isKeys = state.mode === "keys";
    scanBtn.setAttribute("aria-pressed", state.mode === "scan" ? "true" : "false");
    queryBtn.setAttribute("aria-pressed", state.mode === "query" ? "true" : "false");
    keysModeBtn.setAttribute("aria-pressed", isKeys ? "true" : "false");
    if (countBtn) countBtn.hidden = isKeys || !onCount;
    forwardBtn.setAttribute("aria-pressed", state.order === "forward" ? "true" : "false");
    reverseBtn.setAttribute("aria-pressed", state.order === "reverse" ? "true" : "false");
    orderGroup.classList.toggle("hidden", isKeys);
    // Key conditions belong to a Query. A Scan reads every item and only filters.
    keySection.classList.toggle("hidden", state.mode !== "query");
    filterSection.classList.toggle("hidden", isKeys);
    batchSection.classList.toggle("hidden", !isKeys);
    const source = sourceOf(table, state.source, "query");
    const hash = source.hashKey || "hash";
    const range = source.rangeKey;
    paintBatchHint();
    batchInput.placeholder = range ? `(${hash}, ${range})` : "a, b, c";
    if (!batchInput.hasFocus()) batchInput.value = state.batchKeys || "";
  }

  function sourceItems(mode, tableLabel) {
    return availableSources(table, mode).map((source) => {
      if (!source.name) return { value: "", label: "--" };
      if (source.name === TABLE_SOURCE) return { value: TABLE_SOURCE, label: tableLabel };
      const keys = [source.hashKey, source.rangeKey].filter(Boolean).join(", ");
      const kind = source.kind === "local" ? "local" : "global";
      return { value: source.name, label: keys ? `${source.name} (${kind}: ${keys})` : `${source.name} (${kind})` };
    });
  }

  function paintSources() {
    const selected = state.source || "";
    const sourceMode = state.mode === "keys" ? "query" : state.mode;
    fillSelect(sourceSelect, sourceItems(sourceMode, "Table"), selected);
    if (!sourceSelect.items.some((item) => item.value === selected)) {
      state.source = "";
      sourceSelect.value = "";
    }
  }

  function suggestionsFor(kind) {
    if (kind === "key") return keyAttributeSuggestions(table, state.source, state.mode, extra);
    return filterAttributes(table, extra);
  }

  function paintConditionRow(kind, row) {
    const wrap = document.createElement("div");
    wrap.className = "table-query-cond";
    wrap.dataset.kind = kind;
    wrap.dataset.id = row.id;
    wrap.dataset.testid = kind === "key" ? "table-query-key-row" : "table-query-filter-row";

    const suggestions = suggestionsFor(kind);
    const role = row.role || (suggestions.find((item) => item.name === row.attribute) || {}).role || "";
    const ops = opsFor(kind, role, state.mode);
    const attr = createCombo({
      editable: true,
      label: kind === "key" ? "Key attribute" : "Filter attribute",
      placeholder: "attribute",
    });
    attr.dataset.field = "attribute";
    // On the text box itself, so tests type and read its value as they did the plain input.
    attr.input.dataset.testid = "table-query-attr";
    attr.setItems(attributeItems(suggestions), row.attribute || "");
    if (row.locked) attr.readOnly = true;

    const op = createCombo({ label: "Condition" });
    op.dataset.field = "op";
    op.dataset.testid = "table-query-op";
    fillSelect(op, ops.map((item) => ({ value: item.id, label: item.label })), row.op);
    if (row.locked && state.mode === "query" && role === "hash") op.disabled = true;

    const value = document.createElement("input");
    value.type = "text";
    value.dataset.field = "value";
    value.spellcheck = false;
    value.autocomplete = "off";
    value.dataset.testid = "table-query-value";
    value.setAttribute("aria-label", "Value");
    value.placeholder = "value";
    value.value = row.value || "";

    const value2 = document.createElement("input");
    value2.type = "text";
    value2.dataset.field = "value2";
    value2.spellcheck = false;
    value2.autocomplete = "off";
    value2.dataset.testid = "table-query-value2";
    value2.setAttribute("aria-label", "Upper value");
    value2.placeholder = "and";
    value2.value = row.value2 || "";

    const sizeOp = createCombo({ label: "Size comparison" });
    sizeOp.dataset.field = "sizeOp";
    sizeOp.dataset.testid = "table-query-size-op";
    fillSelect(sizeOp, SIZE_COMPARE_OPS.map((item) => ({ value: item.id, label: item.label })), row.sizeOp || "gt");

    const type = createCombo({ label: "Attribute type" });
    type.dataset.field = "type";
    type.dataset.testid = "table-query-type";
    fillSelect(type, ATTR_TYPES.map((item) => ({ value: item, label: item })), row.value || "S");

    const remove = document.createElement("button");
    remove.type = "button";
    remove.dataset.field = "remove";
    remove.dataset.testid = "table-query-remove";
    remove.setAttribute("aria-label", "Remove condition");
    remove.textContent = "×";
    if (row.locked) remove.hidden = true;

    wrap.append(attr, op, sizeOp, value, value2, type, remove);
    syncValueFields(wrap, opById(row.op, ops));
    return wrap;
  }

  function refreshAttributeLists() {
    for (const node of host.querySelectorAll(".table-query-cond")) {
      const input = node.querySelector("[data-field=attribute]");
      if (!input?.setItems) continue;
      input.setItems(attributeItems(suggestionsFor(node.dataset.kind)));
    }
  }

  function syncValueFields(wrap, op) {
    const values = op.values === 0 ? 0 : op.values === 2 ? 2 : 1;
    wrap.querySelector("[data-field=sizeOp]").hidden = !op.size;
    wrap.querySelector("[data-field=value]").hidden = op.type || values === 0;
    wrap.querySelector("[data-field=value2]").hidden = values !== 2;
    wrap.querySelector("[data-field=type]").hidden = !op.type;
  }

  function paintRows() {
    keyHost.replaceChildren();
    for (const row of state.keys) {
      const node = paintConditionRow("key", row);
      bindRowEvents("key", node);
      keyHost.append(node);
    }
    filterHost.replaceChildren();
    for (const row of state.filters) {
      const node = paintConditionRow("filter", row);
      bindRowEvents("filter", node);
      filterHost.append(node);
    }
    addKey.disabled = false;
    if (focusAttr) {
      const node = host.querySelector(`[data-id="${focusAttr}"] [data-field=attribute]`);
      node?.focus();
      focusAttr = "";
    }
  }

  function paint() {
    const open = Boolean(table && table.name);
    host.classList.toggle("hidden", !open);
    host.hidden = !open;
    if (!open) {
      preview.replaceChildren();
      errorNode.hidden = true;
      errorNode.textContent = "";
      return;
    }
    state = ensureQueryKeys(table, state);
    movedNote.textContent = promotedNote(state.promoted);
    movedNote.hidden = !movedNote.textContent;
    delete state.promoted;
    const source = currentSource();
    if (state.mode === "scan" && source.kind === "local") state.source = "";
    paintSources();
    syncModeButtons();
    paintRows();
    // A redraw replaces the rows; a list left open by a replaced box closes with it.
    closeDetachedCombos();
    preview.dataset.testid = "table-query-dql";
    refresh(true);
  }

  // The last answer for the current read, and the request that is still out, if any.
  let shown = { dql: "", error: "", keysLeftOut: 0 };
  let previewSeq = 0;
  let previewTimer = null;
  let pending = null;
  let ranFollowsPreview = false;

  function showPreview(result) {
    shown = { dql: result.dql || "", error: result.error || "", keysLeftOut: Number(result.keysLeftOut) || 0 };
    paintBatchHint();
    paintPreview(preview, shown.dql);
    errorNode.textContent = shown.error;
    errorNode.hidden = !shown.error;
    if (ranFollowsPreview) {
      ran = shown.dql;
      ranFollowsPreview = false;
    }
    runBtn.classList.toggle("is-pending", Boolean(shown.dql) && shown.dql !== ran);
    runBtn.disabled = Boolean(shown.error) || !shown.dql;
    if (countBtn) countBtn.disabled = runBtn.disabled;
    host.dataset.preview = "ready";
    onChange({ table, state, read: readRequest(table, state, extra), dql: shown.dql, error: shown.error });
  }

  // Ask for the preview of the read as it is now. Only the newest answer is shown; an older one
  // that arrives late is dropped. Run waits for the answer that is out.
  function refresh(immediate) {
    if (!table || !table.name) return;
    if (!previewRead) {
      showPreview({ dql: "", error: "" });
      return;
    }
    const seq = ++previewSeq;
    runBtn.disabled = true;
    if (countBtn) countBtn.disabled = true;
    host.dataset.preview = "pending";
    clearTimeout(previewTimer);
    let settle;
    pending = new Promise((resolve) => {
      settle = resolve;
    });
    const ask = async () => {
      const read = readRequest(table, state, extra);
      let result;
      try {
        result = await previewRead(read);
      } catch (failure) {
        result = { dql: "", error: (failure && failure.message) || String(failure) };
      }
      if (seq !== previewSeq) {
        settle();
        return;
      }
      pending = null;
      showPreview(result);
      settle();
    };
    if (immediate) void ask();
    else previewTimer = setTimeout(ask, PREVIEW_DELAY_MS);
  }

  function rowList(kind) {
    return kind === "key" ? state.keys : state.filters;
  }

  // The hint under the Keys box says how many repeated keys the server's statement leaves out.
  function paintBatchHint() {
    const hint = batchKeyHint(table, state.source);
    const dropped = state.mode === "keys" ? shown.keysLeftOut : 0;
    batchHint.textContent = dropped
      ? `${hint} · ${dropped} repeated ${dropped === 1 ? "key" : "keys"} left out`
      : hint;
  }

  function livePreview() {
    paintBatchHint();
    refresh(false);
  }

  function applyAttribute(kind, id, name, node) {
    const list = rowList(kind);
    const row = list.find((item) => item.id === id);
    if (!row || row.locked) return;
    row.attribute = name;
    if (kind === "key") {
      const key = sourceKeys(table, state.source, state.mode).find((item) => item.name === row.attribute);
      row.role = key ? key.role : "";
      const ops = opsFor("key", row.role, state.mode);
      if (!ops.some((op) => op.id === row.op)) row.op = ops[0].id;
      if (node) {
        const opSelect = node.querySelector("[data-field=op]");
        fillSelect(opSelect, ops.map((item) => ({ value: item.id, label: item.label })), row.op);
        opSelect.disabled = Boolean(row.locked && state.mode === "query" && row.role === "hash");
        syncValueFields(node, opById(row.op, ops));
      }
    }
    livePreview();
  }

  function updateRow(kind, id, patch) {
    const list = rowList(kind);
    const row = list.find((item) => item.id === id);
    if (!row) return;
    Object.assign(row, patch);
    if (patch.attribute && kind === "key") {
      const key = sourceKeys(table, state.source, state.mode).find((item) => item.name === row.attribute);
      row.role = key ? key.role : "";
      const ops = opsFor("key", row.role, state.mode);
      if (!ops.some((op) => op.id === row.op)) row.op = ops[0].id;
    }
    paint();
  }

  function bindRowEvents(kind, node) {
    node.addEventListener("change", (event) => {
      const field = event.target.dataset.field;
      const id = node.dataset.id;
      if (field === "attribute") applyAttribute(kind, id, event.target.value, node);
      else if (field === "op") updateRow(kind, id, { op: event.target.value });
      else if (field === "sizeOp") updateRow(kind, id, { sizeOp: event.target.value });
      else if (field === "type") updateRow(kind, id, { value: event.target.value });
    });
    node.addEventListener("input", (event) => {
      const field = event.target.dataset.field;
      const id = node.dataset.id;
      if (field === "attribute") applyAttribute(kind, id, event.target.value, node);
      else if (field === "value" || field === "value2") {
        const list = rowList(kind);
        const row = list.find((item) => item.id === id);
        if (!row) return;
        row[field] = event.target.value;
        livePreview();
      }
    });
    node.addEventListener("click", (event) => {
      const button = event.target.closest("[data-field=remove]");
      if (!button) return;
      const id = node.dataset.id;
      if (kind === "key") state.keys = state.keys.filter((row) => row.id !== id);
      else state.filters = state.filters.filter((row) => row.id !== id);
      paint();
    });
  }

  sourceSelect.addEventListener("change", () => {
    state.source = sourceSelect.value;
    if (state.mode !== "keys") state.keys = [];
    paint();
  });
  scanBtn.addEventListener("click", () => {
    state.mode = "scan";
    paint();
  });
  queryBtn.addEventListener("click", () => {
    state.mode = "query";
    paint();
  });
  keysModeBtn.addEventListener("click", () => {
    state.mode = "keys";
    paint();
    batchInput.focus();
  });
  batchInput.onInput(() => {
    state.batchKeys = batchInput.value;
    livePreview();
  });
  forwardBtn.addEventListener("click", () => {
    state.order = "forward";
    paint();
  });
  reverseBtn.addEventListener("click", () => {
    state.order = "reverse";
    paint();
  });
  addKey.addEventListener("click", () => {
    const next = unusedKeys()[0];
    const row = newRow(next ? next.name : "", "eq", {
      role: next ? next.role : "",
      locked: Boolean(next && state.mode === "query" && next.role === "hash"),
    });
    state.keys.push(row);
    focusAttr = row.id;
    paint();
  });
  addFilter.addEventListener("click", () => {
    const row = newRow("", "eq");
    state.filters.push(row);
    focusAttr = row.id;
    paint();
  });
  // A keystroke may still be waiting for its preview. Settle on the read as it is now; false
  // when it cannot run.
  async function settled() {
    if (previewTimer || pending) {
      clearTimeout(previewTimer);
      previewTimer = null;
      refresh(true);
    }
    while (pending) await pending;
    if (shown.error) {
      errorNode.textContent = shown.error;
      errorNode.hidden = false;
      return false;
    }
    return Boolean(shown.dql);
  }

  countBtn?.addEventListener("click", async () => {
    if (!onCount || state.mode === "keys" || !(await settled())) return;
    onCount({ table, state, read: readRequest(table, state, extra), dql: shown.dql });
  });

  host.addEventListener("submit", async (event) => {
    event.preventDefault();
    if (!(await settled())) return;
    ran = shown.dql;
    runBtn.classList.remove("is-pending");
    onRun({ table, state, read: readRequest(table, state, extra), dql: ran });
  });

  paint();

  return {
    reset(nextTable) {
      table = nextTable || null;
      extra = new Map();
      state = defaultReadState();
      ran = "";
      ranFollowsPreview = Boolean(table && table.name);
      paint();
      runBtn.classList.remove("is-pending");
    },
    updateTable(nextTable) {
      if (!nextTable) return;
      table = nextTable;
      paint();
    },
    addAttributes(names) {
      let added = false;
      for (const name of names || []) {
        if (!name) continue;
        if (!extra.has(name)) added = true;
        extra.set(name, extra.get(name) || "");
      }
      if (added) refreshAttributeLists();
    },
    markRan(dql) {
      ran = dql || shown.dql;
      runBtn.classList.toggle("is-pending", shown.dql !== ran);
    },
    statement: () => shown.dql,
    error: () => shown.error,
    read: () => readRequest(table, state, extra),
    state() {
      return {
        ...state,
        keys: state.keys.map((row) => ({ ...row })),
        filters: state.filters.map((row) => ({ ...row })),
      };
    },
  };
}
