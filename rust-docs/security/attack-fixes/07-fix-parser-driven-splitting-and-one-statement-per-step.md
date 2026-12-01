# 07 — Fix in `dqlrs`: split with the parser, run one statement per step

Addresses [`../attacks/07-statement-splitter-smuggling.md`](../attacks/07-statement-splitter-smuggling.md).

## Goal

Make the text the person sees as one statement, the text the runner dispatches as one step, and
the statements the engine executes the same thing. Today they differ for strings ending in `\\`.

## Proposed change

### 1. One splitter, owned by `dql-parser`

- Add `dql_parser::split_spans(input) -> Result<Vec<Span>, ParseError>` that tokenizes the script
  with the same lexer `read_quoted` uses and returns the byte range of each statement (comments
  and blank lines attached to the following statement). Strings, quoted identifiers, and escapes
  are handled exactly once, in one place.
- Replace `web/shape.rs:116` `split_statements` with a thin wrapper over `split_spans`. Every
  caller (the web runner, `changed_tables`, the Run folder count, the editor's statement
  highlighting via `/api/lint`) then agrees with the engine.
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
