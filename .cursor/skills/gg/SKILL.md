---
name: gg
description: Check out v-rust, pull the latest, fetch and prune, delete local branches that are merged and gone from origin, then show the git graph of the last 25 commits. Use when the user types gg or asks for this refresh-and-graph routine. Run only when asked.
---

# gg

From the repository, run:

```bash
.cursor/skills/gg/gg.sh
```

If the user names a commit count, pass it as the only argument, for example `.cursor/skills/gg/gg.sh 50`.

The script:

1. Stops if tracked files have uncommitted changes. Report that and the files it lists. Do not stash, commit, or discard anything.
2. Fetches with `--prune`, checks out `v-rust`, and fast-forwards it to `origin/v-rust`.
3. Deletes each local branch whose upstream is gone and whose commits are all in `origin/v-rust`. It keeps a gone branch that has commits outside `v-rust`, and lists it.
4. Runs the git-graph snapshot and prints the PNG path as its last line.

Show that PNG in the chat window, never the SVG next to it.

Reply with the script's lines above the PNG path as they are, then the PNG. Add nothing else.
