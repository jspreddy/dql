# 03. The token and the cache key are readable by any process of the user

> **Status: partly fixed** by [`03-fix`](../attack-fixes/03-fix-ephemeral-tokens-and-presence-gated-key.md).
> The MCP token is no longer in any store: `dqlrs` keeps only its SHA-256 hash, and the MCP
> menu's "New config" makes a new token and retires the old one. Release builds ignore
> `DQLRS_CACHE_KEY_FILE`, and `DQLRS_API_TOKEN_FILE` is gone. `secret-tool` and `security` run
> from system folders, not `PATH`. The cache key now needs the person: Touch ID or the login
> password on macOS (in a keychain item only dqlrs can read silently), Windows Hello on Windows,
> and the password of a locked `dqlrs` keyring collection on a Linux desktop. A session that
> cannot answer runs without caches. **Still open:** the file key on machines with no system store
> (WSL, headless Linux), and a same-user program reading the key from a running dqlrs. Running
> agents as another user ([`03-isolation`](../attack-fixes/03-isolation-separate-uid-and-keyring-bus.md))
> closes both.

**Severity:** Critical. **Found by:** both; key-path overrides by Cursor. **Needs:** a shell, or
any file or command tool, as the person's OS user. **Under `aws-vault exec`:** unchanged.
`aws-vault` guards AWS keys, not these two secrets; they stay in the default login store.

## What happens

The API token and the cache key are 32-byte secrets per OS user (`cache_seal.rs`). Every store
keeps them from other users and none from the same user:

| Platform | Store | Same-user read |
| --- | --- | --- |
| Linux without a keyring, WSL | `~/.config/dqlrs/api-token`, `cache.key`, `0600` | Read the file |
| Linux with Secret Service | `secret-tool` items | `secret-tool lookup service dqlrs kind <kind>` while the login keyring is unlocked |
| macOS | Login keychain, written by `security add-generic-password` (resolved via `PATH`, with no `-T`) | `security find-generic-password -s dqlrs-api-token -w`; the item's access list trusts `/usr/bin/security`, so no prompt |
| Windows | DPAPI, current-user scope, no extra entropy, `CRYPTPROTECT_UI_FORBIDDEN` | `CryptUnprotectData` from any process of that user |

- The token is stable (both): every process of the user loads the same one and it never
  rotates, so any copy (store, terminal, log, MCP config) keeps working.
- `DQLRS_CACHE_KEY_FILE` and `DQLRS_API_TOKEN_FILE` redirect key lookups whenever set (Cursor).
  Anything that can set the environment of a `dqlrs` the person starts can point it at a key
  the attacker chose.

## Reproduced

Claude: on Linux without a keyring, `~/.config/dqlrs/api-token` held the running server's token
and authorized `/api/run`.

Cursor, on the release `dqlrs` binary: pre-creating 32-byte raw files and setting
`DQLRS_API_TOKEN_FILE` and `DQLRS_CACHE_KEY_FILE` made `dqlrs web` serve and accept the chosen
bearer token and seal cached results with the chosen key; setting `DBUS_SESSION_BUS_ADDRESS`
made `load_os_key` invoke `secret-tool lookup service dqlrs kind api-token` from `PATH` and use
its hex stdout as the server token. The macOS and DPAPI rows are from the code (both).

## Code

- `cache_seal.rs:103` `load_api_token`, `:108` `load_platform_key` (reads `DQLRS_CACHE_KEY_FILE`
  and `DQLRS_API_TOKEN_FILE` first, in release builds too), `:167` `key_file_from`.
- `cache_seal.rs:549` `keychain_store`: `security add-generic-password -U -s … -a … -w <hex>`.
- `api_token.rs:19` `load`: one token per user, no rotation.

## Fix

- Run agents as another identity, so these stores are out of reach (README).
- Gate the secrets on presence (both): macOS `SecAccessControlCreateWithFlags` with
  `.userPresence` through the Security framework instead of the `security` CLI; Windows Hello;
  polkit on Linux.
- Mint the API token per process and keep it in memory (01).
- Limit `DQLRS_*_FILE` overrides to test builds (Cursor).
