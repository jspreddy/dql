# 07 — Fix in `dqlrs`: split with the parser, run one statement per step

Addresses [`../attacks/07-statement-splitter-smuggling.md`](../attacks/07-statement-splitter-smuggling.md).

## Status: implemented (sections 1 and 2 for the web runner)

`dql-parser/src/lib.rs` (`split_spans`), `web/shape.rs`, `web/lint.rs`, `web/search.rs`,
`web/server.rs`, and `dqlrs-web/static/` (`dql-tokens.js`, `statement-text.js`, `app.js`), with
tests in `dql-parser`, `web/shape.rs`, `web/server.rs`, and
`playwright/tests/components/statement-text.spec.js`. What shipped:

- **One splitter.** `split_spans` splits at the lexer's own `;` tokens when the text lexes, so
  a range never holds more or fewer statements than the parser sees. Text that does not lex falls
  back to a scanner with the lexer's rules: a backslash in a string escapes the next character,
  and names (which may hold `-`) are read whole. `split_statements`, lint's `statement_spans`,
  and search's `query_statements` all use it.
- **One statement per step.** `POST /api/run` refuses a script in which any piece parses to more
  than one statement, and `execute_watched` checks again before each step.
- **The browser.** `statementSpans`, `siteAt`, and `isSaveStatement` skip the character after a
  backslash inside a string, and `statementSpans` reads names whole, like the parser.
- **Not done.** `Engine::execute_one` for `--serve` and the notebook, and per-step `kinds` from
  the server (section 3): with each statement in its own step, `changesSchema` and
  `changed_tables` already see the real verb.

## Goal

Make the text the person sees as one statement, the text the runner dispatches as one step, and
the statements the engine executes the same thing. Today they differ for strings ending in `\\`.

## Proposed change

### 1. One splitter, owned by `dql-parser`

- Add `dql_parser::split_spans(input) -> Result<Vec<Span>, ParseError>` that tokenizes the script
  with the same lexer `read_quoted` uses and returns the byte range of each statement (comments
  and blank lines attached to the following statement). Strings, quoted identifiers, and escapes
  are handled exactly once, in one place.
- Replace every independent quote-and-semicolon scanner in the workspace with `split_spans`:
  - `web/shape.rs:116` (`split_statements`, used by `run_script` and `changed_tables`),
  - `web/lint.rs:1158` (`statement_spans`, whose `chars[index - 1].1 == '\\'` check at `:1185`
    has the same `'\\'` parity bug on `/api/lint` and MCP `lint_query`),
  - `web/search.rs:330` (`query_statements`, `:347`, used by `global_search`).
  On the browser side, update `siteAt` / statement range helpers in `dqlrs-web/static/app.js:4378`
  and `isSaveStatement` in `dqlrs-web/static/statement-text.js:12` to count consecutive preceding
  backslashes (odd = escaped quote, even = closing quote) and treat `/api/lint` spans as
  authoritative. Every caller (the web runner, `changed_tables`, the Run folder count, `SAVE`
  detection, `global_search`, and editor highlighting) then agrees with the engine.
- Keep the hand-written scanner only as the fallback for text that does not lex (half-typed
  statements in the editor), and never use the fallback to decide what runs.

### 2. The runner executes exactly one parsed statement per step

- In `web/server.rs` `run_script`, call `dql_parser::parse_statement` on each span (it already
  fails with `"expected exactly one statement"` when a span holds more). On that error, stop the
  run and report it; do not hand the text to `Engine::execute`.
- Give `Engine` an `execute_one(&Statement)` entry point for the web runner, `--serve`, and the
  notebook kernel, so `Engine::execute` (which loops over a whole script and returns only `last`)
  is used only by `-c`, where every result is printed.

### 3. Defence in depth in the browser

- `changesSchema` (`dqlrs-web/static/app.js:4337`) reads only the leading verb. Have the server
  return `changed_tables` and a `kinds` list per step, and refresh from that instead of guessing.

## Tests

- A golden test in `dql-parser`: for scripts with `'\\'`, `'\''`, `--` inside strings, and
  multi-line strings, `split_spans` count equals `parse_script(...).len()`.
- A server test that runs the attack's four-statement line and expects one error result, no temp
  table, and no grant (`list_granted_tables` empty).

## Feasibility and residual limits

Small and local: the lexer exists; the change removes a second quote scanner. It closes `07`
entirely. A smuggled `GRANT` is also stopped by `06-fix` (no grants in scripts), so either fix
alone blocks the grant; both are needed so the person sees every statement that runs.
