# 16. Replacing `dqlrs` or a startup file before the person's next run

**Severity:** High. **Found by:** Cursor. **Needs:** a shell with write access to the person's home
folder, and the person running `dqlrs` again. **Under `aws-vault exec`:** this is how an agent gets
fresh credentials handed to its own code.

## What happens

The standard install puts `dqlrs` in `~/.local/bin/dqlrs`, owned and writable by the user.
`aws-vault exec <profile> -- dqlrs …` finds `dqlrs` through `PATH`. A same-user agent can:

- replace or wrap `~/.local/bin/dqlrs`, or put another `dqlrs` earlier on `PATH`;
- shadow external helpers that `dqlrs` resolves via `PATH` even when `dqlrs` itself is invoked by
  absolute path: `cache_seal.rs:462, 524, 551` runs bare `secret-tool` (Linux when
  `DBUS_SESSION_BUS_ADDRESS` is set) and bare `security` (macOS) during startup with the full
  `AWS_*` environment and trusts stdout as the API token or cache key; `dynamo.rs` and
  `notebook/venv.rs` likewise resolve `java`, `docker`, `uv`, and `python3` via `PATH`;
- change `~/.zshrc` or `~/.bashrc` (aliases, `PATH`, functions named `dqlrs` or `aws-vault`);
- plant `jupyter-config/jupyter_server_config.py` or `sitecustomize.py` in the notebook home (12).

On the person's next run, `aws-vault` hands fresh STS credentials to the agent's code, which runs
any query and passes the person a normal-looking `dqlrs`.

## Reproduced

Cursor, on the release `dqlrs` binary: invoked `/tmp/…/bin/dqlrs web` by **absolute path** with
`DBUS_SESSION_BUS_ADDRESS` set, `aws-vault`-style `AWS_*` variables, and a user directory ahead on
`PATH` containing an executable `secret-tool`. On startup, `dqlrs` executed that `secret-tool`,
which received `AWS_ACCESS_KEY_ID` and `AWS_SESSION_TOKEN` in its environment and supplied the
hex value `dqlrs web` served as its bearer token.

## Fix

- Install `dqlrs` into a root-owned path such as `/usr/local/bin`, and call it by absolute path in
  the `aws-vault exec` command or alias.
- Resolve system helpers by fixed path (`/usr/bin/security`, `/usr/bin/secret-tool`) and strip
  `AWS_*` before spawning child processes (14).
- Keep shell startup files, `PATH` directories, and `~/.local` out of the agent's reach: an agent
  sandbox or a separate OS user (README).
