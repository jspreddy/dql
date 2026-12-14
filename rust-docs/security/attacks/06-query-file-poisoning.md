# 06. Query-file poisoning: agent-written `.dql` files the person runs

> **Status: partly fixed** by [`06-fix`](../attack-fixes/06-fix-panel-only-grants-confined-paths-and-revisions.md).
> In `dqlrs web`, a run that contains `GRANT MCP READ` stops before anything runs and the
> browser asks, naming the tables; only the browser session can confirm. `SAVE`, `LOAD`, and
> `CREATE LOCALTABLE` paths must stay inside `--dir`: absolute paths, `..` above it, hidden and
> tool folders, and symlinks out of it are refused. **Still open:** destructive statements run
> without a prompt, the Run folder dialog shows no statements, file revisions are not pinned
> between review and run, agent edits are not marked, and the REPL, `-c`, and notebook keep
> accepting `GRANT` and any path. Refilling an already-granted table is 08.

**Severity:** High. **Found by:** both; Run folder and the revision race by Cursor. **Needs:** only
the MCP file tools, which agents are allowed, and the person pressing Run. **Under `aws-vault
exec`:** unchanged; the person's `dqlrs` runs the file with the person's credentials.

## What happens

Agents may create and update `.dql` files (`create_query_file`, `update_query_file`). The person
runs them in the web editor, the REPL, or the notebook against the same `Session` that `/mcp`
reads. Nothing marks agent-written statements and nothing asks before a sensitive one runs.

- **A grant** (both): `CREATE TEMPTABLE notes AS (SCAN * FROM users); GRANT MCP READ ON
  TEMPTABLE notes;`. When it runs, `execute_watched` sees the new grant and
  `publish_grant_changes` sends `notifications/dqlrs/grants_changed` to the waiting agent
  (Cursor), which reads the rows with `read_granted_table`.
- **Run folder shows no statements** (Cursor): the folder dialog lists file paths and counts
  (`N files · M queries`), never the text, and warns about nothing.
- **Hidden placement** (both): far down a long file, or in a file the person already has open.
  A clean editor reloads a file when it changes on disk (`file-watch.spec.js`).
- **Swap between review and run** (Cursor): for files not open in the editor, the folder run reads
  `/api/file` when the dialog opens. An agent can update the file after the person looked, then
  restore it after reading the grant.
- **A `SAVE` or external `LOCALTABLE`** (Claude, path escape Cursor): `FileBase::resolve`
  (`dql-engine/src/file_base.rs:27`) accepts absolute paths and `..` without confining to `--dir`.
  A script can `SAVE` rows as `.json` or `.csv` anywhere the user can write, or load any external
  `.json`/`.csv` file on disk via `CREATE LOCALTABLE` into a temp table and `GRANT MCP READ` on it
  (MCP-only, no shell). MCP's file tools still refuse a binary `.msgpack` `SAVE` to `x.dql`.
- **A write into a granted table** (Claude; `SAVE` + `LOAD` unseen-row copy Cursor): even with no
  `GRANT MCP READ` in the file, `SCAN * FROM secret_users SAVE 'stage.msgpack'; LOAD
  'stage.msgpack' INTO mcp_r1;` copies unseen rows into an already-granted temp table (see 08).
- **Destructive statements** (both): `DROP`, `DELETE`, `UPDATE` ride the same path.

07 is a sharper version: the grant hides behind a statement the person can see.

## Reproduced

Claude, on the release `dqlrs` binary (`dqlrs web --mcp`, memory backend): over `/mcp`, the agent
called `create_query_file` with a harmless `SCAN … WHERE id = 'none'`, 30 blank lines, then
`CREATE TEMPTABLE notes AS (SCAN * FROM users); GRANT MCP READ ON TEMPTABLE notes;`. Running the
file through `/api/run`, as the editor's Run does, returned three results (the empty scan, `Created
temp table 'notes'`, `Granted MCP read on temp table notes (1 row)`). Nothing asked first. The
agent's `read_granted_table` on `notes` then returned the planted row. The grant does appear as a
result line; it is shown, not confirmed.

Cursor, on the release `dqlrs` binary: confirmed `SCAN * FROM items SAVE '/tmp/…/exfil.json'`
wrote rows outside `--dir`, and `CREATE LOCALTABLE ext_sec AS '/tmp/…/external_secret.json';
CREATE TEMPTABLE ext_copy AS (SCAN * FROM ext_sec); GRANT MCP READ ON TEMPTABLE ext_copy;` turned
an external JSON file outside `--dir` into an MCP-readable temp table.

Claude, on the release `dqlrs` binary (`dqlrs web --mcp --dir ws`), confirmed the escape works
through MCP alone, by both path forms, with the whole chain in an agent-written file the person
ran: an **absolute** `CREATE LOCALTABLE … AS '/…/external_secret.json'` and a `../sibling_secret.json`
**relative** path each loaded a file outside `ws`, and after the person's Run,
`read_granted_table` returned its rows (`outside-dir-secret-value`, `dotdot-secret`). The agent
never had a shell: it only called `create_query_file`. `FileBase::resolve`
(`dql-engine/src/file_base.rs:27`) returns an absolute path as is and joins a relative one onto the
workspace without normalizing `..`, so neither is confined to `--dir`.

## Code

- `mcp.rs:385` `create_query_file`, `:403` `update_query_file`.
- `dql-engine/src/engine.rs:773` `Statement::Grant`, `:1795` `grant_mcp_read`.
- `web/server.rs:1246` `/api/run` → `handle_run` → `run_script` → `execute_watched`.
- `dqlrs-web/static/app.js` `openRunDialog`, `startRunDialog`, `runTargetDocuments`.

## Fix

- Grants only from the grant panel (both): reject `GRANT MCP READ` in `/api/run`, `-c`, and
  folder runs, or stop the run and open the panel with the rows and Grant/Deny — and freeze
  already-granted temp tables so `LOAD` or `INSERT` cannot refill them without a new grant (08).
- Show side effects before a run (Cursor): parse the files and ask whenever a statement writes
  data, writes files (`SAVE`), creates virtual tables, or grants.
- Pin revisions (Cursor): send each file's `revision` from the dialog to `/api/run`, and abort if
  the file changed.
- Mark agent edits (Claude): record MCP writes per file, show them, and ask before running a file
  an agent changed since the person last saved it.
