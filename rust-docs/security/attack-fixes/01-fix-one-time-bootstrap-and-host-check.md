# 01 — Fix in `dqlrs`: one-time launch bootstrap and strict `Host` / `Origin` checks

Addresses [`../attacks/01-page-serves-the-token.md`](../attacks/01-page-serves-the-token.md).

## Status: implemented

`web/browser_session.rs` and `web/server.rs`, with tests in both and in
`dqlrs-web/playwright/tests/session.spec.js`. What shipped, and where it differs from the proposal
below:

- **`Host` check on every request** (`421`), before any route. Any loopback name is accepted, with
  or without a port: a rebinding page always sends its own hostname, so the port adds nothing.
- **No token in the page and none on stderr.** Startup prints `http://127.0.0.1:<port>/?launch=<code>`.
  The code works once, within **5 minutes** (not 60 seconds: the person often opens the browser
  later). Opening it answers `303` to `/` with `Set-Cookie: dqlrs_session_<port>=…; HttpOnly;
  SameSite=Strict; Path=/`. The cookie name carries the port, because browsers share cookies
  across ports on one host. A used, wrong, or expired code gets a `403` page that says to press
  Enter.
- **Enter in the terminal prints a new link** and retires the old one. No `SIGUSR1` handler.
- **`/api/*`:** a session cookie authorizes `GET`; any other method also needs `X-Dqlrs-Csrf` from
  `GET /api/session`. A request with `Sec-Fetch-Site: cross-site`, or an `Origin` that is not this
  exact server (scheme, loopback host, and port), gets `403`. A page on another loopback port is
  same-site for cookies, which is why `Origin` must match the port.
- **Not yet:** `/api/*` still accepts the bearer token as well, because MCP clients and other tools
  hold it, and the MCP config printed with `--mcp` still shows it. Making that token `/mcp`-only is
  [`02-fix`](02-fix-role-scoped-credentials-and-dot-paths.md).

## Goal

Stop `GET /` and startup `stderr` from handing a reusable bearer token to any local HTTP client,
terminal log reader, or DNS-rebinding web page, while keeping `dqlrs web` zero-configuration for
the person running the binary.

## Proposed change

### 1. Check `Host`, `Origin`, and `Sec-Fetch-Site` before routing (`web/server.rs`)

Extend `Incoming` (`web/server.rs:480-568`) to parse `Host`, `Cookie`, `Sec-Fetch-Site`, and
`X-Dqlrs-Csrf`:

- **Keep `--listen` loopback-only, with no override.** `serve::parse_bind` (`serve/tcp.rs:28`,
  check at `:52`) already refuses non-loopback addresses such as `0.0.0.0:8765` for both
  `dqlrs web --listen` (`lib.rs:173`) and `--serve --bind`. Do not add an `--allow-remote-listen`
  flag: a remote listener would expose `/api/*` and `/mcp` beyond the machine, which no attack here
  needs and the `Host` check below does not make safe.
- **Mandatory `Host` allowlist on every request** (including `GET /`, `/mcp`, and static assets):
  compare `Host` against the bound listener's port — allow only `127.0.0.1:<port>`,
  `localhost:<port>`, and `[::1]:<port>` (plus the bare host when `<port>` is `80`). Return
  `421 Misdirected Request` otherwise. This blocks DNS rebinding (`Host: attacker.example:8765`)
  before `serve_static` runs. (An `/mcp` reverse proxy as in [`02-isolation`](02-isolation-mcp-only-reverse-proxy.md)
  forwards `Host: 127.0.0.1:<port>` upstream.)
- **Browser fetch metadata on `/api/*`**: reject any `/api/*` request carrying a non-loopback
  `Origin` or `Sec-Fetch-Site: cross-site` (`403 Forbidden`).

### 2. Replace `<meta name="dqlrs-token">` with a single-use launch nonce

Remove `inject_page_token` (`web/server.rs:2266`) and stop printing `dqlrs token <hex>` on
`stderr` (`api_token.rs:30`).

1. At `dqlrs web` startup, generate a 32-byte random `launch_nonce` in memory (`getrandom`), valid
   for **one exchange** within 60 seconds.
2. Print only the one-time bootstrap URL on `stderr` (`http://127.0.0.1:<port>/?launch=<nonce>`),
   or open it directly in the user's browser when `--open` is used.
3. On `GET /?launch=<nonce>`:
   - Constant-time compare `<nonce>` against `launch_nonce` and atomically mark it consumed.
   - Mint a per-process 32-byte `browser_session` secret and a 32-byte `csrf_token` in memory.
   - Respond `303 See Other` with `Location: /`, `Cache-Control: no-store`, and
     `Set-Cookie: dqlrs_session=<hex>; HttpOnly; SameSite=Strict; Path=/`.
   - `Location: /` immediately strips `?launch=<nonce>` from the address bar and `Referer`.
4. Subsequent `GET /` requests without `?launch=` serve unmodified `index.html` containing **no**
   secret. An unauthenticated `curl http://127.0.0.1:8765/` after the person opens the tab gets
   only static HTML, and any `/api/*` call without the `HttpOnly` cookie returns `401`.
5. Add `GET /api/session` (authenticated by `dqlrs_session` cookie), returning `{"csrf": "<hex>"}`.
   In `dqlrs-web/static/app.js:33-55` (`window.fetch` wrapper — which already drives `/api/events`
   via `fetchServer` at `:3710`, not `EventSource`), fetch `/api/session` once on boot and attach
   `X-Dqlrs-Csrf: <hex>` on every `/api/*` `POST`/`PUT`. Require both the `dqlrs_session` cookie
   and matching `X-Dqlrs-Csrf` on state-changing `/api/*` routes.

### 3. Re-opening a closed tab without restarting `dqlrs`

Because `aws-vault exec` holds live STS credentials in the running `dqlrs web` process, the person
may close and re-open their browser tab without wanting to restart `dqlrs`:

- If the browser stays open, the `SameSite=Strict; HttpOnly` session cookie remains valid in that
  browser profile until `dqlrs web` exits, so opening `http://127.0.0.1:8765/` in a new tab works
  transparently.
- For switching browsers, handle `SIGUSR1` (or Enter in the controlling TTY when interactive) by
  minting and printing a fresh single-use 60-second `?launch=<nonce>` URL on the terminal.

## Feasibility and residual limits

- **Crate footprint:** zero new dependencies (`getrandom` and constant-time comparison in
  `api_token::matches` are already compiled into `dql-cli`).
- **What it closes:** unauthenticated loopback `GET /` scraping after tab open, DNS rebinding, and
  long-lived token leaks in terminal scrollback.
- **What still needs `01-isolation`:** a same-user process watching `dqlrs`'s terminal output at
  the moment of launch could race the person to redeem `?launch=<nonce>` first (though doing so
  visibly breaks the person's own browser open with `401 Launch link already used`, surfacing the
  intrusion immediately), or read the browser profile's cookie database on disk.
