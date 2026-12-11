# 17 — Fix in `dqlrs`: private or sealed REPL history and `Security.framework` keychain writes

Addresses [`../attacks/17-history-and-small-leaks.md`](../attacks/17-history-and-small-leaks.md).

## Goal

Stop writing literal query values (`WHERE email = '…'`, `INSERT …`) to a world-readable plaintext
`~/.dql/history` file, and stop passing newly generated hex secrets on `/usr/bin/security`'s
command line (`argv`).

## Status: partly implemented

`history.rs` (`prep_history_file`) and `cache_seal.rs` (`mac_keychain`), with tests in
`history.rs`. What shipped:

- The history folder is set to `0700` and the file to `0600` on every write. An existing `0755`
  folder or `0644` file is tightened.
- **Security framework writes.** The cache key is no longer passed to `security` on its command
  line. On a signed binary the keychain holds a Secure Enclave key (`dqlrs-cache-wrap`), not the
  cache key, so reading that item does not decipher the cache. Decrypting `cache.key.wrap` does,
  after Touch ID or the login password. An unsigned binary stores the cache key as
  `dqlrs-cache-key-presence`; approving that item's prompt gives the reader the key
  ([`03-fix`](03-fix-ephemeral-tokens-and-presence-gated-key.md)). `security` may still delete the
  older items. It does not read them into the new wrap.
- **Not done.** Sealing the history with the cache key, and keeping history in memory by default.

## Proposed change

### 1. Create `~/.dql` as `0700`/`0600` and seal (or opt-in) REPL history (`history.rs:42`, `:88`)

In `HistoryManager::prep_history_file` (`rust-impl/crates/dql-cli/src/history.rs:42`):

- On Unix, create the history directory with `DirBuilder::new().recursive(true).mode(0o700)` and
  open `history` with `OpenOptions::new().create(true).append(true).mode(0o600)`.
- If `~/.dql` or `~/.dql/history` already exists with looser modes (`0755` / `0644` from older
  releases), tighten them with `fs::set_permissions` (`0700` / `0600`) on startup.
- **Stop persisting plaintext queries against live AWS:**
  - Either keep REPL history in memory by default during live AWS sessions (persisting only when
    `--persist-history` or `history.persist = true` is set, matching
    [`05-fix`](05-fix-memory-only-results-by-default.md)); **or**
  - Seal each history record with `cache_seal` (`cache_seal::seal` under a dedicated HKDF subkey
    `dqlrs/repl-history/v1`) and write atomically via `0600` temp-and-rename so literal keys and
    PII never sit in cleartext on disk.

### 2. Replace `security add-generic-password -w <hex>` (`cache_seal.rs:549`)

- **Primary fix (shared with [`03-fix`](03-fix-ephemeral-tokens-and-presence-gated-key.md) and
  [`16-fix`](16-fix-absolute-helper-paths-and-clean-spawns.md)):** call macOS `Security.framework`
  (`SecItemAdd` / `SecItemUpdate` / `SecItemCopyMatching`) directly via FFI on `target_os = "macos"`.
  No child process is spawned, no secret ever enters `argv` or `ps`, and `PATH` shadowing of
  `security` disappears at the same time.
- **Zero-dependency interim fix (if landing before FFI):** invoke `/usr/bin/security -i`
  (interactive mode reading commands from piped `stdin`) and write
  `add-generic-password -U -s <service> -a master-key -w <hex>\n` to `child.stdin` via the existing
  `run_command(&mut cmd, Some(stdin_bytes), noun)` helper right below at `cache_seal.rs:571`! Notice
  `run_command` *already* supports `stdin_bytes` (used by Linux `secret-tool store` at `:483`), so
  removing `-w <hex>` from `argv` via `/usr/bin/security -i` is a 6-line change.

## Tests

- Unix test starting `HistoryManager` under `umask 0022` (and over a pre-existing `0755`/`0644`
  pair) and asserting directory mode `0700`, file mode `0600`, and no plaintext `repl-secret`
  substring on disk.
- macOS test verifying keychain round-trip (`store` + `load`) spawns no child whose `argv` contains
  `-w`.

## Feasibility and residual limits

Tiny changes in `history.rs` and `cache_seal.rs`. If history is sealed with an unattended OS
keychain key rather than kept in memory, a same-UID shell process could still ask the unlocked
keychain for the key unless [`03-fix`](03-fix-ephemeral-tokens-and-presence-gated-key.md) (presence
gate) or [`17-isolation`](17-isolation-unmounted-dql-dir-and-hidepid.md) is in place; memory-only
history by default avoids even that.
