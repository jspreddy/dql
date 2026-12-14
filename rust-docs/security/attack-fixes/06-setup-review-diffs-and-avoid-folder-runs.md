# 06 — User setup: inspect full `.dql` diffs, avoid blind folder runs, and revoke stale grants

Addresses [`../attacks/06-query-file-poisoning.md`](../attacks/06-query-file-poisoning.md) on the
shipped `dqlrs` binary before `06-fix` and `08-fix` land.

## Safe operating checklist when MCP file tools are enabled

### 1. Never use **Run folder** in a workspace an agent can edit

The **Run folder** dialog (`N files · M queries`) hides statement text and allows an agent to
modify un-opened `.dql` files right before execution. Run statements individually from the editor
instead.

### 2. Inspect the entire file (including horizontal scroll and bottom lines) before pressing Run

Before running any `.dql` file an agent created or updated:

1. Check `git diff` (or read to the bottom and right edge of the file) for:
   - `GRANT MCP READ`
   - `SAVE` (especially `SAVE '/…'` or `SAVE '../…'`)
   - `CREATE LOCALTABLE` pointing at paths outside the workspace (`/…` or `../…`)
   - `LOAD … INTO <temptable>` or `INSERT INTO <temptable>` targeting an existing `mcp_r*` table
   - `\\' ` (escaped backslashes right before quotes on long lines; see `07`)
   - Destructive DDL/DML (`DROP`, `DELETE`, `UPDATE`, `ALTER`)
2. Prefer highlighting a single `SELECT` / `SCAN` statement in the editor and running only the
   selection rather than running the whole file.

### 3. Clear grants before running untrusted `.dql` scripts

Because an agent-authored script can refill an already-granted `mcp_r1` table via `SAVE` + `LOAD`
without any `GRANT` keyword (`08`), revoke live grants before running batch or ETL scripts:

```sql
REVOKE MCP READ ALL;
```

Or flip the MCP pill **Off** (keeping in mind `02` if the agent holds the shared HTTP token).
