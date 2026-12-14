# 12 — Isolation: the agent cannot reach the notebook home, runtime, or ports

Addresses [`../attacks/12-notebook-runtime-and-outputs.md`](../attacks/12-notebook-runtime-and-outputs.md).

## Goal

The notebook's credentials are files and sockets owned by the person. Isolation keeps an agent from
reading those files, writing the startup code, connecting to the sockets, or reading saved
notebooks.

## What the agent must not reach

| Resource | Why |
| --- | --- |
| `~/.local/share/dqlrs/notebook/` (read and write) | `jupyter-runtime/jpserver-*.json` (server token), `kernel-*.json` (kernel keys), `jupyter-config/`, and `venv/` (planted code) |
| Jupyter's HTTP port and kernel ZeroMQ ports on loopback | Running cells and opening terminals |
| The notebook folder's `.ipynb` and `.ipynb_checkpoints/` | Saved outputs |
| `/proc/<pid>` of `jupyter-lab` and the kernel | Inherited `AWS_*` (`14`) |

## How

- **Separate OS user** for the agent (`03-isolation`). The notebook home is in the person's home
  with `0700` on `~/.local/share/dqlrs` and the notebook folder. Linux `hidepid=2` on `/proc`
  stops the agent from listing or reading the person's processes.
- **Or a sandbox** (`bwrap`, a container, macOS `sandbox-exec`) that does not mount
  `~/.local/share/dqlrs` or the notebook folder at all, and has no route to the host's loopback.
- **Kernel transport over IPC** (`12-fix` section 4): with Unix sockets inside the `0700` runtime
  directory, there are no loopback ports to block.

## Keep notebooks out of shared workspaces

Run `dqlrs notebook` from a folder that is not part of any agent's workspace, so saved notebooks are
never in a directory the agent reads, even without output stripping.

## Limits

With the agent in a different identity and no loopback route, every path in `12` is closed. Inside
one identity, nothing short of `12-fix` plus not running agents alongside the notebook helps.
