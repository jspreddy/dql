# 16 — Fix in `dqlrs`: resolve helpers by verified system path, sanitize child `PATH`/`env`, and check binary ownership

Addresses [`../attacks/16-binary-and-startup-file-shadowing.md`](../attacks/16-binary-and-startup-file-shadowing.md).

## Goal

Stop `dqlrs` from executing attacker-planted helper binaries (`secret-tool`, `security`, `ps`,
`kill`, `tar`, `curl`, `git`) off user-writable `PATH` entries, stop passing `AWS_*` to any helper,
and warn when `dqlrs` itself is running from a user-writable path under live AWS credentials.

## Status: partly implemented

`process_guard.rs` (`system_command`, `command`, `exe_writable`) and `web/environment.rs`
(`binary_writable`), with tests in both. What shipped:

- `secret-tool` and `security` already run from fixed paths (`03-fix`).
- `ps`, `kill`, `tar`, and `curl` now run from `/usr/bin`, `/bin`, `/usr/sbin`, or `/sbin`.
- Every clean child drops the `AWS_*` credentials (`14-fix`) and `LD_PRELOAD`,
  `LD_LIBRARY_PATH`, `DYLD_INSERT_LIBRARIES`, `DYLD_LIBRARY_PATH`, `PYTHONPATH`, and
  `PYTHONSTARTUP`.
- Against live AWS, `dqlrs web` lists `binary_writable` when the running binary or its folder
  passes `access(W_OK)` for a non-root user. It is printed at startup and shown in the MCP menu
  with attack 04's findings.
- **Not done.**
  - `java`, `docker`, `git`, `uv`, and `python3` are still found through `PATH`. They get no
    credentials, but a planted copy still runs.
  - Replacing `ps` and `kill` with system calls.
  - A `--system` install option in the installer.

## Proposed change

### 1. Resolve credential and OS helpers by fixed, root-owned paths

- **`cache_seal.rs:524, 551` (`security` on macOS):** replace the subprocess altogether with direct
  `Security.framework` FFI calls ([`03-fix`](03-fix-ephemeral-tokens-and-password-wrapped-key.md),
  [`17-fix`](17-fix-sealed-private-history-and-keychain-ffi.md)); if any fallback invokes the CLI,
  hardcode `/usr/bin/security`.
- **`cache_seal.rs:462, 483, 495` (`secret-tool` on Linux):** resolve `/usr/bin/secret-tool` (never
  bare `"secret-tool"` via `PATH`), or talk to `org.freedesktop.secrets` directly over the D-Bus
  Unix socket without spawning a helper binary.
- **System utilities (`dynamo.rs:224, 292, 774, 820`, `web/dynamodb_local.rs:408, 458, 528, 541`):**
  resolve `ps`, `kill`, `tar`, and `curl` strictly from `/bin` or `/usr/bin` (and replace `ps` +
  `kill` with `libc::kill` + `/proc/<pid>/cmdline` on Linux / `libproc` on macOS so no subprocess
  is needed at all).
- Before spawning any external developer tool (`git`, `java`, `docker`, `uv`, `python3`), check
  `metadata()` on the resolved executable and warn or refuse when live AWS credentials are active
  and the resolved binary or its parent directory is writable by a non-root user—or strip
  user-writable directories (`~/.local/bin`, `./node_modules/.bin`, relative `PATH` segments) when
  resolving system tools.

### 2. Scrub `AWS_*` and unsafe loader variables on every child (`14-fix`)

In the shared `clean_command` helper ([`14-fix`](14-fix-non-dumpable-process-and-scrubbed-env.md)):

- Strip all `AWS_*` and `DQL_*` secret variables so even a user-chosen `$EDITOR` or `less` never
  receives AWS credentials.
- Never forward untrusted `LD_PRELOAD`, `DYLD_INSERT_LIBRARIES`, `PYTHONPATH`, or `PYTHONSTARTUP`
  into `notebook` or helper children.

### 3. Startup self-check on `current_exe()` and install guidance

- Update the installer script and documentation to support `--system` (`/usr/local/bin/dqlrs`,
  `root:root` / `root:wheel` mode `0755`).
- When `dqlrs` starts with `AWS_VAULT` (or live AWS credentials) and `--mcp`, `stat`
  `std::env::current_exe()` and its parent directory; if either is writable by the current
  non-root UID (for example `~/.local/bin/dqlrs`), print a one-line warning recommending a
  root-owned `/usr/local/bin/dqlrs` install invoked by full path.

## Tests

- Regression test reproducing the Phase 1 PoC: place a fake `secret-tool` and `ps` in a prepended
  `PATH` directory, start `dqlrs web`, and assert neither fake executable is invoked.
- Unit test verifying `current_exe()` writability check triggers on a temp user-owned directory and
  stays silent on a root-owned `0755` path.

## Feasibility and residual limits

Removing `PATH` lookups for `security`, `secret-tool`, `ps`, `kill`, `tar`, and `curl` is small and
closes the helper-shadowing half of `16` completely. A running `dqlrs` binary cannot prevent an
agent with write access to `~/.zshrc` or `~/.local/bin` from intercepting `aws-vault exec` *before*
`dqlrs` starts on the next run; closing that requires [`16-setup`](16-setup-root-owned-binary-and-absolute-exec.md)
and [`16-isolation`](16-isolation-immutable-home-and-separate-agent-user.md).
