# 10 — Isolation: one identity and one MCP endpoint per agent

Addresses [`../attacks/10-shared-grant-pool-and-agent-label.md`](../attacks/10-shared-grant-pool-and-agent-label.md).

## Goal

Make it impossible for agent B to reach agent A's MCP endpoint at all, so the shared grant pool
inside one server has only one client.

## Layout

- Run each agent as its own OS user or in its own sandbox (see
  [`03-isolation`](03-isolation-separate-uid-and-keyring-bus.md)).
- Run one `dqlrs web --mcp` per agent, and expose each to its agent through a Unix socket in a
  directory only that agent's user can open, using the MCP-only proxy from
  [`02-isolation`](02-isolation-mcp-only-reverse-proxy.md):

```text
/run/dqlrs/agent-a/mcp.sock   owner agent-a, mode 0600  -> proxy -> 127.0.0.1:8771/mcp
/run/dqlrs/agent-b/mcp.sock   owner agent-b, mode 0600  -> proxy -> 127.0.0.1:8772/mcp
```

- Block the agents from loopback TCP to `dqlrs` ports (a per-user firewall rule, or a sandbox with
  no network namespace access to the host's loopback), so B cannot connect to 8771 directly.

## Limits

This turns "grants shared by every client" into "grants shared by one client", which is what
`10-fix` achieves inside one server. It costs one `dqlrs web` per agent.
