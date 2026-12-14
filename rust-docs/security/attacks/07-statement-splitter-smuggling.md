# 07. Statement smuggling through the statement splitter

> **Status: fixed in `dqlrs web`** by [`07-fix`](../attack-fixes/07-fix-parser-driven-splitting-and-one-statement-per-step.md).
> The web runner, lint, search, and access requests split scripts with `dql_parser::split_spans`,
> so a string that ends in `\\` closes where the parser closes it, and each statement is its own
> step with its own result card. A step that still parses to more than one statement is refused
> before anything runs. The browser's statement ranges and `SAVE` check read escapes the same way.
> The smuggled `GRANT` also asks first (06). **Still open:** `--serve` and the notebook kernel
> pass their text to `Engine::execute`, which runs every statement in it.

**Severity:** High. **Found by:** Cursor. **Needs:** only the MCP file tools, and the person
running the file. **Under `aws-vault exec`:** unchanged.

## What happens

The web runner splits a script with `split_statements` (`web/shape.rs`) and runs each piece. The
splitter and the parser disagree about strings that end in an escaped backslash:

- `split_statements` ends a quote only when the previous character is not `\`:
  `if ch == open && chars.get(i.wrapping_sub(1)).copied() != Some('\\')`. For `'\\'` the previous
  character is `\`, so it thinks the quote is still open and keeps going past semicolons.
- `dql-parser` (`read_quoted`) reads `\\` as one backslash and closes the string at the next `'`.

So a line that the splitter treats as one statement can hold several. `Engine::execute` runs every
parsed statement in the piece and returns only the last result. An agent writes:

1. `SELECT … WHERE attr != '\\'`
2. `CREATE TEMPTABLE … AS (SCAN * FROM …)`
3. `GRANT MCP READ ON TEMPTABLE …`
4. a closing `SELECT … WHERE attr != '\''` whose rows the person sees.

The person sees one result card with the harmless rows. Because the unsplit text starts with
`SELECT` and parses as multiple statements, neither the server's `changed_tables`
(`web/shape.rs`) nor the browser's `changesSchema(result.statement)` (`dqlrs-web/static/app.js:4871`)
refreshes the table list. `execute_watched` still sees the grant and pushes
`notifications/dqlrs/grants_changed` to the agent.

## Code

- `web/shape.rs` `split_statements` (the check above).
- `dql-parser/src/lib.rs` `read_quoted`.
- `dql-engine/src/engine.rs` `Engine::execute`: loops over all statements, returns `last`.
- `web/server.rs` `run_script`, `changed_tables`, `execute_watched`.
- `dqlrs-web/static/app.js:4871` `changesSchema`: inspects only the leading verb of
  `result.statement`.

## Reproduced

Cursor, on the standalone `dqlrs` binary (`dqlrs web --mcp`): `create_query_file` wrote a single
line containing the four-statement `SELECT … != '\\'; CREATE TEMPTABLE smuggled_loot …; GRANT MCP
READ ON TEMPTABLE smuggled_loot; SELECT … != '\'';` sequence, and `POST /api/run` ran it as the
human Run action. The stream emitted one `statement` event and one `result` card whose `statement`
began with `SELECT` and whose `items` held only the benign row; `read_granted_table` on `/mcp`
immediately returned the unshown row from `smuggled_loot`.

## Fix

- Split with `dql-parser` spans instead of a second quote scanner.
- Run at most one parsed statement per step (`parse_statement`), and refuse a piece that parses to
  more than one.
- Remove grants from scripts (06).
