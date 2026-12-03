# 11 — Fix in `dqlrs`: hide ungranted temp tables and row-derived columns from MCP

Addresses [`../attacks/11-metadata-from-virtual-tables.md`](../attacks/11-metadata-from-virtual-tables.md).

## Goal

MCP metadata tools report what a DynamoDB `DescribeTable` would: names, keys, and indexes. They
never report attribute names inferred by reading rows the person has not granted.

## Status: partly implemented (sections 1 and 2 for list and describe)

`mcp.rs` (`list_tables`, `describe_one`), with a test in `mcp.rs`. What shipped:

- `list_tables` drops temp tables with no live grant, and keeps only key attributes for local
  tables.
- `describe_tables` answers `"table <name> not found"` for an ungranted temp table, the same as
  for a missing one. For a local table it returns the keys and indexes, `attributes` with only
  the keys, and `"schema": "not shown for local tables"`.
- **Not done.** The lint and search filters, serving local describes without `reload_local`,
  and the `--mcp-describe-local-columns` flag. A table granted for another client's request
  (`10-fix`) is still listed as granted, though only its owner can read it.

## Proposed change

### 1. Filter ungranted temp tables out of MCP listings, describes, and lint (`mcp.rs:172`, `:215`, `:222`, `web/lint.rs`)

- In `list_tables` and `describe_tables` on `/mcp`, drop `TableKind::Temp` tables that have no
  live grant for this client (`10-fix`). They are the person's scratch work.
- `describe_tables` on such a name answers `"table … not found"`, the same as a table that does
  not exist, so the agent cannot probe for names.
- Pass an MCP visibility filter into `web/lint.rs` (`lint_query` and `lint_query_file` on `/mcp`)
  so ungranted `TableKind::Temp` tables are also invisible to `cached_definition` (`:576`, `:600`),
  `virtual_schema_line` (`:671`, `:1012`), and `virtual_table_names` (`:906`, which otherwise
  suggests `"Did you mean '<scratch>'?"` on near-miss table names), and row-derived columns of
  `TableKind::Local` tables are excluded from `:671` and `:1012`.
- Granted temp tables keep their full description and lint column checks: the person chose to
  share them.

### 2. Keys only for local tables

- For `TableKind::Local` tables, `describe_tables` on `/mcp` returns the name, hash and range key,
  and indexes, and leaves `attributes` empty, with `"attributes": "not shown for local tables"`.
- Do not call `reload_local` from an MCP describe; serve the cached schema line, so an MCP call
  never reads the file on disk.

### 3. A setting for people who want more

- `dqlrs web --mcp-describe-local-columns` turns local-table column names back on, for
  workspaces where CSV headers are known to be safe to share.

## Tests

- MCP test: an ungranted `CREATE TEMPTABLE scratch AS (…)` is absent from `list_tables` and
  `describe_tables` reports not found; after `GRANT`, it appears with columns.
- MCP test: a local table's describe has keys and no attribute list, and does not touch the file.

## Feasibility and residual limits

Filtering at the two MCP tool handlers; the web UI keeps full metadata for the person. It closes
`11` as defined (row-derived names). DynamoDB key names and index names are still visible, by
design.
