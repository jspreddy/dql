# 06 — Isolation: confine agent `.dql` writes to a staging directory; mount human queries read-only

Addresses [`../attacks/06-query-file-poisoning.md`](../attacks/06-query-file-poisoning.md).

## Goal

Prevent an agent (whether via MCP file tools or direct shell writes) from silently appending to,
racing, or poisoning existing human-trusted `.dql` files that the person routinely executes.

## Concrete filesystem layout

Split the `--dir` workspace into two subdirectories with distinct OS permissions or sandbox bind
mounts:

```text
<workspace>/
  trusted/        # owned by person (0755, files 0644); mounted :ro for the agent
  agent-drafts/   # writable by the agent (or pointed to by a separate MCP --dir)
```

### 1. Separate `--dir` or read-only bind mounts

- **With a sandboxed shell agent (`bwrap` / Docker):** bind-mount `<workspace>` read-only
  (`--ro-bind "$WORKSPACE" "$WORKSPACE"`) and bind-mount only `<workspace>/agent-drafts` read-write
  (`--bind "$WORKSPACE/agent-drafts" "$WORKSPACE/agent-drafts"`).
- **Against MCP `update_query_file` on `dqlrs web --mcp` (which runs as the person's UID):** on the
  shipped binary, `dqlrs web` writes with the person's permissions. Setting `chmod 0444
  <workspace>/trusted/*.dql` and `chmod 0555 <workspace>/trusted` makes `fs::write` in
  `write_text_unlocked` (`web/files.rs:455`) as well as `fs::rename`/`fs::remove_file` fail with
  `Permission denied` if an MCP tool (or `/api/move` / `/api/delete`) attempts to overwrite or
  replace a locked human query file.

### 2. Human promotion workflow

1. The agent writes candidate queries only under `agent-drafts/`.
2. The person reviews `agent-drafts/<name>.dql` (never running `agent-drafts/` via **Run folder**),
   and copies vetted queries into `trusted/` (`chmod 0444`).
3. Once inside `trusted/` with write bits cleared (`0444`), neither the sandboxed agent nor MCP
   `update_query_file` can swap the query between review and execution.
