# Cache key: no way to retry in the REPL after three wrong passwords

Found in the review of the password-wrapped cache key
([`password-wrapped-cache-key.md`](../../password-wrapped-cache-key.md)). Fixed on
`security/fix-20-cache-key-review`.

## What shipped

The REPL `unlock` command (`meta/lifecycle.rs`) calls `cache_seal::retry_terminal_unlock` and reattaches the disk caches. A failed prompt is now `KeyState::Failed`, separate from `Off`, so `unlock` never turns caches on where they are off on purpose. After a failed prompt the REPL prints "Caches are off for this session. Run `unlock` to try the cache key password again."

## The problem

When the CLI or REPL first needs the cache key, `terminal_unlock`
(`rust-impl/crates/dql-cli/src/cache_seal/unlock.rs`) asks for the password up to three times.
If all three are wrong, `load` returns `KeyState::Off`, and `cache_key` keeps that answer for
the rest of the process. That's deliberate: without it, every cache read would ask again.

But dqlrs never asks again at all. In a REPL session:

- **No retry.** Even once the person remembers the password, nothing in the REPL asks for it.
- **The rest of the session runs without the cache.** Queries still work, but local tables
  aren't available and no table definitions are cached. Because the disk cache stays attached,
  definitions aren't kept even in memory; that part is
  [`cache_key_failed_unlock_fallback.md`](cache-key-failed-unlock-fallback.md).
- **The only fix is quitting and restarting the REPL**, which loses its state: the connection,
  `opt` settings and the scrollback.

The same happens after "no cache key password was chosen" (three tries at a new password that
was too short or didn't match), and after pressing Enter on an empty prompt.

Query results aren't affected: the REPL keeps them in memory and never writes them to the cache.

### Where it doesn't apply

- **`dqlrs -c`** runs one command per process, so the next run asks again.
- **`dqlrs web`** never turns the key off after a wrong password. It stays `Locked`, and the page
  can retry from the unlock form or the **Cache locked** pill.

## Impact

Low to medium. Nothing leaks and no data is lost, but a long REPL session can lose its caches
to three typos, with no way back short of restarting.

## The fix: an `unlock` REPL command

REPL commands are bare words (`use`, `history`, `opt`), registered in
`rust-impl/crates/dql-cli/src/meta/mod.rs`. Add one more:

1. **`unlock`** asks for the password at the terminal, three tries, like the first prompt. If no
   wrap exists yet, it asks for a new password instead, as the first run does.
2. **On success** it sets the key to `Unlocked` and attaches the connection's disk caches again
   with `Session::attach_connection_storage`. That's the same thing `POST /api/cache-key` does
   for `dqlrs web`, so local tables and cached definitions come back without a restart.
3. **When the key is already unlocked**, it says so and changes nothing.
4. **When nothing can ask** (stdin isn't a terminal, or `DQLRS_NO_CACHE_PROMPT` is set), it
   says why and changes nothing.

### Changes in `cache_seal`

- A `retry_terminal_unlock()` that runs the same steps as `terminal_unlock` and replaces an
  `Off` state left by a failed prompt.
- Keep why the key is off, so `unlock` doesn't replace an `Off` caused by
  `DQLRS_NO_CACHE_PROMPT` or by having no terminal. For example, split `Off` into "nothing can
  ask" and "the prompt failed".

### Telling the person

When the first prompt fails, the one-time note should name the way back: for example, "caches
are off for this session; run `unlock` to try again".

### An alternative that isn't recommended

Treat a failed prompt as `Locked` instead of `Off`, and ask again on the next command that needs
the cache. That needs no new command, but it asks repeatedly in the middle of unrelated work, and
a script run from a terminal could stop at a prompt again and again.

## Tests

- A unit test that `retry_terminal_unlock` replaces an `Off` from a failed prompt, but not one
  from `DQLRS_NO_CACHE_PROMPT`.
- A unit test that `unlock` reattaches the disk caches: after it runs, the session has a
  `DiskTableCache` and a local-table store.
- A black-box test that answers the first prompt wrongly three times, runs `unlock` with the
  right password, then reads a local table.
- The REPL help and command-name completion list include `unlock`.
