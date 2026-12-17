#!/usr/bin/env bash
# Check out v-rust, pull it, fetch and prune, delete merged local branches, then draw the git graph.
set -euo pipefail

count=${1:-25}
root=$(git rev-parse --show-toplevel)
cd "$root"

if [ -n "$(git status --porcelain --untracked-files=no)" ]; then
  echo "Stopped: the working tree has uncommitted changes. Commit or stash them first." >&2
  git status --short --untracked-files=no >&2
  exit 1
fi

git fetch --quiet --prune --tags origin
git checkout --quiet v-rust
git merge --quiet --ff-only origin/v-rust
echo "v-rust: $(git log -1 --format='%h %s')"

deleted=()
kept=()
while IFS='|' read -r branch track; do
  [ "$branch" = "v-rust" ] && continue
  [ "$track" = "[gone]" ] || continue
  if git merge-base --is-ancestor "$branch" origin/v-rust; then
    git branch --quiet -D "$branch"
    deleted+=("$branch")
  else
    kept+=("$branch")
  fi
done < <(git for-each-ref --format='%(refname:short)|%(upstream:track)' refs/heads)

if [ ${#deleted[@]} -gt 0 ]; then
  echo "deleted (merged, gone from origin): ${deleted[*]}"
else
  echo "deleted: none"
fi
if [ ${#kept[@]} -gt 0 ]; then
  echo "kept (gone from origin, not in v-rust): ${kept[*]}"
fi
echo "local branches: $(git for-each-ref --format='%(refname:short)' refs/heads | paste -sd' ' -)"

python3 .cursor/skills/git-graph/snapshot.py -n "$count" 2>/dev/null
