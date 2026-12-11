# 03 — Fix in `dqlrs`: ephemeral API tokens, test-only file overrides, and a password-wrapped keys

Addresses [`../attacks/03-token-and-cache-key-in-user-stores.md`](../attacks/03-token-and-cache-key-in-user-stores.md).

## Status: partly implemented

`api_token.rs`, `cache_seal.rs`, `web/server.rs`, and the MCP menu in `dqlrs-web/static/`, with
tests in `api_token.rs`, `cache_seal.rs`, `web/server.rs`, and
`dqlrs-web/playwright/tests/mcp-token.spec.js`. What shipped, and where it differs from the
proposal below:

- **The MCP token is stored only as its hash.** `mcp-token.sha256` in the dqlrs config folder
  (`~/.config/dqlrs`, or `%LOCALAPPDATA%\dqlrs` on Windows) holds `sha256(token)` in hex, `0600`.
  `/mcp` hashes the presented bearer value and compares in constant time. No key store holds the
  token, so reading `~/.config/dqlrs/`, Secret Service, the keychain, or DPAPI yields nothing that
  opens `/mcp`.
- **One token, not one per client.** Per-client tokens with labels are [`10-fix`](10-fix-per-client-tokens-and-bound-grants.md).
  The token is not minted per process either: agents set up once keep working across restarts.
- **The token is shown only by the process that made it.** `dqlrs web --mcp` prints the config
  when it made the token; later starts print how to get a new one. `GET /api/mcp` returns
  `config: null` when the process has only the hash, and the MCP menu says so. "New config"
  (`POST /api/mcp/token`, browser session only) makes a new token after a confirm, shows its
  config, writes the new hash, and closes open MCP streams; the old token stops working.
- **Upgrading keeps existing configs.** The first start with no hash file reads the old raw token
  from wherever it was (the `api-token` file, Secret Service `kind api-token`, keychain
  `dqlrs-api-token`, or the DPAPI blob) without creating one, writes its hash, and deletes the old
  item. That start shows the config once more.
- **`DQLRS_CACHE_KEY_FILE` is read only in debug and test builds.** `DQLRS_API_TOKEN_FILE` is
  gone with the stored token. The black-box tests already put the cache key in their isolated
  `HOME`'s file store, which a release build finds without the override.
- **`secret-tool` runs from `/usr/bin`, `/bin`, or `/run/current-system/sw/bin`**, and `security`
  from `/usr/bin/security`. A program earlier on `PATH` is never asked for a key.

- **The cache key is kept only behind a password.** `key_wrap.rs` and `cache_seal/unlock.rs`.
  Design: [`password-wrapped-cache-key`](../../plans/password-wrapped-cache-key.md).
  - The key is wrapped with Argon2id (64 MiB, 3 passes) and AES-256-GCM. The wrap is stored where
    the readable key used to be (the `dqlrs-cache-key-wrap` keychain item, the Secret Service
    `kind=cache-key-wrap` item, or a DPAPI-protected `%LOCALAPPDATA%\dqlrs\cache.key.wrap`), with
    `cache.key.wrap` in the config folder as the fallback. The wrap alone does not open the cache.
  - The CLI and REPL ask at the terminal, `dqlrs web` asks in the page, and MCP over stdio,
    `--serve`, and the notebook never ask and run without caches. The unlocked key is held for
    the process.
  - An older readable key is wrapped with the new password and then deleted, so caches stay
    readable.
  - **Tests:** `key_wrap` and `cache_seal::unlock` unit tests, and
    `dqlrs-web/playwright/tests/cache-key.spec.js` for the web form. The keychain, Secret Service,
    and DPAPI paths have not been run on macOS or Windows.

What this does not stop: a program running as the person can still read the unlocked key from a
dqlrs process, record the password as it is typed, or guess a weak password offline from a copied
wrap. Running agents as another user
([`03-isolation`](03-isolation-separate-uid-and-keyring-bus.md)) closes the first two.
Memory-only results are [`05-fix`](05-fix-memory-only-results-by-default.md).

## Goal

Eliminate the persistent per-user API token from disk/keyrings altogether, prevent release binaries
from honoring `DQLRS_*_FILE` environment overrides, and protect any persistent cache key behind OS
user-presence checks rather than ambient login-store ACLs.

## Proposed change

### 1. Remove `API_TOKEN_SECRET` from `cache_seal.rs` (`api_token.rs`, `cache_seal.rs:52-61`)

- Once browser sessions ([`01-fix`](01-fix-one-time-bootstrap-and-host-check.md)), `--serve --bind`
  listener secrets, and `/mcp` tokens ([`02-fix`](02-fix-role-scoped-credentials-and-dot-paths.md))
  are separated, **no long-lived raw API token needs to live in `~/.config/dqlrs/api-token`,
  Secret Service, Keychain, or DPAPI**.
- Browser and `--serve --bind` secrets are generated fresh in process memory via `getrandom` on
  each start and zeroized on exit.
- Registered `/mcp` client tokens are shown once at mint time; the server stores only
  `sha256(token)` + metadata (`0600`), so reading `~/.config/dqlrs/` never yields a usable bearer
  credential.

### 2. Compile out `DQLRS_CACHE_KEY_FILE` and `DQLRS_API_TOKEN_FILE` in release builds

In `cache_seal.rs:107-116` (`load_platform_key`), guard the environment-variable override with
`#[cfg(any(test, debug_assertions))]` (or remove it in favor of internal test helpers) so a release
`dqlrs` binary never loads an attacker-chosen key file injected into its environment.

### 3. Stop storing row history on disk by default; gate optional `cache.key` on user presence

- With query-result history kept in memory by default ([`05-fix`](05-fix-memory-only-results-by-default.md)),
  `cache.key` only seals table-definition metadata (`TableMeta` — keys and index names, which the
  agent model already treats as public metadata).
- If the person opts into persistent sealed result history (`--persist-results`):
  - **macOS (`cache_seal.rs:523-565`):** replace the `/usr/bin/security` CLI subprocess (which puts
    `/usr/bin/security` on the item's trusted ACL and leaks `<hex>` in `argv`, see `17`) with the
    `security-framework` / `CoreFoundation` FFI calling `SecItemAdd` / `SecItemCopyMatching` under
    `SecAccessControlCreateWithFlags(..., kSecAccessControlUserPresence)` so reading the key prompts
    Touch ID or the user's password once per `dqlrs` process start.
  - **Linux (`cache_seal.rs:461-491`):** invoke `/usr/bin/secret-tool` by absolute path (see `16`),
    never bare `"secret-tool"` via `PATH`.

## Feasibility and residual limits

- Removing `api-token` storage and gating `DQLRS_*_FILE` on `#[cfg(test)]` are small, self-contained
  edits in `api_token.rs` and `cache_seal.rs`.
- On headless Linux without a polkit/TPM user-presence prompt, any file or unlocked Secret Service
  item owned by the user remains readable to same-UID processes; keeping row caches in memory by
  default (`05-fix`) or isolating the agent UID (`03-isolation`) closes that gap.
