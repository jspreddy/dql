# 05 — Fix in `dqlrs`: keep query results in memory by default; relocate and bind opt-in disk cache

Addresses [`../attacks/05-result-cache-decryption.md`](../attacks/05-result-cache-decryption.md).

## Status: implemented (section 1)

`web/query_cache.rs`, `web/server.rs`, `args.rs`, `lib.rs`, with tests in `web/query_cache.rs`,
`web/server.rs`, and `dqlrs-web/playwright/tests/results-memory.spec.js`. What shipped, and where
it differs from the proposal below:

- **Results live in memory by default.** `query_cache::Memory` holds them per connection and
  query file, 50 per file, with the same ids and routes as the files did, so History, the
  Structure tab, and the clear actions work unchanged. A page reload still shows them; they go
  when the server exits.
- **`dqlrs web --persist-results`** keeps the sealed files in
  `<workspace>/.dqlrs-cache/<connection>/results/`, as before.
- **Leftover results are removed.** A start without `--persist-results` deletes every
  connection's `results/` folder in the workspace and says how many files had results. The table
  cache and local table definitions stay.
- **Not done (section 2):** persisted results stay in the workspace rather than `~/.cache`, and
  sealing still uses no associated data, so a persisted file can be copied between connection
  folders. Both matter only with `--persist-results`.

## Goal

Stop writing row payloads that the person viewed in `dqlrs web` onto disk by default, so neither
offline `AES-256-GCM` decryption with `cache.key` nor starting a second `dqlrs web` on the
workspace reveals ungranted rows.

## Proposed change

### 1. Memory-only result history by default (`web/server.rs`, `web/query_cache.rs`)

`WebState` already maintains `held_results` (`web/server.rs:2215`), a 50-entry in-memory ring of
recent results used by `result_structure` (`:2178`).

- Make `GET /api/query-results?path=<file>.dql` and `POST /api/query-results` (`web/server.rs:837,
  1310`) read and write an in-memory per-path ring buffer (`MAX_RESULTS = 50`) inside `WebState`
  instead of writing `<workspace>/.dqlrs-cache/<conn>/results/…/query_result_<ms>.json`.
- Gate disk result persistence behind an explicit `--persist-results` CLI flag (default: off),
  clearly documented as writing sealed row history to disk.
- Table-definition caching (`TableMeta` in `table_disk`: table names, keys, and index definitions)
  contains only metadata already permitted to MCP agents and can remain enabled.

### 2. Harden opt-in `--persist-results` when enabled (`workspace_cache.rs`, `cache_seal.rs`)

For users who explicitly opt into `--persist-results`:

1. **Move cache storage out of `--dir`:** store caches under the OS cache directory
   (`~/.cache/dqlrs/<workspace-sha256>/<conn-sha256>/results`, mode `0700`/`0600`) rather than
   `<workspace>/.dqlrs-cache`, so workspace mounts given to coding agents never carry sealed row
   blobs.
2. **Bind AAD and connection context (`cache_seal.rs:306`):** pass
   `aad = format!("{connection_key}\0{relative_path}")` into `Aes256Gcm::encrypt` / `decrypt` so
   ciphertext files cannot be transplanted across connection folders (for example copying an
   STS-keyed result blob into `.dqlrs-cache/<sha256("unknown")>/` to let an uncredentialed second
   server decrypt and display it!).

## Feasibility and residual limits

- **UX impact:** within a running `dqlrs web` session, query history and the Structure tab work
  identically from RAM; history simply clears when `dqlrs web` exits, matching temp tables and MCP
  grants.
- **What it closes:** `05` completely when `--persist-results` is off (the default). Notice the
  transplant attack noted in (2) above: today, because `cache_seal::seal` passes empty AAD, an
  agent without `cache.key` read code could copy a sealed `query_result_<ms>.json` from an STS
  folder into `sha256("unknown")` and have a second uncredentialed `dqlrs web` decrypt it! Memory
  default + AAD binding closes both.
