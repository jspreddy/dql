# 10 — User setup: one agent per `dqlrs web`, revoke between tasks

Addresses [`../attacks/10-shared-grant-pool-and-agent-label.md`](../attacks/10-shared-grant-pool-and-agent-label.md)
on the shipped binary, until `10-fix` lands.

## Run a separate server for each agent

Grants are shared by every client of one `dqlrs web`. Give each agent its own server, on its own
port and workspace folder, and configure each agent with only its server's MCP URL:

```bash
aws-vault exec <profile> -- dqlrs web --mcp --listen 127.0.0.1:8771 --dir ~/work/agent-a
```

```bash
aws-vault exec <profile> -- dqlrs web --mcp --listen 127.0.0.1:8772 --dir ~/work/agent-b
```

Note that all servers of one OS user share one token today (`03`), so this separates grants
between well-behaved agents, not against an agent that tries other ports.

## Revoke between tasks

When one agent's task ends, run `REVOKE MCP READ ALL` before another agent connects to that
server. A grant outlives the task it was made for until the server stops.

## Do not trust the `M1` / `M2` badge

The badge comes from a header the client chooses. Before granting, confirm which agent asked by
what it told you in its own window, not by the badge.

## Limits

Separate servers are a workaround for missing per-client scoping. `10-fix` is the fix.
