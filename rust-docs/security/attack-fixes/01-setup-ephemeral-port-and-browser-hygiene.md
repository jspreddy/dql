# 01 — User setup: non-default port, terminal hygiene, and dedicated browser profile

Addresses [`../attacks/01-page-serves-the-token.md`](../attacks/01-page-serves-the-token.md) on the
shipped `dqlrs` binary before `01-fix` lands.

## Steps

### 1. Avoid the fixed default port (`8765`)

Pass `--listen 127.0.0.1:0` (or a random high loopback port) when launching under `aws-vault`:

```bash
aws-vault exec <profile> -- dqlrs web --listen 127.0.0.1:0 --dir ~/dql-queries
```

- Using an ephemeral port prevents blind DNS-rebinding pages and blind scripts hardcoded to
  `127.0.0.1:8765` from guessing the listener port without local process/socket discovery.

### 2. Start `dqlrs web` in a terminal the agent cannot read

- Run `aws-vault exec <profile> -- dqlrs web …` in a standalone OS terminal window (Terminal.app,
  iTerm2, GNOME Terminal), **not** inside an IDE integrated terminal or background task pane whose
  scrollback MCP/editor tools expose to the coding agent (`dqlrs token <hex>` is printed on
  `stderr` at startup).
- Do not tee or redirect `stderr` of `dqlrs web` to a log file inside the workspace or `/tmp`.

### 3. Open the UI in a clean browser profile

- Until `dqlrs web` checks the `Host` header, avoid keeping untrusted web pages open in the same
  browser while `dqlrs web` is running, or run a local firewall/DNS resolver with **DNS-rebinding
  protection** enabled (blocking public A/AAAA answers in `127.0.0.0/8` and `::1`, e.g., `dnsmasq
  --stop-dns-rebind`, systemd-resolved/router rebind protection, or NextDNS/Cloudflare Gateway
  rebind filtering).
- Stop `dqlrs web` (`Ctrl-C`) when finished rather than leaving a credentialed server listening
  overnight.

## Verification

1. Confirm `dqlrs web` is bound only to `127.0.0.1` on an ephemeral port:
   `lsof -nP -iTCP -sTCP:LISTEN | rg dqlrs` (macOS/Linux).
2. Confirm no workspace file or task log contains `dqlrs token`:
   `rg -uu "dqlrs token" <workspace>`.

## Limits

These steps stop opportunistic `:8765` probes, terminal-pane leaks, and external DNS rebinding
when rebind protection is active, but any local process that can inspect socket tables (`ss -tlp`,
`/proc/net/tcp`, `lsof`) and connect to loopback HTTP can still fetch `GET /` on the discovered
port until [`01-isolation`](01-isolation-loopback-and-mcp-proxy.md) or
[`01-fix`](01-fix-one-time-bootstrap-and-host-check.md) is in place.
