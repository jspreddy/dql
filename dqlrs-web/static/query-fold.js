// Fold a query that spans more than one line.
//
// The fold gutter stays quiet until the pointer is over the gutter. Then each
// multiline query shows a chevron on its first line and a guide from that line
// to its last. A folded query keeps the chevron, so it can be opened again.
import {
  codeFolding,
  foldEffect,
  foldKeymap,
  foldService,
  foldState,
  foldedRanges,
  unfoldEffect,
} from "@codemirror/language";
import { RangeSet, RangeSetBuilder, StateField } from "@codemirror/state";
import { EditorView, GutterMarker, ViewPlugin, gutter, keymap } from "@codemirror/view";
import { statementSpans } from "./dql-tokens.js";

/**
 * Fold ranges for the multiline queries in `text`.
 * `lineFrom` and `lineTo` are 1-based and cover the statement itself, not the
 * blank line after it. `from` is the end of the first line and `to` is the end
 * of the last, so folding hides every line after the first.
 */
export function queryFolds(text) {
  const src = String(text);
  const starts = lineStarts(src);
  const folds = [];
  for (const span of statementSpans(src)) {
    const start = lineAt(src, starts, span.from);
    const end = lineAt(src, starts, Math.max(span.from, span.to - 1));
    if (end.number <= start.number) continue;
    folds.push({ lineFrom: start.number, lineTo: end.number, from: start.to, to: end.to });
  }
  return folds;
}

// One pass over the text, so each lookup is a binary search: this runs on every keystroke, and
// counting from the top for each query made large files slow.
function lineStarts(src) {
  const starts = [0];
  for (let i = src.indexOf("\n"); i >= 0; i = src.indexOf("\n", i + 1)) starts.push(i + 1);
  return starts;
}

function lineAt(src, starts, offset) {
  const at = Math.max(0, Math.min(offset, src.length));
  let low = 0;
  let high = starts.length - 1;
  while (low < high) {
    const mid = (low + high + 1) >> 1;
    if (starts[mid] <= at) low = mid;
    else high = mid - 1;
  }
  const from = starts[low];
  const to = low + 1 < starts.length ? starts[low + 1] - 1 : src.length;
  return { number: low + 1, from, to };
}

const queryFoldField = StateField.define({
  create(state) {
    return queryFolds(state.doc.toString());
  },
  update(folds, transaction) {
    return transaction.docChanged ? queryFolds(transaction.state.doc.toString()) : folds;
  },
});

function foldAtLine(state, lineStart, lineEnd) {
  const folds = state.field(queryFoldField, false);
  if (!folds) return null;
  const line = state.doc.lineAt(lineStart);
  const fold = folds.find((item) => item.lineFrom === line.number);
  if (!fold || fold.from > lineEnd || fold.to <= lineEnd) return null;
  return { from: fold.from, to: fold.to };
}

function foldCovering(state, from, to) {
  let found = null;
  foldedRanges(state).between(from, to, (start, end) => {
    if (!found || found.from > start) found = { from: start, to: end };
  });
  return found;
}

function regionAt(state, lineNumber) {
  const folds = state.field(queryFoldField, false) || [];
  return folds.find((item) => lineNumber >= item.lineFrom && lineNumber <= item.lineTo) || null;
}

class QueryFoldMarker extends GutterMarker {
  constructor(kind, folded) {
    super();
    this.kind = kind;
    this.folded = folded;
  }

  eq(other) {
    return other instanceof QueryFoldMarker && other.kind === this.kind && other.folded === this.folded;
  }

  toDOM() {
    const mark = document.createElement("span");
    mark.className = "cm-query-fold";
    mark.dataset.fold = this.folded ? "closed" : this.kind;
    if (this.kind === "start") mark.append(foldButton(this.folded));
    if (!this.folded) mark.append(foldGuide(this.kind));
    return mark;
  }
}

const onMac = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform || "");
// foldKeymap's keys: fold and unfold the query at the cursor.
const foldKeys = onMac ? "⌘⌥[" : "Ctrl+Shift+[";
const unfoldKeys = onMac ? "⌘⌥]" : "Ctrl+Shift+]";

