# 02 — Isolation: token-injecting `/mcp`-only reverse proxy

Addresses [`../attacks/02-shared-token-api-escalation.md`](../attacks/02-shared-token-api-escalation.md)
even on an unpatched `dqlrs` binary.

## How an external proxy neutralizes the shared token today

Attack `02` happens because (a) the agent knows the raw `dqlrs` bearer token from `.cursor/mcp.json`
and (b) the agent can send requests to `/api/*` and `--serve --bind`. An external loopback or
Unix-socket reverse proxy running as the **person** (outside the agent's sandbox/UID) breaks both
halves without changing `dqlrs`:

1. **The agent never receives the `dqlrs` token.** `.cursor/mcp.json` points at the proxy with an
   agent-only proxy token (`Bearer <proxy-secret>`) — or over a permissioned Unix socket — and the
   proxy overwrites `Authorization: Bearer <real-dqlrs-token>` when forwarding upstream to
   `127.0.0.1:8765`.
2. **Only `/mcp` is routable.** The proxy accepts **only** exact path `/mcp` (`POST`, `GET`,
   `DELETE`) and rejects `/`, `/api`, `/api/*`, and everything else with `403`.
3. **Host-side kill switch.** Stopping the proxy (or removing its socket) cuts the agent off
   immediately, with no way for the agent to call `POST /api/mcp`.

## Minimal `caddy` / `nginx` configuration (run as the person, not the agent)

For example, with `caddy` listening on `127.0.0.1:8766` (while `127.0.0.1:8765` is blocked from the
agent's UID/namespace per [`01-isolation`](01-isolation-loopback-and-mcp-proxy.md)):

```caddyfile
http://127.0.0.1:8766 {
    @mcp {
        path /mcp
        method POST GET DELETE
        header Authorization "Bearer {$AGENT_MCP_PROXY_TOKEN}"
    }
    handle @mcp {
        reverse_proxy 127.0.0.1:8765 {
            header_up Authorization "Bearer {$DQLRS_REAL_API_TOKEN}"
            header_up Host "127.0.0.1:8765"
        }
    }
    respond 403
}
```

Point `.cursor/mcp.json` / `.mcp.json` at `http://127.0.0.1:8766/mcp` with
`AGENT_MCP_PROXY_TOKEN`:

- Calling `/api/run`, `/api/mcp-access/grant`, `/api/mcp`, or `/api/file` on `:8766` returns `403`.
- Presenting `AGENT_MCP_PROXY_TOKEN` directly to `:8765` or to `dqlrs --serve --bind` fails both
  at the network filter (`01-isolation`) and at token verification (`401`).
