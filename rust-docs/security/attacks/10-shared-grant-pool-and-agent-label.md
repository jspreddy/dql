# 10. Grants are shared by every MCP client, and the `Mcp-Session-Id` badge is unverified

> **Status: partly fixed** by [`10-fix`](../attack-fixes/10-fix-per-client-tokens-and-bound-grants.md).
> `/mcp` accepts only `Mcp-Session-Id` values the server issued, and answers 404 to any other
> (clients then initialize again). A `request_access` request and the table granted for it
> belong to the session that asked: another client gets `unknown request`, does not see the
> table in `list_granted_tables`, and cannot read it. **Still open:** clients that send no session
> id share one identity; tables granted with `GRANT MCP READ` in a script are readable by every
> client; all clients still share one token.

**Severity:** Medium. **Found by:** Cursor. **Needs:** a second MCP client on the same server.
**Under `aws-vault exec`:** unchanged.

## What happens

- **One pool of grants.** `App` holds one `Session` and one `access::Store` for every `/mcp`
  caller. `list_granted_tables`, `read_granted_table`, and `request_access` with
  `request: "r1"` are not tied to the MCP session or agent that asked. A second agent lists the
  grants and reads data the person granted for a different task, or polls `r1`, `r2`, … to watch
  requests.
- **Unverified `Mcp-Session-Id` badge.** The grant panel shows a presence badge (`M1`, `M2`, …)
  derived from `mcp_client_id(request)` (`web/server.rs:994`), which accepts any `8..=64`-character
  `[A-Za-z0-9_-]` `Mcp-Session-Id` header without checking whether the server issued it
  (`presence::valid_mcp_id`), and defaults to `"mcp"` when the header is omitted. Two clients that
  omit `Mcp-Session-Id` share the same `M` badge, and any client that sends another client's
  `Mcp-Session-Id` (also broadcast in `/api/events` `presence` snapshots) inherits its badge.

## Correction

An earlier note said the panel takes the agent's display name from an optional `agent` tool
argument or `clientInfo.name` in `initialize`. Neither is used: `request_access`'s schema sets
`additionalProperties: false` with only `query` and `request` (`mcp.rs:664`), and `initialize`
ignores `clientInfo.name`. Only the `Mcp-Session-Id` header controls the `M1`/`M2` badge.

## Code

- `web/server.rs:1045` `request_access`, `:994` `mcp_client_id`, `:1113` `publish_requests`, and
  `App`'s shared `WebState`.
- `web/presence.rs:186` `valid_web_id`, `:199` `valid_mcp_id`.
- `web/access.rs` `Store::open(query, agent)`.

## Reproduced

Cursor, on the standalone `dqlrs` binary (`dqlrs web --mcp`): client A (`M1`) requested access on
`r1`; after human grant, client B (`M2`, distinct `Mcp-Session-Id`) called `request_access` with
`request: "r1"` (`status: "granted"`) and read `mcp_r1` via `read_granted_table`. Two separate
`request_access` calls that omitted `Mcp-Session-Id` both mapped to `agent: "mcp"` and received
the identical badge (`M3`).

## Fix

- Issue a distinct MCP token per client, and bind each request id, presence badge, and grant to the
  token that asked. `list_granted_tables` and `read_granted_table` show only that client's grants.
- Assign the client label from server-side token registration rather than an unverified header.
