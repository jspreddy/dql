# 12 — User setup: run the notebook without leaving credentials or outputs behind

Addresses [`../attacks/12-notebook-runtime-and-outputs.md`](../attacks/12-notebook-runtime-and-outputs.md)
on the shipped binary, until `12-fix` lands.

## Before starting

1. **Do not use the notebook while an agent runs as you.** Every hole in `12` needs only a
   same-user process. If an agent with shell tools is active, use `dqlrs web` instead.
2. **Never start it under `aws-vault exec` while untrusted code runs.** JupyterLab and its
   terminals inherit the credentials. If you must, use a short session:
   `aws-vault exec --duration=15m <profile> -- dqlrs notebook --no-browser`.

## While it runs

3. **Do not open Jupyter terminals.** And close the notebook server (`Ctrl-C` twice) as soon as you
   are done; the runtime files and the kernel stay usable until it stops.
4. **Turn autosave off for the session.** In JupyterLab: Settings → Autosave Documents, uncheck.
   Then results stay in the browser until you choose to save.

## Before saving or committing

5. **Clear outputs before saving.** Edit → Clear Outputs of All Cells, then save. Or strip them
   from the command line with the `jupyter` binary inside `dqlrs notebook`'s managed venv (a
   standalone `dqlrs` install does not put `jupyter` on `PATH`). The paths below use the default
   notebook home, `~/.local/share/dqlrs/notebook`; if you set `DQLRS_NOTEBOOK_HOME`, use that
   folder instead:

```bash
~/.local/share/dqlrs/notebook/venv/bin/jupyter nbconvert --clear-output --inplace notebook.ipynb
```

6. **Delete checkpoints** in the notebook folder: `.ipynb_checkpoints/` holds earlier saves,
   outputs included.
7. **Check the notebook home for planted files** after any session where an agent had a shell:

```bash
ls -la ~/.local/share/dqlrs/notebook/jupyter-config/
ls ~/.local/share/dqlrs/notebook/venv/lib/python*/site-packages/ | grep -E "customize"
grep -rn '^import[[:space:]]' ~/.local/share/dqlrs/notebook/venv/lib/python*/site-packages/*.pth 2>/dev/null
```

Anything you did not put there should be deleted, and the venv rebuilt (remove `venv/`; `dqlrs
notebook` recreates it).

## Limits

These steps reduce what is left behind. The live server token and kernel keys are readable for as
long as the notebook runs; `12-isolation` is the only full answer while an agent has a shell.
