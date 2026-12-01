# 03 — Fix in `dqlrs`: ephemeral API tokens, test-only file overrides, and presence-gated keys

Addresses [`../attacks/03-token-and-cache-key-in-user-stores.md`](../attacks/03-token-and-cache-key-in-user-stores.md).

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
