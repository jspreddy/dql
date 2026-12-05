# 17 — Isolation: exclude `~/.dql` from the agent's filesystem and hide cross-user `argv`

Addresses [`../attacks/17-history-and-small-leaks.md`](../attacks/17-history-and-small-leaks.md).

## Boundary required

1. **Filesystem:** the agent must not be able to read `~/.dql/history` (or any custom
   `$DQL_HISTORY_DIR`).
2. **Process table (`ps`):** the agent must not be able to observe short-lived `argv` strings of
   processes owned by the human user.

## Concrete enforcement

### 1. Hide `~/.dql` from the agent

- **Linux `bwrap`:** because the Bubblewrap profile in
  [`16-isolation`](16-isolation-immutable-home-and-separate-agent-user.md) mounts an empty directory
  or `tmpfs` at `$HOME` and binds only the staged query folder `/work/queries`, `~/.dql/history` is
  absent from the agent's mount namespace regardless of its file mode on the host.
- **Separate `agent` OS user (Linux and macOS):** setting `chmod 0700 ~` and `chmod 0700 ~/.dql`
  blocks `agent` from traversing into `~/.dql/history` even if a future tool forgets `umask 077`.

### 2. Hide process `argv` across users / sandboxes

- **Linux `bwrap --unshare-pid --proc /proc`:** the agent sees only processes inside its own
  sandbox; host child processes never appear in `ps`.
- **Linux separate UID + `hidepid=invisible`:** mounting `/proc` with `hidepid=invisible` hides all
  `/proc/<pid>/cmdline` entries belonging to other UIDs, closing `argv` snooping on multi-user
  Linux hosts as well.
- **macOS:** note an OS limitation—macOS `ps -ax` exposes `argv` (though not `envp` across UIDs) of
  other local users' processes while they run. Eliminating the brief `-w <hex>` `argv` window on
  macOS against a `ps`-polling loop under another local UID requires [`17-fix`](17-fix-sealed-private-history-and-keychain-ffi.md)
  (`Security.framework` FFI or `/usr/bin/security -i` via `stdin`), or ensuring the keychain item is
  created once before starting the agent.

## Verification

From inside the agent shell:

1. `cat ~/.dql/history` fails with `No such file or directory` or `Permission denied`.
2. On Linux (`--unshare-pid` or `hidepid=invisible`), `ps -ef` lists only the agent's own processes.