function foldButton(folded) {
  const button = document.createElement("button");
  button.type = "button";
  button.className = "cm-fold-icon" + (folded ? " cm-fold-icon-closed" : "");
  button.dataset.testid = "query-fold";
  // Out of the Tab order: an open query's chevron is invisible until the gutter is hovered, and
  // the keyboard folds and unfolds with the keys the tip names.
  button.tabIndex = -1;
  button.dataset.tip = folded ? `Unfold query (${unfoldKeys})` : `Fold query (${foldKeys})`;
  button.dataset.tipDelay = "medium";
  button.setAttribute("aria-label", folded ? "Unfold query" : "Fold query");
  button.setAttribute("aria-expanded", folded ? "false" : "true");
  button.append(chevron(folded ? "right" : "down"));
  return button;
}

function foldGuide(kind) {
  const guide = document.createElement("span");
  guide.className = "cm-fold-guide";
  guide.dataset.testid = "query-fold-guide";
  guide.dataset.fold = kind;
  guide.setAttribute("aria-hidden", "true");
  if (kind === "end") {
    const elbow = document.createElement("span");
    elbow.className = "cm-fold-elbow";
    guide.append(elbow);
  }
  return guide;
}

function chevron(direction) {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("viewBox", "0 0 12 12");
  svg.setAttribute("width", "12");
  svg.setAttribute("height", "12");
  svg.setAttribute("aria-hidden", "true");
  const path = document.createElementNS("http://www.w3.org/2000/svg", "path");
  path.setAttribute("fill", "none");
  path.setAttribute("stroke", "currentColor");
  path.setAttribute("stroke-width", "1.5");
  path.setAttribute("stroke-linecap", "round");
  path.setAttribute("stroke-linejoin", "round");
  path.setAttribute("d", direction === "right" ? "M4.5 2.5 8 6 4.5 9.5" : "M2.5 4.5 6 8 9.5 4.5");
  svg.append(path);
  return svg;
}

class FoldSpacer extends GutterMarker {
  toDOM() {
    const span = document.createElement("span");
    span.className = "cm-query-fold-spacer";
    return span;
  }
}

const foldSpacer = new FoldSpacer();

function buildFoldMarkers(view) {
  const folds = view.state.field(queryFoldField);
  const { from, to } = view.viewport;
  const builder = new RangeSetBuilder();
  for (const fold of folds) {
    const start = view.state.doc.line(fold.lineFrom);
    const folded = Boolean(foldCovering(view.state, start.from, start.to));
    if (start.from >= from && start.from <= to) {
      builder.add(start.from, start.from, new QueryFoldMarker("start", folded));
    }
    if (folded) continue;
    for (let number = fold.lineFrom + 1; number <= fold.lineTo; number += 1) {
      const line = view.state.doc.line(number);
      if (line.from < from || line.from > to) continue;
      const kind = number === fold.lineTo ? "end" : "mid";
      builder.add(line.from, line.from, new QueryFoldMarker(kind, false));
    }
  }
  return builder.finish();
}

const foldMarkers = ViewPlugin.fromClass(
  class {
    constructor(view) {
      this.markers = buildFoldMarkers(view);
    }

    update(update) {
      if (
        update.docChanged ||
        update.viewportChanged ||
        update.startState.field(queryFoldField) !== update.state.field(queryFoldField) ||
        update.startState.field(foldState, false) !== update.state.field(foldState, false)
      ) {
        this.markers = buildFoldMarkers(update.view);
      }
    }
  },
);

function toggleQueryFold(view, block) {
  const line = view.state.doc.lineAt(block.from);
  const region = regionAt(view.state, line.number);
  if (!region) return false;
  // A guide line is not a control. Swallow the click so it does not move the cursor.
  if (region.lineFrom !== line.number) return true;
  const folded = foldCovering(view.state, line.from, line.to);
  const effect = folded ? unfoldEffect.of(folded) : foldEffect.of({ from: region.from, to: region.to });
  view.dispatch({ effects: effect });
  return true;
}

