# 03 — Isolation: separate agent UID and block access to `~/.config/dqlrs` and keyring sockets

Addresses [`../attacks/03-token-and-cache-key-in-user-stores.md`](../attacks/03-token-and-cache-key-in-user-stores.md).

## Requirement

Because every store in `cache_seal.rs` (`~/.config/dqlrs/*` at `0600`, Linux Secret Service on the
session D-Bus, macOS Login Keychain, Windows current-user DPAPI) enforces **OS-user** boundaries,
the coding agent must not run with access to the person's home config directory, D-Bus session
socket, or login keychain.

## Concrete isolation patterns

### 1. Dedicated OS user (`dql-agent`) — macOS and Linux

Run the coding agent (Claude Code CLI, local agent runner, or remote SSH workspace) under a
separate unprivileged account `dql-agent`:

- `~/.config/dqlrs/api-token` and `cache.key` are created `0600` under `0700` (`cache_seal.rs:389`),
  so `dql-agent` gets `Permission denied`.
- `dql-agent` has no access to `/run/user/<person-uid>/bus` (`DBUS_SESSION_BUS_ADDRESS`), blocking
  `secret-tool lookup service dqlrs …`.
- On macOS, `dql-agent` has its own empty keychain rather than the person's
  `~/Library/Keychains/login.keychain-db`, blocking `security find-generic-password`.

### 2. Same-UID Linux sandbox (`bubblewrap`) when creating a second OS user is impractical

If the agent runs under the same Linux UID inside `bwrap`, explicitly **omit** `~/.config/dqlrs`
and the D-Bus / keyring sockets from the sandbox mounts, and scrub `DBUS_SESSION_BUS_ADDRESS`:

```bash
bwrap \
  --unshare-pid \
  --unshare-ipc \
  --unshare-net \
  --ro-bind /usr /usr \
  --ro-bind /lib /lib \
  --ro-bind-try /lib64 /lib64 \
  --ro-bind /bin /bin \
  --ro-bind /etc/resolv.conf /etc/resolv.conf \
  --ro-bind /etc/ssl /etc/ssl \
  --proc /proc \
  --dev /dev \
  --tmpfs /tmp \
  --tmpfs "$HOME" \
  --bind "$WORKSPACE" "$WORKSPACE" \
  --tmpfs "$WORKSPACE/.dqlrs-cache" \
  --unsetenv DBUS_SESSION_BUS_ADDRESS \
  --unsetenv XDG_RUNTIME_DIR \
  --new-session \
  --die-with-parent \
  -- <agent-command>
```

Inside this mount namespace, `$HOME` is an empty `tmpfs` (hiding `~/.config/dqlrs`, `~/.aws`, and
`~/.local`), and `/run/user/$UID/bus` and `/run/user/$UID/keyring` are absent, so neither file
reads nor `secret-tool` can reach the person's `dqlrs` secrets.
