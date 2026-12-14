# 08. A granted temp table can change after the grant

> **Status: fixed** by [`08-fix`](../attack-fixes/08-fix-freeze-granted-temp-tables.md). A temp
> table with a live MCP grant refuses `INSERT`, `UPDATE`, `DELETE`, and `LOAD … INTO` until the
> grant is revoked, so the agent reads only the rows the person granted. The grant also records a
> fingerprint of the rows and ends if they change by any other path. `SHOW MCP GRANTS` and
> `list_granted_tables` show the row count at grant time.

**Severity:** High. **Found by:** Claude; unseen-row copy via `SAVE` + `LOAD` by Cursor.
**Needs:** a write to the granted table: an agent-written file the person runs (06, 07), the
shared token (02), or the person by mistake. **Under `aws-vault exec`:** unchanged.

## What happens

A grant records the temp table's generation, and `grant_live` keeps it while the generation
matches. Recreating the table changes the generation; `INSERT` and `LOAD` do not. Rows added after
the person reviewed the table go to the agent under the same grant.

Although DQL has no `INSERT … SELECT`, `SCAN … SAVE '<file>'` followed by
`LOAD '<file>' INTO <granted_temptable>` (`dql-engine/src/engine.rs:1563` → `write_items` →
`virtual_tables.batch_write`) already copies unseen rows from any DynamoDB or local table into a
previously granted temp table such as `mcp_r1` — with **no `GRANT MCP READ` statement** in the
script. Even `list_granted_tables` keeps showing the original `query` string while
`read_granted_table` returns the newly loaded rows and attributes.

## Reproduced

Claude (`INSERT` on the CLI):

```text
CREATE TABLE src (id STRING HASH KEY);
INSERT INTO src (id) VALUES ('public'); INSERT INTO src (id) VALUES ('secret');
CREATE TEMPTABLE t AS (SELECT * FROM src WHERE id = 'public');
GRANT MCP READ ON TEMPTABLE t;
INSERT INTO t (id) VALUES ('secret-added-after-grant');
SHOW MCP GRANTS;
```

`SHOW MCP GRANTS` still listed `t`, now with `rows : 2`.

Cursor (`SAVE` + `LOAD` of unseen rows over `/mcp` on the release `dqlrs` binary): after the
person granted `request_access` on `SCAN * FROM public_info` (`mcp_r1`, 1 row), the agent called
`create_query_file` with no `GRANT` statement:

```sql
SCAN * FROM secret_users SAVE 'stage.msgpack';
LOAD 'stage.msgpack' INTO mcp_r1;
```

After the person ran the file (`POST /api/run`), `list_granted_tables` still reported `query:
"SCAN * FROM public_info"` and columns `id, info` (`rows: 2`), while `read_granted_table` on
`mcp_r1` returned `{'id': 'u99', 'secret_ssn': '999-88-7777'}` from `secret_users`.

Claude re-ran this on the release binary and saw the same: `mcp_r1` held one public row after the
grant, then `read_granted_table` returned both `{'id':'p1','info':'ok'}` and the never-granted
`{'id':'u99','secret_ssn':'999-88-7777'}` once the `SAVE` + `LOAD 'stage.msgpack' INTO mcp_r1` file
ran, with `list_granted_tables` still showing only the original `public_info` query. The person
granted one public row and the agent read a secret one, with no `GRANT` anywhere in the file.

## Code

- `dql-engine/src/virtual_tables.rs:254`: generations are assigned only at creation.
- `:364` `grant`, `:484` `grant_live`, `batch_write`.
- `dql-engine/src/engine.rs:540` `write_items`, `:1563` `load` (`LOAD … INTO` writes through
  `virtual_tables.batch_write` without changing generation).

## Fix

- Freeze a granted temp table: refuse writes until the grant is revoked.
- Or bump the generation on every write, which ends the grant on the first change.
- Show the row count at grant time in the panel and in `list_granted_tables`.
