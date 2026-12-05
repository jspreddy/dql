# 11 — User setup: plain scratch names, drop temp tables when done, keep sensitive files out

Addresses [`../attacks/11-metadata-from-virtual-tables.md`](../attacks/11-metadata-from-virtual-tables.md)
on the shipped binary, until `11-fix` lands.

## What an MCP client sees today

Every temp and local table's name, and every attribute name present in its rows, through
`list_tables` and `describe_tables`, with no grant.

## Habits

1. **Name temp tables plainly.** `t1`, `scratch`, not `late_orders_for_acme` or
   `patients_with_hiv`. The name is shared.
2. **Do not pivot values into columns** in temp tables while an agent is connected. A query that
   turns values into attribute names (`email_jane_doe`, `ssn_123…`) leaks those values as metadata.
3. **Drop temp tables when done.** `DROP TEMPTABLE <name>` when you finish; the list is only what
   exists.
4. **Keep sensitive local files out of `LOCALTABLE` while MCP is on.** A local table's CSV headers
   are visible to MCP. Load sensitive files only in a session with MCP off.
5. **Turn MCP off for sensitive scratch work**, then turn it back on after dropping the tables.

## Limits

These rely on naming discipline. `11-fix` removes the leak.
