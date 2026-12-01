# 12 — Fix in `dqlrs`: a locked-down notebook runtime

Addresses [`../attacks/12-notebook-runtime-and-outputs.md`](../attacks/12-notebook-runtime-and-outputs.md).

## Goal

`dqlrs notebook` leaves no Jupyter credential, kernel key, writable startup code, terminal, or
saved output that a same-user process can use to run queries or read rows.

## Proposed change

### 1. No terminals, no credentials in JupyterLab (`notebook/layout.rs:108` `write_jupyter_config`, `notebook/mod.rs:88-115`)

- Write `c.ServerApp.terminals_enabled = False` into the generated config.
- Start `jupyter lab` with `AWS_*` removed from its environment (`cmd.env_remove` for every
  `AWS_` variable). JupyterLab does not need them; only the kernel does.
- Hand credentials to the kernel without the environment. Jupyter's launcher closes inherited
  file descriptors, so a pipe from `dqlrs notebook` does not reach the kernel. Instead,
  `dqlrs notebook` keeps the credentials in memory and listens on a Unix socket inside the `0700`
  runtime directory. The kernelspec's `env` carries only the socket path and a one-time nonce
  (no secret). The kernel (`dqlrs --serve`) connects once, presents the nonce, receives the
  credentials, and makes itself non-dumpable (`14-fix`); the parent then refuses further
  connections for that nonce.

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
  when installing them, and refuse to start (or reinstall) if they differ. Refuse to start if a
  `sitecustomize.py` or `usercustomize.py` appears in `site-packages`.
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