// The keys fold or open the query holding the cursor, from any of its lines. CodeMirror's own
// foldCode only looks at the cursor's line, which works only on a query's first line here.
function foldQueryAtCursor(view, fold) {
  const line = view.state.doc.lineAt(view.state.selection.main.head);
  const region = regionAt(view.state, line.number);
  if (!region) return false;
  const folded = foldCovering(view.state, region.from, region.to);
  if (fold && !folded) view.dispatch({ effects: foldEffect.of({ from: region.from, to: region.to }) });
  if (!fold && folded) view.dispatch({ effects: unfoldEffect.of(folded) });
  return true;
}

const queryFoldKeymap = [
  { key: "Ctrl-Shift-[", mac: "Cmd-Alt-[", run: (view) => foldQueryAtCursor(view, true) },
  { key: "Ctrl-Shift-]", mac: "Cmd-Alt-]", run: (view) => foldQueryAtCursor(view, false) },
];

const queryFoldGutter = gutter({
  class: "cm-query-fold-gutter",
  markers(view) {
    return view.plugin(foldMarkers)?.markers ?? RangeSet.empty;
  },
  initialSpacer: () => foldSpacer,
  domEventHandlers: {
    mousedown(view, line) {
      return regionAt(view.state, view.state.doc.lineAt(line.from).number) !== null;
    },
    click(view, line) {
      return toggleQueryFold(view, line);
    },
  },
});

const queryFoldTheme = EditorView.theme({
  // Two classes, so this beats the fold package's base theme.
  ".cm-foldPlaceholder.cm-foldPlaceholder": {
    backgroundColor: "var(--raised)",
    border: "1px solid var(--line)",
    color: "var(--muted)",
    borderRadius: "2px",
    margin: "0 2px",
    padding: "0 4px",
    cursor: "pointer",
  },
  ".cm-query-fold-gutter": {
    width: "14px",
    color: "var(--muted)",
  },
  ".cm-query-fold-gutter .cm-gutterElement": {
    position: "relative",
    padding: "0",
  },
  ".cm-query-fold": {
    position: "absolute",
    top: "0",
    right: "0",
    bottom: "0",
    left: "0",
  },
  ".cm-query-fold-spacer": {
    display: "inline-block",
    width: "14px",
  },
  ".cm-fold-icon": {
    position: "absolute",
    zIndex: "1",
    left: "0",
    top: "50%",
    transform: "translateY(-50%)",
    width: "14px",
    height: "14px",
    padding: "0",
    border: "none",
    background: "transparent",
    color: "var(--muted)",
    display: "grid",
    placeItems: "center",
    cursor: "pointer",
    opacity: "0",
  },
  ".cm-fold-icon-closed": {
    opacity: "1",
  },
  ".cm-gutters:hover .cm-fold-icon": {
    opacity: "1",
  },
  ".cm-fold-icon:hover": {
    color: "var(--text)",
  },
  ".cm-fold-guide": {
    position: "absolute",
    left: "6px",
    width: "1px",
    background: "var(--muted)",
    opacity: "0",
    pointerEvents: "none",
  },
  ".cm-gutters:hover .cm-fold-guide": {
    opacity: "1",
  },
  ".cm-fold-guide[data-fold=start]": {
    top: "calc(50% + 6px)",
    bottom: "-1px",
  },
  ".cm-fold-guide[data-fold=mid]": {
    top: "-1px",
    bottom: "-1px",
  },
  ".cm-fold-guide[data-fold=end]": {
    top: "-1px",
    height: "calc(50% + 1px)",
  },
  ".cm-fold-elbow": {
    position: "absolute",
    left: "0",
    bottom: "0",
    width: "6px",
    height: "1px",
    background: "var(--muted)",
  },
});

/** Fold multiline queries, and show the chevron and guide when the gutter is hovered. */
export function queryFolding() {
  return [
    queryFoldField,
    foldService.of(foldAtLine),
    codeFolding(),
    queryFoldTheme,
    foldMarkers,
    queryFoldGutter,
    keymap.of([...queryFoldKeymap, ...foldKeymap]),
  ];
}
