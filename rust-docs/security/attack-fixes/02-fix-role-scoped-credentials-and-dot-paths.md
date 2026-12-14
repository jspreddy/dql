# 02 — Fix in `dqlrs`: separate browser, MCP, and `--serve` credentials; block dot-paths

Addresses [`../attacks/02-shared-token-api-escalation.md`](../attacks/02-shared-token-api-escalation.md).

## Status: implemented

`web/server.rs`, `web/files.rs`, `serve/tcp.rs`, `api_token.rs`, with tests in `web/server.rs` and
`dqlrs-web/playwright/tests/session.spec.js`. What shipped, and where it differs from the proposal
below:

- **`/api/*` takes only the browser session** (cookie, plus `X-Dqlrs-Csrf` on anything but `GET`).
  A bearer token there gets `401` with `a bearer token works only on /mcp`. That covers
  `/api/run`, `/api/rows`, `/api/mcp-access/*`, `/api/query-results`, `/api/file`, and
  `POST /api/mcp`, so the kill switch holds: once the person turns MCP off, `/mcp` answers `404`
  and the token cannot turn it back on.
- **`/mcp` takes only the bearer token**, as before. A browser cookie is not an MCP credential.
- **The token stays the stored per-user token**, now valid only on `/mcp`, so existing
  `.cursor/mcp.json` and `.mcp.json` files keep working unchanged. Per-client tokens with labels
  and revocation are left to [`10-fix`](10-fix-per-client-tokens-and-bound-grants.md); `GET
  /api/mcp` still returns the config for the MCP menu, now to the browser only.
- **No separate action nonce** on `/api/mcp-access/*`: with bearer tokens refused on `/api/*`,
  those routes already need the browser's cookie and CSRF token.
- **TCP `--serve --bind`** generates a fresh token per process (`api_token::ephemeral`) and prints
  it as before; it never uses the stored token.
- **Hidden and tool folders:** `resolve_inside` refuses any path segment starting with `.` or
  listed in `SKIP_DIRS`, and refuses a symlink that resolves into one. Every file route and MCP
  file tool goes through it. `SKIP_DIRS` now names `.dynamodb-local`.

## Goal

Ensure the credential placed in `.cursor/mcp.json` or `.mcp.json` can **only** call `/mcp` while
MCP is enabled, can never call `/api/*` or TCP `dqlrs --serve --bind`, and ensure file routes
never read or mutate hidden dot-folders.

## Proposed change

### 1. Three non-interchangeable credential domains (`web/server.rs`, `serve/tcp.rs`)

Replace the shared `app.token` (`api_token::load()`) check in `authorized(app, request)`
(`web/server.rs:764`) with distinct verifiers per surface:

1. **Browser `/api/*` session (`authorize_browser`):** accepts only the in-memory `dqlrs_session`
   cookie + `X-Dqlrs-Csrf` header minted by the launch bootstrap in
   [`01-fix`](01-fix-one-time-bootstrap-and-host-check.md). Any `Authorization: Bearer …` header on
   `/api/*` is ignored and rejected (`401`).
2. **Human-presence nonce on privileged `/api/*` actions:** `/api/mcp-access/run`,
   `/api/mcp-access/grant`, `/api/mcp-access/deny`, and `POST /api/mcp` additionally require a
   per-request `action_nonce` rendered only to the browser session (`GET /api/mcp-access` / SSE
   `mcp_access` event on `/api/events`), preventing blind replay.
3. **Scoped `/mcp` client tokens (`authorize_mcp`):**
   - Mint distinct `dqlrs_mcp_<random>` tokens per registered client (stored only as SHA-256
     digests with a client label and expiry/revocation state; see `10-fix`).
   - `dispatch` (`web/server.rs:732`) checks `app.mcp_enabled()` **before** `authorize_mcp`, and
     `POST /api/mcp` accepts only `authorize_browser`. Once the person flips the MCP pill off, an
     MCP token gets `404` on `/mcp` and `401` on `/api/mcp` — the kill switch holds.
   - `GET /api/mcp` (`mcp_info`) never echoes raw existing tokens; minting a new client entry in
     the MCP popover reveals its bearer snippet **once** on creation.
4. **Per-listener `--serve --bind` secret (`serve/tcp.rs:63`):** generate a fresh random 32-byte
   token per `dqlrs --serve --bind` process (or accept `--token-fd <fd>` from a parent such as a
   notebook kernel), never reusing `api_token::load()` or any MCP token.

### 2. Enforce dot-folder and `SKIP_DIRS` rejection across all file helpers (`web/files.rs`)

Currently `dir_node` (`web/files.rs:521`) and `clean_relative` (`:506`, called only for directory
create/rename) reject dot-prefixed segments, while `read_opened` (`:205`), `delete_path` (`:170`),
`placed_file` (`:490`), and `dql_path` (`:475`) call `resolve_inside` directly.

Add a single helper `reject_hidden_segments(relative: &Path)` called inside `resolve_inside` (or
in a shared wrapper `workspace_file_path`) that rejects any path component starting with `.` or
matching `SKIP_DIRS` (also fixing `.dynamo-local` → `.dynamodb-local`). That closes:

- `GET /api/file?path=.cursor/mcp.json` and `/api/file-rows`,
- `POST /api/move` and `POST /api/delete` on `.cursor/*`, `.claude/*`, `.mcp.json`, and
- MCP `create_query_file` / `read_query_file` / `update_query_file` inside hidden dot-folders.

## Feasibility and residual limits

- **Compatibility:** existing `.cursor/mcp.json` / `.mcp.json` format (`"Authorization": "Bearer
  …"`) is unchanged; only the token value becomes `/mcp`-scoped instead of global.
- **What it closes:** `02` completely (an agent with the MCP config cannot run queries, self-grant,
  undo the kill switch, read cached results, touch dot-folder configs, or drive `--serve --bind`).
