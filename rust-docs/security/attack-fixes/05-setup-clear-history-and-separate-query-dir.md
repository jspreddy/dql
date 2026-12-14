# 05 — User setup: clear cached query results and separate the `--dir` workspace

Addresses [`../attacks/05-result-cache-decryption.md`](../attacks/05-result-cache-decryption.md)
on the shipped `dqlrs` binary.

## Steps

### 1. Clear stored query results after inspecting sensitive tables

Before handing a workspace back to an agent — or before shutting down `dqlrs web` — clear the
sealed result files:

- **In the web UI:** open **Settings** (gear icon) → **Clear query history** (clears results for
  the active connection), or
- **From your terminal:** remove all cached result blobs across every connection in that workspace:
  ```bash
  rm -rf <workspace>/.dqlrs-cache/*/results
  ```

(Leaving `<workspace>/.dqlrs-cache/*/tables` preserves cached `DescribeTable` definitions while
removing all stored row payloads.)

### 2. Keep sensitive ad-hoc runs in an unsaved scratch buffer or separate folder

- `POST /api/query-results` keys disk history on `path` (`audit.dql`). Running sensitive ad-hoc
  queries in an untitled scratch buffer or in a separate human-only folder (`--dir
  ~/private-dql-scratch`) keeps `.dqlrs-cache` out of the repository folder the coding agent
  works in.
- Note that if the agent has unrestricted same-UID shell access, it can still walk `~/private-dql-scratch`
  and read `cache.key` (`03`); combine with [`05-isolation`](05-isolation-mask-workspace-cache-dir.md)
  and [`03-isolation`](03-isolation-separate-uid-and-keyring-bus.md).

## Verification

Confirm zero cached result files exist in the workspace:

```bash
find <workspace>/.dqlrs-cache -path '*/results/*' -type f 2>/dev/null
```
