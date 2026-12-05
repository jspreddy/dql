# 05 — Isolation: mask `<workspace>/.dqlrs-cache` from the agent's filesystem view

Addresses [`../attacks/05-result-cache-decryption.md`](../attacks/05-result-cache-decryption.md).

## Requirement

Even if the coding agent must share `<workspace>` with `dqlrs web` so both sides see `.dql` query
files, the agent has **no** reason to read `<workspace>/.dqlrs-cache`. Hiding `.dqlrs-cache` (in
addition to hiding `cache.key` in [`03-isolation`](03-isolation-separate-uid-and-keyring-bus.md))
ensures the ciphertexts themselves are unreachable to the agent and cannot be copied between
connection directories.

## Concrete isolation patterns

### 1. Linux mount namespace (`bubblewrap` / rootless Docker / Podman)

Overlay `<workspace>/.dqlrs-cache` with an empty `tmpfs` (or read-only empty directory) inside the
agent container while leaving `<workspace>/*.dql` bind-mounted:

- **`bubblewrap`:**
  ```bash
  mkdir -p "$WORKSPACE/.dqlrs-cache"
  bwrap … \
    --bind "$WORKSPACE" "$WORKSPACE" \
    --tmpfs "$WORKSPACE/.dqlrs-cache" \
    -- <agent-command>
  ```
- **Docker / Podman:**
  ```bash
  docker run --rm -it \
    -v "$WORKSPACE:/workspace" \
    --tmpfs /workspace/.dqlrs-cache:ro,size=64k \
    <agent-image>
  ```

`dqlrs web` on the host continues reading and writing the real `$WORKSPACE/.dqlrs-cache`, while
the agent sees an empty directory inside `/workspace/.dqlrs-cache`.

### 2. Separate OS user (`dql-agent`) on macOS and Linux

`query_cache::restrict_query_dirs` and `cache_seal::write_private` already set `0700` on cache
directories and `0600` on `query_result_<ms>.json` files. Verify the top-level
`<workspace>/.dqlrs-cache` directory is also `0700` owned by the person's UID:

```bash
mkdir -p "$WORKSPACE/.dqlrs-cache"
chmod 0700 "$WORKSPACE/.dqlrs-cache"
```

When the coding agent runs as `dql-agent` (sharing `<workspace>` via a group ACL for `.dql` files),
`0700` on `.dqlrs-cache` blocks `dql-agent` from listing or reading any cached result file.
