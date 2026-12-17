/**
 * DQL token styles for the CodeMirror stream mode.
 *
 * Add a word to the matching group to highlight it. Groups map onto
 * CodeMirror tag names (`keyword`, `typeName`, `variableName.function`,
 * `bool`, `null`). The parser treats these words as case-insensitive.
 */
import { StringStream } from "./vendor/codemirror.js";

const groups = {
  keyword: [
    "SELECT", "SCAN", "INSERT", "UPDATE", "CREATE", "ALTER",
    "DUMP", "LOAD", "EXPLAIN", "ANALYZE", "SHOW", "LIKE", "DESCRIBE",
    "FROM", "WHERE", "JOIN", "ON", "WITH", "INTO", "VALUES", "SET", "ADD", "REMOVE", "USING",
    "LIMIT", "ORDER", "BY", "ASC", "DESC", "AS", "KEYS", "IN", "CONSISTENT",
    "THROTTLE", "RETURNS", "SAVE", "PARENTS",
    "TABLE", "DYNAMODB", "LOCALTABLE", "TEMPTABLE",
    "GRANT", "REVOKE", "MCP", "READ", "GRANTS",
    "INDEX", "GLOBAL", "HASH", "RANGE", "KEY", "THROUGHPUT", "TP",
    "IF", "NOT", "EXISTS", "INCLUDE", "ALL", "SCHEMA",
    "AND", "OR", "BETWEEN",
    "NONE", "UPDATED", "OLD", "NEW",
    "LS", "ST", "OPT", "OPTIONS", "HELP", "USE", "WATCH",
  ],
  /* DROP and DELETE are destructive, so they render red rather than teal. */
  deleted: ["DROP", "DELETE"],
  typeName: ["STRING", "NUMBER", "BINARY", "BOOL", "BOOLEAN"],
  "variableName.function": [
    "COUNT", "SIZE", "BEGINS_WITH", "CONTAINS",
    "ATTRIBUTE_EXISTS", "ATTRIBUTE_NOT_EXISTS", "ATTRIBUTE_TYPE",
    "IF_NOT_EXISTS", "LIST_APPEND",
    "TIMESTAMP", "TS", "UTCTIMESTAMP", "UTCTS", "NOW", "UTCNOW", "MS", "INTERVAL",
  ],
  bool: ["TRUE", "FALSE"],
  null: ["NULL"],
};

const styleOf = new Map();
for (const [style, words] of Object.entries(groups)) {
  for (const word of words) {
    const key = word.toUpperCase();
    if (styleOf.has(key)) throw new Error(`duplicate DQL word ${key}`);
    styleOf.set(key, style);
  }
}

export function knownWords() {
  return [...styleOf.keys()];
}

export function styleForWord(word) {
  return styleOf.get(String(word).toUpperCase()) || null;
}

export function startState() {
  return { quote: null };
}

