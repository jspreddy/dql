# 06 — Fix in `dqlrs`: panel-only grants, confined `FileBase` paths, pinned revisions, and side-effect prompts

Addresses [`../attacks/06-query-file-poisoning.md`](../attacks/06-query-file-poisoning.md).

## Status: partly implemented (sections 1 and 2)

`web/server.rs`, `dql-engine/src/file_base.rs`, `dql-engine/src/engine.rs`, and the run code in
`dqlrs-web/static/app.js`, with tests in `file_base.rs`, `web/server.rs`,
`playwright/tests/mcp-grants.spec.js`, and `playwright/tests/save-load.spec.js`. What shipped,
and where it differs from the proposal below:

- **A grant asks instead of being refused.** `POST /api/run` parses every statement; if any is
  `GRANT MCP READ` (or names `GRANT MCP` but does not parse), it answers `409` with
  `confirm: "grant"` and the tables, and runs nothing. The page shows a confirm naming the tables
  ("Run and grant" or Cancel) and resends with `confirm_grants: true`. Only the browser session
  can send that, so an agent cannot confirm its own grant. Grants from the grant panel are
  unchanged. The REPL, `-c`, `--serve`, and the notebook still accept `GRANT`.
- **Confined paths in `dqlrs web`.** `FileBase::confined` refuses absolute and `~` paths, `..`
  above the workspace, any segment that starts with `.` or names a tool folder, and a path whose
  nearest existing ancestor resolves outside the workspace (a symlink out). The server uses it for
  every run and as the session's default. There is no `--allow-external-files`; the REPL and `-c`
  keep resolving any path.
- **Not done:** revision pinning (section 3), the side-effect summary and the "Edited by MCP"
  mark (section 4), and freezing granted tables (`08-fix`).

## Goal

Ensure that running an agent-created or agent-edited `.dql` file in `dqlrs web` (or the CLI/notebook)
can never silently grant MCP read access, never read or write files outside `--dir` via `SAVE`,
`LOAD`, or `CREATE LOCALTABLE`, and never swap file contents between human review and execution.

## Proposed change

### 1. Remove `GRANT MCP READ` from script execution (`dql-engine`, `web/server.rs`)

- Reject `Statement::Grant` (`dql-engine/src/engine.rs:773`) in `/api/run`, `-c`, `--serve`, and
  notebook cells with a clear error:
  `"GRANT MCP READ is only available through the MCP grant panel"`.
- Perform grants exclusively via a dedicated internal engine method (`Engine::grant_temp_table`)
  called **only** by `grant_access` (`web/server.rs:1500`) after human approval in the grant panel.
- Pair this mandatory change with freezing granted temp tables (`08-fix`): otherwise, an
  agent-written script without `GRANT` can still run `SCAN … SAVE 'stage.msgpack'; LOAD
  'stage.msgpack' INTO mcp_r1;` to copy unseen rows into an already-granted table (`08`).

### 2. Confine `FileBase::resolve` to `--dir` when a workspace is set (`dql-engine/src/file_base.rs`)

Currently `FileBase::resolve` (`file_base.rs:27-42`) returns absolute paths verbatim and joins
relative paths (`../sibling.json`) without normalizing `..` or rejecting dot-folders.

- Add `confined: bool` to `FileBase` (enabled whenever `dqlrs web` sets `--dir`):
  1. Reject absolute paths (`path.is_absolute()`) and `~` prefixes.
  2. Reject any path component equal to `..` that would escape `workspace`, and reject hidden
     dot-segments (`.cursor`, `.git`, `.dqlrs-cache`, `.dynamodb-local`) and `SKIP_DIRS`.
  3. Canonicalize existing targets (and parent directories for `SAVE` targets) and verify
     `canon.starts_with(&canonical_workspace)` so symlinks inside `--dir` cannot point outside
     `--dir` either.
- Provide an explicit CLI escape hatch (`dqlrs web --allow-external-files`) only if a person
  intentionally wants scripts to reference paths outside `--dir`.

### 3. Pin content revisions on `/api/run` and folder runs (`web/server.rs`, `dqlrs-web/static/app.js`)

- Extend `POST /api/run` (`web/server.rs:1246`) to accept an optional `expected_revision`
  (`sha256` from `files::content_revision`). When `path` and `expected_revision` are supplied,
  verify under `FILE_IO` that the on-disk file still has `expected_revision` (and matches `dql`
  when running the full file); otherwise abort with `409 Conflict` (`"File changed on disk since
  you opened Run"`).
- In `openRunDialog` / `startRunDialog` (`app.js`), capture `{ path, text, revision }` when the
  dialog opens, run that exact captured `text` (never re-fetching `/api/file` after confirmation),
  and pass `expected_revision`.

### 4. Pre-run side-effect summary and MCP provenance badge

- Parse all statements via `dql-parser` (see `07-fix`) before starting a multi-statement or folder
  run. If any statement mutates tables (`INSERT`, `UPDATE`, `DELETE`, `LOAD`, `CREATE`, `DROP`,
  `ALTER`) or writes files (`SAVE`), list the exact verbs, target tables, and `SAVE` paths in the
  confirmation modal instead of only `N files · M queries`.
- Record the SHA-256 of every `.dql` file written by `create_query_file` or `update_query_file` in
  `App` and show an `"Edited by MCP"` pill in the editor tab and Run dialog until the person edits
  or acknowledges it.
