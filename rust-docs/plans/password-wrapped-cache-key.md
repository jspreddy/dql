# Password-wrapped cache key

The workspace caches (the table cache, local tables, and web query results) are
sealed with one 32-byte AES-256-GCM key per OS user. That key is never stored
readable. dqlrs stores only a copy encrypted with a password the person chose,
and asks for the password the first time a process needs the cache.

This replaces the Secure Enclave and Windows Hello design. Touch ID and Hello
need a key in the data-protection keychain or a Passport key, and an unsigned
command-line binary cannot create either. A password works the same way on
macOS, Windows, and Linux, and needs no signing.

## The wrap

`key_wrap.rs` writes: the magic `DQLW`, a version, the Argon2id settings
(memory, passes, lanes), a 16-byte salt, a 12-byte nonce, then the AES-256-GCM
ciphertext of the key. New wraps use 64 MiB and 3 passes. The settings come
from the file, so `open` refuses anything above 1 GiB, 16 passes, or 8 lanes
before it hashes. A new password needs at least 8 characters.

## Where the wrap is kept

The wrap is useless without the password, so the store only keeps it out of the
way. It goes where the readable key used to go, with the same file fallback:

| System | Store | Fallback |
| --- | --- | --- |
| macOS | Login keychain item `dqlrs-cache-key-wrap` (hex, written through `security -i`) | `~/.config/dqlrs/cache.key.wrap` |
| Linux | Secret Service item `kind=cache-key-wrap` (hex, through `secret-tool`) | `$XDG_CONFIG_HOME/dqlrs/cache.key.wrap` |
| WSL, or Linux without a session bus or `secret-tool` | none | the same file |
| Windows | `%LOCALAPPDATA%\dqlrs\cache.key.wrap`, DPAPI-protected | the same file, unprotected |

The store's answer wins. When the store fails to answer and a fallback file
exists, the file is used. When the store fails and there is no file, the run
goes without caches. A store that is merely unreachable never leads to a
second, different key.

## Who asks

`cache_seal::set_prompt_mode` is set once at startup:

- **CLI (`-c`) and REPL:** the terminal. dqlrs asks only when stdin is a
  terminal, and reads the password from `/dev/tty` or the Windows console with
  `rpassword`, so piped input is left alone. The REPL runs in raw mode, so raw
  mode is switched off for the prompt and back on after. Three tries.
- **`dqlrs web`:** the page. `GET /api/cache-key` says `unlocked`, `locked`,
  `new`, `upgrade`, or `off`, and `POST /api/cache-key` with `{ password }`
  unlocks or creates. The terminal never asks. Until the page unlocks, cache
  reads miss and writes are skipped. A wrong password leaves it locked.
- **MCP over stdio, `--serve`, and the notebook:** nothing asks. They run
  without caches.

`DQLRS_NO_CACHE_PROMPT=1` turns asking off in any mode, release builds
included, and the run goes without disk caches and without a warning. Scripts
and test harnesses that run dqlrs under a terminal set it.

When nothing can ask (MCP over stdio, `--serve`, the notebook, a CLI whose
stdin is not a terminal, or `DQLRS_NO_CACHE_PROMPT`), the session skips its
disk caches entirely, as an in-memory session does: no `.dqlrs-cache` folder,
no sealed files, and no failed writes. `cache_seal::disk_cache_available`
decides this without prompting, so the CLI and REPL still ask only when the
cache is first needed.

The answer is kept for the process. A failed terminal prompt turns caches off
for that run instead of asking again on every read.

## Upgrading

When no wrap exists but an older version left a readable key (the
`dqlrs-cache-key` keychain item, the Secret Service `kind=cache-key` item, the
DPAPI `cache.key`, or the `cache.key` file), dqlrs asks for a new password,
wraps that same key, stores the wrap, and deletes the readable copies. The
caches stay readable.

## What it protects

The files on disk stay encrypted while dqlrs runs. Each read is decrypted in
memory. Someone who copies the config folder or the workspace caches, from a
backup or a stolen disk, needs the password, and can only guess it offline at
the cost of Argon2id.

It does not protect against a program running as the same user while dqlrs is
unlocked. That program can read the key from the process memory, or record the
password as it is typed. Running agents as another user
([`03-isolation`](../security/attack-fixes/03-isolation-separate-uid-and-keyring-bus.md))
closes that.

A forgotten password makes the caches unreadable. Delete `cache.key.wrap` (or
the store item) to start over; the caches fill again as dqlrs runs. REPL
history is not covered.

## Tests and overrides

Debug builds only:

- `DQLRS_CACHE_KEY_FILE` uses a raw key file and skips the wrap. The
  black-box and Playwright tests use it.
- `DQLRS_CACHE_WRAP_FILE` keeps the wrap in that file, never touches an OS
  store, and uses a cheap Argon2 (8 KiB, 1 pass). The Playwright cache-key
  tests use it.

## Code

- `key_wrap.rs`: the blob, its limits, and the terminal prompt.
- `cache_seal/unlock.rs`: prompt modes, where the wrap is kept, upgrading, and
  the web unlock.
- `cache_seal.rs`: `cache_key()` keeps the unlocked key, or why there is none,
  for the process.
- `web/server.rs` (`/api/cache-key`) and `dqlrs-web/static/cache-key.js`: the
  unlock form.
