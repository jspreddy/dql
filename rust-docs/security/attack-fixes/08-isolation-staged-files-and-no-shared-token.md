# 08 — Isolation: keep the agent away from the write paths into a granted table

Addresses [`../attacks/08-granted-table-changes-after-grant.md`](../attacks/08-granted-table-changes-after-grant.md).

## Goal

Granted tables live in the `dqlrs web` process's memory, so isolation cannot protect them
directly. It can remove the three ways an agent gets a write into one:

| Write path | Isolation that removes it |
| --- | --- |
| Agent-written `.dql` the person runs (`06`, `07`) | Staged `agent-drafts/` folder, promotion by review ([`06-isolation`](06-isolation-staged-agent-query-folder.md)) |
| `/api/run` with the shared token (`02`) | MCP-only proxy so the agent never holds a token valid on `/api/*` ([`02-isolation`](02-isolation-mcp-only-reverse-proxy.md)) |
| A staging file the agent pre-writes for `LOAD` | Agent cannot write anywhere `dqlrs` reads `LOAD` paths from (below) |

## Keep `LOAD` sources out of the agent's reach

The `SAVE` + `LOAD` copy uses a file on disk (`stage.msgpack`). An agent that can write files can
also pre-stage a file of its own choosing and get a `LOAD … INTO mcp_r1` into an agent-written
script, putting arbitrary rows the person never saw into a granted table.

- Run the agent with the workspace mounted read-only except `agent-drafts/`
  (`bwrap --ro-bind "$WS" "$WS" --bind "$WS/agent-drafts" "$WS/agent-drafts"`).
- With `06-fix`'s confined `FileBase`, `SAVE` and `LOAD` resolve only inside `--dir`; run
  `dqlrs web` with `--dir` pointing at `trusted/`, so nothing in `agent-drafts/` is reachable by a
  `LOAD` path.

## Limits

With all three paths closed, only the person can write to a granted table. `08-fix` is still
needed so that a mistake by the person cannot widen a grant either.
