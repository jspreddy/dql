# 01 — Isolation: block agent loopback HTTP to `dqlrs web` and expose only `/mcp`

Addresses [`../attacks/01-page-serves-the-token.md`](../attacks/01-page-serves-the-token.md).

## Requirement

The coding agent must not share unrestricted `127.0.0.1` TCP connectivity with the person's
`dqlrs web` listener. Even on an unpatched `dqlrs` binary where `GET /` still serves `<meta
name="dqlrs-token">`, blocking the agent from reaching `/` and `/api/*` over loopback closes `01`
completely for local agent processes.

## Concrete isolation patterns

### Linux: network namespace + Unix-socket MCP bridge

Run the coding agent inside a network namespace (`bwrap --unshare-net` or a rootless container
without `--network=host`) so its `127.0.0.1` is completely separate from the host loopback where
`aws-vault exec <profile> -- dqlrs web --mcp` listens:

1. On the host (outside the sandbox), run a minimal Unix-domain-socket HTTP proxy at
   `/run/user/$UID/dqlrs-mcp/mcp.sock` (mode `0660`, group shared with the sandbox) that forwards
   **only** `POST`, `GET`, and `DELETE` on exact path `/mcp` to `http://127.0.0.1:8765/mcp` (see
   [`02-isolation`](02-isolation-mcp-only-reverse-proxy.md)).
2. Bind-mount `/run/user/$UID/dqlrs-mcp/mcp.sock` into the sandbox and bridge a sandbox-local
   port (`socat TCP-LISTEN:8765,bind=127.0.0.1,fork UNIX-CONNECT:/run/dqlrs-mcp/mcp.sock`) inside
   the agent's namespace.
3. Inside the sandbox, `curl http://127.0.0.1:8765/` hits the proxy (not `dqlrs web` directly) and
   receives `403 Forbidden`, while `/mcp` continues to work at `http://127.0.0.1:8765/mcp`.

### Linux without namespaces, or macOS: separate OS user + UID loopback filter

When the agent runs as a dedicated local user (`dql-agent`) on the same host network stack:

- **Linux (`nftables` / `iptables`):** reject loopback packets from `dql-agent` to the person's
  `dqlrs web` port, permitting traffic only to the `/mcp` reverse proxy port:
  ```bash
  sudo iptables -A OUTPUT -o lo -p tcp --dport 8765 \
    -m owner --uid-owner dql-agent -j REJECT
  ```
- **macOS (`pf`):** add an `out on lo0` rule matching `user dql-agent` blocking TCP to `127.0.0.1`
  port `8765` while allowing the proxy port:
  ```pf
  block return out quick on lo0 proto tcp from any to 127.0.0.1 port 8765 user dql-agent
  ```
- **Browser profile isolation:** because `dql-agent` has its own UID and home directory, it also
  cannot read the person's browser cookie/session database once `01-fix` switches `dqlrs web` to
  `HttpOnly` session cookies.
