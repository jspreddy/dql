# 08 — User setup: revoke before running, re-check grants after

Addresses [`../attacks/08-granted-table-changes-after-grant.md`](../attacks/08-granted-table-changes-after-grant.md)
on the shipped binary, until `08-fix` lands.

## Habits that close the window

1. **Grant late, revoke early.** Grant a request only when the agent is about to read it, and run
   `REVOKE MCP READ ON TEMPTABLE mcp_rN` (or `REVOKE MCP READ ALL`) as soon as it has. A grant
   that is not live cannot be refilled.
2. **Revoke before running anything an agent wrote.** `SAVE` + `LOAD … INTO mcp_r1` needs no
   `GRANT` in the file; it rides a grant you already gave. `REVOKE MCP READ ALL` first.
3. **Compare row counts.** After any run, `SHOW MCP GRANTS` lists each granted table with its
   current `rows`. If a count is higher than what you saw in the grant panel, the table was
   written to after the grant: revoke it and drop it.
4. **Search for writes into `mcp_` tables.** In an agent-edited file, look for
   `LOAD … INTO mcp_`, `INSERT INTO mcp_`, `UPDATE mcp_`, and any `SAVE` followed by a `LOAD`.

```bash
grep -nE "INTO +mcp_|UPDATE +mcp_|DELETE +FROM +mcp_|SAVE .*;.*LOAD" path/to/file.dql
```

## Limits

`list_granted_tables` shows the original query even after the table changed, so the agent's view
looks normal; only the row count gives it away. These steps reduce exposure; `08-fix` removes it.
