# 14 — Isolation: separate UID and isolated `/proc` so the agent cannot inspect `dqlrs`

Addresses [`../attacks/14-credentials-in-process-environment.md`](../attacks/14-credentials-in-process-environment.md).

## Boundary required

Both Linux (`/proc/<pid>/environ`, `/proc/<pid>/mem`, `ptrace`) and macOS (`ps eww` /
`KERN_PROCARGS2`, `task_for_pid`) gate process-environment and memory inspection on **matching
effective UID** (plus PID visibility). Separating the agent from `dqlrs`'s UID—or placing the agent
in its own PID namespace—blocks `14` at the kernel boundary even on an unpatched `dqlrs` binary.

## Concrete enforcement

### Linux Option A: unshared PID namespace (`bwrap --unshare-pid --proc /proc`)

When the agent runs inside Bubblewrap with `--unshare-pid --proc /proc`:

- `/proc` inside the sandbox mounts a fresh `procfs` rooted at the sandbox's PID namespace.
- Host PIDs (`aws-vault`, `dqlrs`, `jupyter`, `java`) do not exist in the sandbox's `/proc` at all;
  there is no `/proc/<dqlrs-pid>/environ` path to open and `ptrace` cannot address host PIDs.

```sh
bwrap \
  --unshare-pid --unshare-ipc --unshare-uts \
  --proc /proc --dev /dev --tmpfs /tmp \
  --ro-bind /usr /usr --ro-bind /lib /lib --ro-bind /bin /bin \
  --bind "$HOME/dql-workspace/queries" /work/queries \
  --chdir /work/queries \
  --new-session --die-with-parent \
  -- <agent-command>
```

(If `--ecs-server` is used on the host, also pair `--unshare-net` or a loopback owner rule so the
sandbox cannot dial `aws-vault`'s local ECS port even if a URI leaked.)

### Linux Option B: separate `agent` OS user + `hidepid=invisible`

1. Run `aws-vault exec -- dqlrs …` as your normal user (`uid 1000`) and run the agent as dedicated
   user `agent` (`uid 1001`). The Linux kernel unconditionally denies `uid 1001` reading
   `/proc/<uid-1000-pid>/environ` (`EACCES`).
2. Mount `/proc` with `hidepid=invisible` (`hidepid=2`) so `agent` cannot even see `aws-vault` or
   `dqlrs` command lines in `ps`:
   ```fstab
   proc /proc proc defaults,nosuid,nodev,noexec,hidepid=invisible 0 0
   ```

### macOS: separate `agent` OS user

Run `aws-vault exec -- dqlrs …` under your primary macOS account and run the coding agent as a
separate standard user (`agent`, `sudo -u agent -i`). On macOS, `sysctl KERN_PROCARGS2` (`ps eww` /
`ps -E`) refuses to return environment variables of processes owned by a different UID, and
`task_for_pid` denies cross-UID attach.

## Verification

While `aws-vault exec <profile> -- dqlrs web` is running on the host, run inside the agent shell:

1. Linux: `grep -rn AWS_SECRET_ACCESS_KEY /proc/*/environ 2>/dev/null` returns nothing.
2. macOS: `ps eww -A | grep AWS_` returns nothing.
