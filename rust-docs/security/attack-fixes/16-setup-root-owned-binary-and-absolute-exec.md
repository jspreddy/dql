# 16 — User setup: install `dqlrs` root-owned in `/usr/local/bin` and invoke both `aws-vault` and `dqlrs` by absolute path

Addresses [`../attacks/16-binary-and-startup-file-shadowing.md`](../attacks/16-binary-and-startup-file-shadowing.md).

## What you can do today

### 1. Move `dqlrs` (and `aws-vault`) to a root-owned directory

Do not run `dqlrs` from `~/.local/bin/dqlrs` or `~/.cargo/bin/dqlrs`, where any process running as
your user can overwrite or wrap the binary. Install it owned by `root` with mode `0755`:

```sh
# Linux
sudo install -o root -g root -m 0755 ~/.local/bin/dqlrs /usr/local/bin/dqlrs
rm -f ~/.local/bin/dqlrs

# macOS
sudo install -o root -g wheel -m 0755 ~/.local/bin/dqlrs /usr/local/bin/dqlrs
rm -f ~/.local/bin/dqlrs
```

Check `aws-vault` as well (`command -v aws-vault`): if it lives in a user-writable Homebrew prefix
on Apple Silicon (`/opt/homebrew/bin/aws-vault` is owned by your user!), install a root-owned copy
into `/usr/local/bin/aws-vault` (`root:wheel`, `0755`, with `/usr/local/bin` `root:wheel` `0755`)
or use the signed `/Applications` `.dmg` install.

### 2. Invoke absolute paths with a sanitized `PATH`

Until [`16-fix`](16-fix-absolute-helper-paths-and-clean-spawns.md) ships, `dqlrs` resolves
`security` / `secret-tool` via `PATH` at startup. Run `aws-vault` and `dqlrs` by full path with a
system-only `PATH` so user directories (`~/.local/bin`, `./bin`) cannot shadow either `dqlrs` or
its helpers:

```sh
env PATH=/usr/local/bin:/usr/bin:/bin \
  /usr/local/bin/aws-vault exec --no-session --duration=15m prod-ro -- \
  /usr/local/bin/dqlrs web --mcp --dir "$HOME/dql-workspace/queries"
```

### 3. Mark shell startup files immutable if an agent runs on the same account

If you run a shell-capable coding agent under your own OS user without a sandbox, lock your shell
rc files with OS-level immutability flags so the agent cannot append aliases or `PATH` hooks
without `sudo` (Linux) or physical confirmation:

```sh
# Create missing Zsh files directly (Zsh reads all four in order).
touch ~/.zshenv ~/.zprofile ~/.zshrc ~/.zlogin

# In Bash, login shells read ONLY the first existing file among ~/.bash_profile,
# ~/.bash_login, and ~/.profile — creating an empty ~/.bash_profile shadows an
# existing ~/.profile. Seed missing Bash login files to source ~/.profile first:
touch ~/.bashrc ~/.profile
for f in ~/.bash_profile ~/.bash_login; do
  [ -e "$f" ] || printf '%s\n' '[ -f ~/.profile ] && . ~/.profile' > "$f"
done

# Linux (requires root to clear)
sudo chattr +i ~/.bashrc ~/.bash_profile ~/.bash_login ~/.profile ~/.zshenv ~/.zprofile ~/.zshrc ~/.zlogin

# macOS (user immutable flag; combine with separate UID in 16-isolation for full enforcement)
chflags uchg ~/.zshenv ~/.zprofile ~/.zshrc ~/.zlogin ~/.bashrc ~/.bash_profile ~/.bash_login ~/.profile
```

*(Note: on macOS, a same-UID process can run `chflags nouchg` itself; only root `chflags schg` or
running the agent under a separate user in [`16-isolation`](16-isolation-immutable-home-and-separate-agent-user.md)
cannot be undone by the agent.)*

## Verification

```sh
ls -ld /usr/local/bin /usr/local/bin/dqlrs /usr/local/bin/aws-vault
```

Every path listed should be owned by `root` and lack group/other write bits (`drwxr-xr-x` /
`-rwxr-xr-x`).
