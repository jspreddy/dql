# 10 — Fix in `dqlrs`: per-client MCP tokens, server-issued sessions, grants bound to the asker

Addresses [`../attacks/10-shared-grant-pool-and-agent-label.md`](../attacks/10-shared-grant-pool-and-agent-label.md).

## Goal

A grant made for one agent is readable only by that agent, and the label the person sees in the
grant panel is one the server assigned, not one the client claimed.

## Status: partly implemented (sections 2 and 3, without per-client tokens)

`web/server.rs` (`dispatch_mcp`, `App::grant_visible_to`, `hide_other_clients_grants`,
`request_access`) and `web/access.rs` (`owner`, `opened_by`), with a test in `web/server.rs`.
What shipped:

- **Issued session ids only.** The server records each `Mcp-Session-Id` it issues on
  `initialize`. A request with a well-formed id it did not issue gets `404` and
  `"unknown Mcp-Session-Id; initialize again"`, which MCP clients answer by initializing again.
  A copied or made-up id no longer takes another client's badge or requests.
- **Requests and grants are bound to the session.** `request_access` with `request: "rN"`
  answers only the session that opened `rN`. A table granted from the panel for a request is
  listed by `list_granted_tables` and read by `read_granted_table` only for that session; others
  get `"'mcp_rN' is not granted"`.
- **Not done.** Per-client tokens and labels (section 1). A client that sends no session id is
  the shared `mcp` client, so two such clients still share requests. Tables granted with
  `GRANT MCP READ` from a script or the REPL have no owner and are readable by every client.
  Presence snapshots still carry raw session ids, but only browser sessions receive them
  (`02-fix`).

## Proposed change

### 1. Register MCP clients with their own tokens (builds on `02-fix`)

- The MCP popover mints a client entry: `{id, label, token_sha256, created_at, revoked}` held in
  `App`. The person types the label ("Cursor, repo X"). The token is shown once.
- `authorize_mcp` resolves the bearer token to a client id. Every `/mcp` request carries that id
  from then on.

### 2. Accept only server-issued `Mcp-Session-Id` values (`web/server.rs:994`, `:1019`)

- `new_mcp_session` (`:1019`) records each issued id with the client id that initialized it.
- `mcp_client_id` (`:994`) accepts a session id only if it was issued and belongs to the same
  client token; otherwise the request is treated as unauthenticated for session purposes (no
  presence badge, `400` on tool calls that need a session). Drop the `"mcp"` default for an omitted
  header.
- Stop broadcasting raw session ids in `/api/events` presence snapshots; send the client label and
  a short display id instead.

### 3. Bind requests and grants to the client (`web/access.rs`, `dql-engine` grants)

- `Store::open(query, agent)` stores the client id. `request_access` with `request: "rN"` answers
  only for the client that opened `rN`.
- `GRANT` (from the panel, `06-fix`) records the client id on the grant. `list_granted_tables` and
  `read_granted_table` filter by the caller's client id; another client gets
  `"'mcp_r1' is not granted"`.
- The grant panel shows the client's registered label, not a header-derived badge.

## Tests

- Two registered clients: A requests and is granted `r1`; B's `request_access(request: "r1")`
  answers `unknown request` and B's `read_granted_table(mcp_r1)` is refused.
- A forged `Mcp-Session-Id` copied from presence data is rejected.

## Feasibility and residual limits

Depends on `02-fix`'s scoped tokens. It closes `10`. Two agents sharing one token (one config used
by two tools) still share grants, which is the person's choice.
