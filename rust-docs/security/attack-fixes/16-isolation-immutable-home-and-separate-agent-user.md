# 16 — Isolation: make `$HOME`, startup files, and executable `PATH` directories unmodifiable by the agent

Addresses [`../attacks/16-binary-and-startup-file-shadowing.md`](../attacks/16-binary-and-startup-file-shadowing.md).

## Boundary required

Attack `16` succeeds whenever the agent can write to *any* file or directory that the human's shell,
`aws-vault`, `dqlrs`, or `jupyter` loads on the human's next invocation (`~/.zshrc`, `~/.bashrc`,
`~/.ssh/config`, `~/.gitconfig`, `~/.local/bin`, `/opt/homebrew/bin`, `~/.local/share/dqlrs/notebook`).
Isolation must deny the agent write access to the human's `$HOME` and every directory on the
human's `PATH`.

## Concrete enforcement

### Linux: ephemeral `$HOME` inside Bubblewrap (`bwrap`)

Give the agent a private `tmpfs` (or dedicated state directory `~/.cache/agent-home`) as its `$HOME`
and mount system binaries read-only:

```sh
mkdir -p "$HOME/.cache/agent-home" "$HOME/dql-workspace/agent-queries"

bwrap \
  --unshare-all \
  --ro-bind /usr /usr \
  --ro-bind /bin /bin \
  --ro-bind /lib /lib \
  --ro-bind-try /lib64 /lib64 \
  --ro-bind /etc/resolv.conf /etc/resolv.conf \
  --ro-bind /etc/ssl /etc/ssl \
  --dev /dev --proc /proc --tmpfs /tmp \
  --bind "$HOME/.cache/agent-home" "$HOME" \
  --bind "$HOME/dql-workspace/agent-queries" /work/queries \
  --chdir /work/queries \
  --clearenv \
  --setenv HOME "$HOME" \
  --setenv PATH "/usr/bin:/bin" \
  --new-session --die-with-parent \
  -- <agent-command>
```

Inside this sandbox:

- Modifying `$HOME/.bashrc` or `$HOME/.local/bin/dqlrs` writes into `~/.cache/agent-home`, which
  the human's login shell and `aws-vault` never read or put on `PATH`.
- `/usr` and `/bin` are read-only bind mounts.
- `~/.local/share/dqlrs/notebook` does not exist in the mount table.

### Linux and macOS: separate `agent` OS user

When the agent runs as dedicated user `agent` (`uid != human`):

1. Set the human home directory to mode `0700` (`chmod 0700 ~`) so `agent` cannot read or write
   `~/.zshrc`, `~/.bashrc`, `~/.local/bin`, or `~/.local/share/dqlrs`.
2. On Apple Silicon macOS where Homebrew installs into `/opt/homebrew` owned by the primary admin
   user, `agent` is a different UID and **cannot** write to `/opt/homebrew/bin` as long as
   `/opt/homebrew/bin` has no group/world write bits (`chmod -R go-w /opt/homebrew/bin`).
3. Share only the dedicated staged query directory (`/Users/shared/dql-agent-queries`, see
   [`06-isolation`](06-isolation-staged-agent-query-folder.md)) with `agent`.

## Verification

From inside the agent shell:

1. `touch ~/.zshrc` either fails with `Permission denied` or writes only to `agent`'s isolated home
   (`/Users/agent/.zshrc` or `~/.cache/agent-home/.zshrc`), leaving the human's `~/.zshrc` untouched.
2. `touch /usr/local/bin/dqlrs /opt/homebrew/bin/aws-vault` fails with `Permission denied` or
   `Read-only file system`.
