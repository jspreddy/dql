# 09 — User setup: count the rows, read the totals, refuse wide requests

Addresses [`../attacks/09-grant-preview-and-classifier-gaps.md`](../attacks/09-grant-preview-and-classifier-gaps.md)
on the shipped binary, until `09-fix` lands.

## Before pressing Grant

1. **Read the total, not the preview.** The panel shows 20 rows and says how many there are in
   all ("in the first 1000 of 1005 rows"). If the total is more than you have looked at, you are
   granting rows you have not seen.
2. **Deny anything over what you can inspect.** Deny requests whose total is larger than the
   preview, and ask the agent for a narrower query (`… WHERE …`, `LIMIT 20`). A legitimate task
   rarely needs a whole table.
3. **Look at the query, not just the rows.** `ORDER BY`, a scan over an index, or a sort that puts
   harmless rows first is how sensitive rows get pushed past row 20 or row 1,000.
4. **Treat binary attributes as unclassified.** The classifier skips binary values entirely. If
   the result has a binary column, assume it may hold anything and deny unless you know what it is.
5. **"No sensitive attributes or values found" is not a clearance.** It means the fixed patterns
   did not match in the scanned rows. Generic names (`payload`, `data`, `notes`) never match.

## Inspect a request yourself first

You can run the agent's query in the editor before granting, with `LIMIT` removed, and page
through it:

```sql
SCAN * FROM <table> WHERE …   -- the agent's query, as shown in the panel
```

## Limits

This depends on the person reading carefully on every request. `09-fix` makes the panel enforce it.
