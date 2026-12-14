# 12. Notebook: Jupyter tokens, kernel keys, mutable kernel code, and autosaved outputs

> **Status: partly fixed** by [`12-fix`](../attack-fixes/12-fix-locked-down-notebook-runtime.md).
> Routes 3 and 5 are closed: Lab's terminals are off, and saves and autosaves drop cell outputs
> (`--save-outputs` keeps them). For route 4, each start empties `jupyter-config` and removes
> `sitecustomize.py` and `usercustomize.py` from the venv, and the notebook folder and its runtime
> folder are `0700`. **Still open:** routes 1 and 2. The server token and kernel keys are files
> the person's OS user can read, and an agent running as that user can use them. Kernel code can
> still be edited while Lab is running.

**Severity:** High. **Found by:** both; mutable kernel code by Cursor. **Needs:** a shell as the
person's OS user, or workspace read access for the autosaved outputs. **Under `aws-vault exec`:**
worse. JupyterLab, its kernels, and its terminals inherit the credentials.

## What happens

`dqlrs notebook` runs JupyterLab on `127.0.0.1` with `JUPYTER_RUNTIME_DIR` set to
`~/.local/share/dqlrs/notebook/jupyter-runtime`.

1. **Server token** (both): `jpserver-<pid>.json` holds the URL and `token`. With it, an agent uses
   Jupyter's API to run DQL in a kernel. `jupyter server list` prints the same.
2. **Kernel keys** (both): `kernel-<id>.json` holds the ZeroMQ ports and HMAC `key`. A client
   attaches to the person's running kernel and executes cells. The kernel runs `dqlrs --serve`
   over stdio and executes each cell as `{"op":"exec","dql":…}`.
3. **Terminals with credentials** (both): under `aws-vault exec … -- dqlrs notebook`, JupyterLab
   holds the credentials, and every terminal it opens inherits them. With the server token, an
   agent opens one through `/api/terminals` and runs `env` or `aws`.
4. **Mutable notebook environment and config** (Cursor): on every `dqlrs notebook` launch, the
   binary overwrites `<notebook_home>/src/dql_notebook_kernel/*.py`,
   `<notebook_home>/venv/lib/python*/site-packages/dql_notebook_kernel/*.py`,
   `<notebook_home>/share/jupyter/kernels/dql-rust/kernel.json` (pinning `DQLRS_BIN` to
   `current_exe()`), and `<notebook_home>/jupyter_server_config.py`. However, `venv::ensure_jupyter`
   reuses `<notebook_home>/venv` once `jupyterlab`, `ipykernel`, and `jupyter_client` import, and
   `notebook::run` exports `JUPYTER_CONFIG_DIR=<notebook_home>/jupyter-config`, which `materialize`
   creates with `create_dir_all` and never clears. Planting
   `<notebook_home>/jupyter-config/jupyter_server_config.py` or
   `<notebook_home>/venv/lib/python*/site-packages/sitecustomize.py` (or editing
   `site-packages/dql_notebook_kernel/*.py` while Jupyter is already running) executes agent code
   inside the `aws-vault`-credentialed `dqlrs notebook` process tree.
5. **Autosaved outputs** (both): the kernel returns rows as `text/plain` and `text/html`.
   JupyterLab autosaves every two minutes by default, outputs included, into `.ipynb` and
   `.ipynb_checkpoints/` in the notebook folder, in plaintext. The person did not save those rows.

## Code

- `rust-impl/crates/dql-cli/src/notebook/mod.rs:44-66, 88-115`: startup materialization,
  `JUPYTER_CONFIG_DIR`, and the `jupyter lab` command and environment.
- `notebook/layout.rs` `materialize`, `refresh_kernelspec`, `install_kernel_into_site_packages`,
  `:108` `write_jupyter_config`; `notebook/venv.rs` `ensure_jupyter`.
- The Jupyter server config is generated from a string in `write_jupyter_config` (loopback only,
  no autosave or output settings). `build.rs` embeds only the kernel package
  (`notebook/src/dql_notebook_kernel`) and the example notebook; the repository's
  `notebook/jupyter_server_config.py` is not in the binary.

## Reproduced

Cursor, on the standalone `dqlrs` binary:

- **Startup overwrite vs. persistence** (`dqlrs notebook --dry-run` against an isolated
  `DQLRS_NOTEBOOK_HOME`): `src/dql_notebook_kernel/kernel.py` and root `jupyter_server_config.py`
  were overwritten on startup, while planted `jupyter-config/jupyter_server_config.py` and
  `venv/lib/python*/site-packages/sitecustomize.py` survived untouched.
- **Live server token, ZeroMQ kernel key, terminals, and checkpoints** (`dqlrs notebook
  --no-browser` started with `aws-vault`-style `AWS_*` variables): `<notebook_home>` and
  `jupyter-runtime/` were created `0755`, with `jpserver-<pid>.json` and `kernel-<id>.json` at
  `0600`. Using the token from `jpserver-<pid>.json` started a `dql-rust` kernel (`POST
  /api/kernels`); `BlockingKernelClient` attached directly to `kernel-<id>.json` over ZeroMQ
  (without the HTTP token), ran `SCAN`, and received the rows as `text/plain` and `text/html`.
  `POST /api/terminals` (`200`) and `/terminals/websocket/1` opened a shell that echoed the
  inherited `AWS_ACCESS_KEY_ID` and `AWS_SESSION_TOKEN` verbatim. Saving a notebook and checkpoint
  via `/api/contents` left cell `outputs` in plaintext in both `.ipynb` and `.ipynb_checkpoints/`.

## Fix

- Strip outputs before writing notebooks (a `pre_save_hook`), or turn autosave off for DQL
  notebooks and say so (both).
- Turn off Jupyter terminals (`c.ServerApp.terminals_enabled = False`); keep `AWS_*` out of
  JupyterLab and pass credentials to the kernel over a pipe; make the kernel non-dumpable (14)
  (Claude).
- Install kernel code read-only, or verify it before start (Cursor).
- `0700` on the notebook root and runtime folder (both). That only stops other users; the rest
  needs the agent-identity separation in the README.
