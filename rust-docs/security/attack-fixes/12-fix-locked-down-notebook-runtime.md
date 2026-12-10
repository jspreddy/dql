# 12 — Fix in `dqlrs`: a locked-down notebook runtime

Addresses [`../attacks/12-notebook-runtime-and-outputs.md`](../attacks/12-notebook-runtime-and-outputs.md).

## Goal

`dqlrs notebook` leaves no Jupyter credential, kernel key, writable startup code, terminal, or
saved output that a same-user process can use to run queries or read rows.

## Status: partly implemented

`notebook/layout.rs` (`materialize`, `write_jupyter_config`, `install_kernel_into_site_packages`)
and `notebook/args.rs` (`--save-outputs`), with a test in `notebook/layout.rs` that runs the
generated config in Python. What shipped:

- `c.ServerApp.terminals_enabled = False`.
- A `ContentsManager.pre_save_hook` that clears outputs and execution counts of code cells on
  every save and autosave, so `.ipynb` files and checkpoints never hold rows. `dqlrs notebook
  --save-outputs` leaves it out.
- `jupyter-config` is removed and recreated empty on every start. dqlrs writes nothing there,
  so anything in it was planted.
- `sitecustomize.py` and `usercustomize.py` are removed from the venv's site-packages whenever the
  kernel package is reinstalled, which happens on every start.
- The notebook home and `jupyter-runtime` are `0700`.
- **Not done.** Credentials still reach Lab through its environment, and the token and kernel
  keys are still readable by the same OS user. Kernel files are not made read-only or checked
  while Lab runs.

## Proposed change

### 1. No terminals, no credentials in JupyterLab (`notebook/layout.rs:108` `write_jupyter_config`, `notebook/mod.rs:88-115`)

- Write `c.ServerApp.terminals_enabled = False` into the generated config.
- Start `jupyter lab` with `AWS_*` removed from its environment (`cmd.env_remove` for every
  `AWS_` variable). JupyterLab does not need them; only the kernel does.
- Hand query execution to the kernel without ever sending AWS credentials to JupyterLab or a child
  process. Writing a one-time nonce into static `share/jupyter/kernels/dql-rust/kernel.json`
  would break kernel restarts and second notebooks (and leave the nonce readable on disk before the
  first kernel starts). Instead, `dqlrs notebook` itself holds the `Session` and credentials in
  non-dumpable memory (`14-fix`) and hosts the `serve` JSON-lines loop on a Unix socket inside the
  `0700` runtime directory (`<notebook_home>/run/serve.sock`), checking peer credentials
  (`SO_PEERCRED` on Linux, `LOCAL_PEERCRED` / `LOCAL_PEERPID` on macOS) to confirm the caller
  belongs to its `jupyter lab` process tree. `dql_notebook_kernel` (`kernel.py`) connects to
  `serve.sock` directly instead of spawning `dqlrs --serve`, so raw `AWS_*` keys never leave the
  non-dumpable `dqlrs notebook` parent and kernel restarts work without limit.

### 2. Strip outputs before anything is written (`write_jupyter_config`)

Add a contents-manager hook to the generated config:

```python
def _strip_dql_outputs(model, **kwargs):
    if model.get("type") == "notebook":
        for cell in model["content"].get("cells", []):
            if cell.get("cell_type") == "code":
                cell["outputs"] = []
                cell["execution_count"] = None
c.FileContentsManager.pre_save_hook = _strip_dql_outputs
```

This covers autosave and checkpoints, because both save through the contents manager. Results stay
in the browser only.

### 3. Own the config and code directories (`notebook/layout.rs` `materialize`, `notebook/venv.rs:15`)

- Clear `jupyter-config/` on every start and write only the generated files, so a planted
  `jupyter_server_config.py` there never runs.
- Verify the venv before use: record SHA-256 digests of `site-packages/dql_notebook_kernel/*.py`
  and the `venv/bin/jupyter` and `venv/bin/python` entrypoints when installing them, and refuse to
  start (or reinstall) if they differ. Refuse to start if `sitecustomize.py` or `usercustomize.py`
  appears in `site-packages`, or if any `*.pth` file in `site-packages` contains an executable
  `import ` / `import\t` line (`site.py` runs those at every Python startup).
- Create the notebook home and `jupyter-runtime/` with mode `0700`.

### 4. Bind the kernel to this server only

- Set `c.ServerApp.token` to a fresh random value per start, never written to disk except by
  Jupyter's runtime file, and set `JUPYTER_RUNTIME_DIR` inside the `0700` home.
- Use `c.KernelManager.transport = "ipc"` so kernel sockets are Unix sockets in the `0700` runtime
  directory instead of loopback TCP ports anyone can connect to.

## Tests

- Start `dqlrs notebook --no-browser` with `AWS_*` set: `/proc/<jupyter pid>/environ` holds no
  `AWS_` variable; `POST /api/terminals` answers `404`.
- Save a notebook with a DQL output through `/api/contents`: the file on disk has empty `outputs`.
- Plant `jupyter-config/jupyter_server_config.py` and restart: it is gone and did not run.

## Feasibility and residual limits

All changes are in the generated config and the launcher. They close the terminal, autosave, and
planted-code paths of `12`. The server token and kernel sockets remain readable by a same-user
process inside the `0700` directory; only isolation (`12-isolation`) removes that.