export function tokenDql(stream, state) {
  if (state.quote) {
    consumeString(stream, state);
    return "string";
  }
  if (stream.eatSpace()) return null;
  if (stream.match("--")) {
    stream.skipToEnd();
    return "comment";
  }
  if (stream.match(/^b["']/i) || stream.match(/^["']/)) {
    state.quote = stream.current().slice(-1);
    consumeString(stream, state);
    return "string";
  }
  if (stream.match(/^-?\d+(?:\.\d*)?/) || stream.match(/^\.\d+/)) return "number";
  if (stream.match(/^(?:<>|!=|<=|>=)/)) return "operator";
  if (stream.match(/^[*=<>!+\-/,;:()[\]{}]/)) return "operator";
  if (stream.match(/^[A-Za-z_][A-Za-z0-9_.-]*/)) {
    return styleForWord(stream.current()) || "variableName";
  }
  stream.next();
  return null;
}

function consumeString(stream, state) {
  let escaped = false;
  while (!stream.eol()) {
    const ch = stream.next();
    if (escaped) {
      escaped = false;
      continue;
    }
    if (ch === "\\") {
      escaped = true;
      continue;
    }
    if (ch === state.quote) {
      state.quote = null;
      return;
    }
  }
}

/** Tokenize source the same way the editor does. Whitespace tokens are omitted. */
export function highlightSource(text) {
  return highlightParts(text).filter((part) => part.style);
}

/** Tokenize source and keep spaces and newlines so a result can be painted. */
export function highlightParts(text) {
  const state = startState();
  const parts = [];
  const lines = String(text).split("\n");
  for (let i = 0; i < lines.length; i += 1) {
    const stream = new StringStream(lines[i], 4, 2, null);
    while (!stream.eol()) {
      const style = tokenDql(stream, state);
      const value = stream.current();
      stream.start = stream.pos;
      if (value) parts.push({ text: value, style: style || "" });
    }
    if (i < lines.length - 1) parts.push({ text: "\n", style: "" });
  }
  return parts;
}

const WRITE_ACTIONS = new Set([
  "INSERT", "UPDATE", "DELETE", "DROP", "CREATE", "ALTER", "LOAD",
]);
const ACTION_PREFIX = new Set(["EXPLAIN", "ANALYZE"]);

/**
 * Categories shown on the editor title, in that order. A scan or count is a select.
 * A read with a `SAVE 'file'` clause is a save: it writes a file.
 */
export const QUERY_KINDS = [
  "create", "alter", "drop", "grant", "select", "insert", "update", "delete", "save", "load",
];

const KIND_OF = {
  CREATE: "create",
  ALTER: "alter",
  DROP: "drop",
  GRANT: "grant",
  SELECT: "select",
  SCAN: "select",
  COUNT: "select",
  INSERT: "insert",
  UPDATE: "update",
  DELETE: "delete",
  SAVE: "save",
  LOAD: "load",
};

/**
 * How severe it is to run the category.
 * `high` is red (DDL and grant), `mid` is yellow (writes), `low` is blue (reads).
 */
const KIND_SEVERITY = {
  create: "high",
  alter: "high",
  drop: "high",
  grant: "high",
  insert: "mid",
  update: "mid",
  delete: "mid",
  save: "mid",
  load: "mid",
  select: "low",
};

/** The title-bar category for a statement's action word, or "" when it has none. */
export function queryKind(action) {
  return KIND_OF[action] || "";
}

/** `high`, `mid`, or `low` for a title-bar category, or "" when it has none. */
export function queryKindSeverity(kind) {
  return KIND_SEVERITY[kind] || "";
}

/**
 * One entry per query. `band` is `write` (light red), `write-even` (a darker
 * red on even queries), `alt` (very light stripe on even reads), or `plain`.
 *
 * The colored range starts at a comment that touches the query and runs
 * through the query, a comment after it, and the blank lines that follow.
 * A blank line is the boundary and keeps the previous query's color.
 */
let lastBandsText = null;
let lastBands = [];

/** The bands are cached for the last text, so callers must not change them. */
export function queryBands(text) {
  const src = String(text);
  if (src === lastBandsText) return lastBands;
  const bands = computeQueryBands(src);
  lastBandsText = src;
  lastBands = bands;
  return bands;
}

function computeQueryBands(src) {
  const bands = [];
  let quote = null;
  let codeStart = -1;
  let action = "";
  let saves = false;

  function finish(end) {
    if (codeStart < 0) return;
    const write = WRITE_ACTIONS.has(action);
    const kind = queryKind(action);
    bands.push({
      from: codeStart,
      to: end,
      write,
      kind: saves && kind === "select" ? "save" : kind,
      index: bands.length,
      band: write
        ? bands.length % 2 === 0 ? "write-even" : "write"
        : bands.length % 2 === 0 ? "alt" : "plain",
    });
    codeStart = -1;
    action = "";
    saves = false;
  }

  for (let i = 0; i < src.length; i += 1) {
    const ch = src[i];
    const nxt = src[i + 1] || "";
    if (quote) {
      if (ch === "\\") {
        i += 1;
        continue;
      }
      if (ch === quote) quote = null;
      continue;
    }
    if (ch === "-" && nxt === "-") {
      while (i < src.length && src[i] !== "\n") i += 1;
      continue;
    }
    if (ch === "'" || ch === '"') {
      if (codeStart < 0) codeStart = i;
      quote = ch;
      continue;
    }
    if (/[A-Za-z_]/.test(ch)) {
      if (codeStart < 0) codeStart = i;
      let j = i + 1;
      while (j < src.length && /[A-Za-z0-9_.-]/.test(src[j])) j += 1;
      const word = src.slice(i, j).toUpperCase();
      if (!action || ACTION_PREFIX.has(action)) action = word;
      else if (word === "SAVE" && queryKind(action) === "select") {
        let k = j;
        while (k < src.length && /\s/.test(src[k])) k += 1;
        if (src[k] === "'" || src[k] === '"') saves = true;
      }
      i = j - 1;
      continue;
    }
    if (ch === ";") {
      finish(i + 1);
      continue;
    }
    if (codeStart < 0 && !/\s/.test(ch)) codeStart = i;
  }
  finish(src.length);
  return Object.freeze(expandQueryBands(src, bands).map((band) => Object.freeze(band)));
}

/**
 * How one query should be painted.
 * `write` / `write-even` fill the line. `bar` / `bar-even` are gutter marks.
 * `alt` is the light even-read stripe. `plain` draws nothing.
 *
 * Write highlight is `off` (no mark), `minimal` (a gutter bar), or `row`
 * (a full-line fill). A saved `minimalWrite: true` is the old checkbox for minimal.
 */
export function writeHighlightOf(options = {}) {
  const value = options && options.writeHighlight;
  if (value === "off" || value === "minimal" || value === "row") return value;
  if (options && options.minimalWrite === true) return "minimal";
  return "row";
}

export function bandAppearance(band, options = {}) {
  const evenOdd = options.evenOdd !== false;
  const writeHighlight = writeHighlightOf(options);
  if (band.write) {
    if (writeHighlight === "off") return evenOdd && band.index % 2 === 0 ? "alt" : "plain";
    const even = evenOdd && band.index % 2 === 0;
    if (writeHighlight === "minimal") return even ? "bar-even" : "bar";
    return even ? "write-even" : "write";
  }
  if (evenOdd && band.index % 2 === 0) return "alt";
  return "plain";
}

/** How many queries of each title-bar category are in `text`. */
export function queryKindCounts(text) {
  const counts = Object.fromEntries(QUERY_KINDS.map((kind) => [kind, 0]));
  for (const band of queryBands(text)) {
    if (band.kind) counts[band.kind] += 1;
  }
  return counts;
}

/**
 * The text Run will execute.
 * A selection that contains non-whitespace is returned as-is.
 * Otherwise the query band containing `head` is the current query.
 * Returns null when the cursor is outside every query.
 */
/**
 * Semicolon-separated statements in `text`, as offsets into that string.
 * A comment-only fragment is omitted. `from` is the first non-space
 * character, so a gutter mark lands on the query's first line.
 */
export function statementSpans(text) {
  const src = String(text);
  const spans = [];
  let bufStart = 0;
  let quote = null;
  let i = 0;
  while (i < src.length) {
    const ch = src[i];
    const nxt = src[i + 1] || "";
    if (quote === null && ch === "-" && nxt === "-") {
      i += 2;
      while (i < src.length && src[i] !== "\n") i += 1;
      continue;
    }
    if (quote !== null) {
      // A backslash escapes the next character, as in the parser: '\\' closes, '\'' does not.
      if (ch === "\\") i += 1;
      else if (ch === quote) quote = null;
      i += 1;
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
      i += 1;
      continue;
    }
    if (/[A-Za-z_]/.test(ch)) {
      // Names may hold "-", as in the parser, so `a--b` is one name and not a comment.
      i += 1;
      while (i < src.length && /[A-Za-z0-9_.-]/.test(src[i])) i += 1;
      continue;
    }
    if (ch === ";") {
      pushStatementSpan(src, spans, bufStart, i + 1);
      bufStart = i + 1;
      i += 1;
      continue;
    }
    i += 1;
  }
  pushStatementSpan(src, spans, bufStart, src.length);
  return spans;
}

function pushStatementSpan(src, spans, from, to) {
  const raw = src.slice(from, to);
  if (!statementHasCode(raw)) return;
  const lead = raw.length - raw.trimStart().length;
  const end = from + raw.trimEnd().length;
  spans.push({ from: from + lead, to: Math.max(from + lead, end) });
}

function statementHasCode(statement) {
  for (const line of statement.split("\n")) {
    const stripped = line.trim();
    if (stripped && !stripped.startsWith("--")) return true;
  }
  return false;
}

export function runTarget(text, head, anchor = head) {
  const src = String(text);
  const from = Math.max(0, Math.min(head, anchor, src.length));
  const to = Math.max(0, Math.min(Math.max(head, anchor), src.length));
  if (from < to && src.slice(from, to).trim()) {
    return { from, to, kind: "selection" };
  }
  const pos = Math.max(0, Math.min(head, src.length));
  for (const band of queryBands(src)) {
    if (pos >= band.from && (pos < band.to || (pos === band.to && band.to === src.length))) {
      return { from: band.from, to: band.to, kind: "query" };
    }
  }
  return null;
}

function expandQueryBands(src, bands) {
  if (!bands.length) return bands;
  const lines = src.split("\n");
  const starts = [];
  let cursor = 0;
  for (const line of lines) {
    starts.push(cursor);
    cursor += line.length + 1;
  }
  const lineIndexAt = (offset) => {
    let index = 0;
    for (let i = 0; i < starts.length; i += 1) {
      if (starts[i] <= offset) index = i;
      else break;
    }
    return index;
  };
  const isComment = (index) => lines[index].trim().startsWith("--");
  const isEmpty = (index) => lines[index].trim() === "";
  const claimed = new Array(lines.length).fill(false);
  const code = bands.map((band) => ({
    from: lineIndexAt(band.from),
    to: lineIndexAt(Math.max(band.from, band.to - 1)),
  }));
  for (const span of code) {
    for (let i = span.from; i <= span.to; i += 1) claimed[i] = true;
  }
  return bands.map((band, index) => {
    let start = code[index].from;
    let end = code[index].to;
    while (start > 0 && !claimed[start - 1] && isComment(start - 1)) {
      start -= 1;
      claimed[start] = true;
    }
    while (end + 1 < lines.length && !claimed[end + 1] && isComment(end + 1)) {
      end += 1;
      claimed[end] = true;
    }
    while (end + 1 < lines.length && !claimed[end + 1] && isEmpty(end + 1)) {
      end += 1;
      claimed[end] = true;
    }
    const to = end + 1 < lines.length ? starts[end + 1] : src.length;
    return { ...band, from: starts[start], to, lineFrom: start + 1, lineTo: end + 1 };
  });
}
