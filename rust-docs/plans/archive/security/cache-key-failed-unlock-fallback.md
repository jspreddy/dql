# Cache key: a failed terminal unlock leaves folders and drops caching for the run

Found in the review of the password-wrapped cache key
([`password-wrapped-cache-key.md`](../../password-wrapped-cache-key.md)). Fixed on
`security/fix-20-cache-key-review`.

## What shipped

After every command (`Session::run_command` and `meta::dispatch`), `Session::fall_back_after_failed_unlock` switches to `MemoryTableCache` when the prompt failed, and `workspace_cache::remove_if_empty` removes the empty folders. Folders are still created at attach time; cleaning them up afterwards was simpler than creating them lazily.

## The problem

In the CLI and REPL, whether to use the disk cache is decided when the connection is set up
(`Session::attach_connection_storage` in `rust-impl/crates/dql-cli/src/session.rs`). At that
point `cache_seal::disk_cache_available()` only checks whether a password *could* be asked for.
stdin is a terminal, so it says yes without prompting. The prompt itself comes later, the first
time a cache read or write needs the key. So the order is:

1. **Folders are created.** `workspace_cache::ensure_connection_dir` creates `.dqlrs-cache/`, its
   `.gitignore`, and `.dqlrs-cache/<sha256 of connection key>/`.
2. **The disk caches are attached.** That's `DiskTableCache` and the local-table store.
3. **On first use, dqlrs asks for the password.**

If that prompt fails, the key's state becomes `KeyState::Off` for the rest of the process. That
covers three wrong passwords, an empty answer, and no new password chosen in three tries. Then:

- **Empty folders stay behind.** A table-definition save also creates `definitions/`
  (`table_cache.rs`, `put_definition`) before the encrypted write fails. Nothing readable is
  written, just empty folders in the workspace.
- **Table definitions aren't cached, even in memory.** The disk cache stays attached, but every
  read fails and every write is dropped, so each table lookup goes back to DynamoDB. When nothing
  can ask for a password (piped stdin, MCP over stdio, the notebook, `DQLRS_NO_CACHE_PROMPT`),
  the session uses `MemoryTableCache` and keeps definitions for the run. A failed prompt does
  worse than never asking.
- **Local tables are unavailable** for the run, which is expected without the key.

## Impact

Low. No data leaks and nothing breaks. The costs are some empty folders in the workspace, and
extra `DescribeTable` and `ListTables` calls, plus their latency, for the rest of that session.

## The fix

1. **Fall back to memory when the key turns off.** When the terminal prompt fails, switch the
   session to the same setup the no-prompt case uses: `MemoryTableCache` and no local-table store.
   - The prompt runs deep inside a cache call, so the cache can't swap itself out. Have the
     session check the key's state after each command, and reattach when it has turned off.
     Alternatively, have `DiskTableCache` keep an in-memory layer that serves reads when the
     sealed files can't be opened.
2. **Create folders lazily.** Create the connection folder and `definitions/` on the first
   successful sealed write, not at attach time and not before the write. A failed unlock then
   leaves nothing on disk.
3. **Tie in with a REPL `.unlock` command** (the three-wrong-passwords finding). A failed unlock
   falls back to memory, and a later `.unlock` asks again and reattaches the disk caches, the way
   `POST /api/cache-key` already does for `dqlrs web`.

## Tests

- A unit test in `session.rs` that a session whose key goes `Off` after attach ends with a
  `MemoryTableCache` and no local-table store.
- A unit test that a table-definition save with no key creates no folders.
- A black-box test that answers the password prompt wrongly three times, runs two queries on
  one table, and checks the workspace has no `.dqlrs-cache/<connection>/definitions/` folder.
