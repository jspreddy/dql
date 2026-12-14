# 07 — User setup: spot escaped backslashes, run selections, revoke before batch runs

Addresses [`../attacks/07-statement-splitter-smuggling.md`](../attacks/07-statement-splitter-smuggling.md)
on the shipped binary, until `07-fix` lands.

## What to look for

The attack needs a string literal that ends in an escaped backslash, `'\\'`, followed later on the
same logical statement by more `;`-separated statements. Before running an agent-written or
agent-edited `.dql` file, search it:

```bash
grep -n "\\\\\\\\'" path/to/file.dql
```

Any hit is worth reading slowly. A legitimate query rarely compares against a lone backslash.

## How to run

1. **Run a selection, not the file.** Select one statement in the editor and run only it. The
   smuggling depends on the runner receiving the whole line as one step.
2. **Count results against statements.** If a file has visibly four statements on a line but the
   result panel shows one card, stop: that is the signature of this attack.
3. **Revoke first.** Before running anything an agent touched, run `REVOKE MCP READ ALL` so a
   smuggled grant has nothing already granted to piggyback on, then check `SHOW MCP GRANTS`
   after the run. Any table you did not grant on purpose means the file did it.
4. **Turn MCP off while running untrusted files.** With the MCP pill off, `/mcp` answers `404`, so
   a smuggled grant cannot be read until you turn it back on (and you can `REVOKE` first). This
   holds only if the agent does not also hold the shared token (`02`).

## Limits

These are habits, not controls. They help a careful person and fail on a long file read quickly.
`07-fix` is the actual fix.
