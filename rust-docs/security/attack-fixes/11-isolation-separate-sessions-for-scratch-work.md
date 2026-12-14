# 11 — Isolation: scratch work in a session MCP cannot see

Addresses [`../attacks/11-metadata-from-virtual-tables.md`](../attacks/11-metadata-from-virtual-tables.md).

## Goal

Temp and local tables live in one `dqlrs` session's memory, and MCP on that session sees all of
them. Isolate by session: the person's exploratory work happens where no agent is attached.

## Two sessions

| Session | MCP | Use |
| --- | --- | --- |
| `aws-vault exec <profile> -- dqlrs web --listen 127.0.0.1:8765 --dir ~/work/private` | Off | The person's exploration, temp tables, local tables from sensitive files |
| `aws-vault exec agent-readonly -- dqlrs web --mcp --listen 127.0.0.1:8771 --dir ~/work/agent` | On | Only tables made to be granted |

- The agent's MCP config points only at the second server.
- With the agent sandboxed (`03-isolation`), it cannot reach port 8765 or read
  `~/work/private`, so neither the temp tables nor the files behind local tables are in its view.
- When something from private work should be shared, the person recreates it in the agent session
  deliberately.

## Limits

Two windows instead of one. Without network isolation, an agent can still try the first port; with
the shared token (`03`) it could call it, which `01-fix`/`02-fix` close.
