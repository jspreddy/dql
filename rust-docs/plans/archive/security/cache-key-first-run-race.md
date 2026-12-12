# Cache key: two first runs at once make two keys

Found in the review of the password-wrapped cache key
([`password-wrapped-cache-key.md`](../../password-wrapped-cache-key.md)). Fixed on
`security/fix-20-cache-key-review`.

## What shipped

Creating a key runs under `cache.key.lock` (`Places::lock`, `std::fs::File::lock`), after looking for a wrap again. The new password is asked for before the lock is taken. `dqlrs web` sends `new: true` when the page is choosing a password; if a wrap exists by then, it answers `409` with state `locked`. Create-only saves were not added: every dqlrs process takes the lock, so the re-check under it is enough.

## The problem

The first time dqlrs needs the cache key and no wrap exists, it makes a key, wraps it with the
password, and saves the wrap (`create` in `cache_seal/unlock.rs`). Nothing stops two processes
from doing that at the same time.

1. A REPL and `dqlrs web` start for the first time at about the same moment.
2. Each finds no wrap, so each makes its own random key and asks for a password.
3. Each saves its wrap to the same place: the keychain item, the Secret Service item, or
   `cache.key.wrap`. The keychain store uses `add-generic-password -U` and the file uses an
   atomic rename, so the second save silently replaces the first.
4. The process whose wrap was replaced doesn't notice. It keeps its key in memory and keeps
   sealing cache files with it.
5. From the next run on, every process unlocks the surviving key. The files the losing process
   wrote can never be opened, and are treated as cache misses.

The same race happens during an upgrade. Both processes wrap the same old key, so the key itself
doesn't diverge, but both write and both delete the old copies.

The `KEY` mutex and `FILE_KEY` in `cache_seal.rs` only guard threads inside one process.

## Impact

Low. Only cache data is lost, never DynamoDB data, and the caches fill again as dqlrs runs. It
needs two first runs within the few seconds it takes to type a new password. It can also leave
someone unsure which password they set, if the two prompts got different answers.

## The fix: lock, look again, create only if missing

1. **Take a lock that works across processes** before looking for a wrap to decide whether to
   create one. Use a lock file in the dqlrs config folder, for example `cache.key.lock`:
   `flock` on Linux and macOS, `LockFileEx` on Windows. The `fs4` or `fd-lock` crate covers both.
   The OS releases the lock if the process dies, so a crash can't leave it stuck.
2. **Look for the wrap again while holding the lock.** If another process created one in the
   meantime, don't create a second. Release the lock and unlock the existing wrap instead: ask
   for "Password for the dqlrs cache key" rather than a new one.
3. **Only then create and save** the wrap, and delete the old readable copies, still holding the
   lock.
4. **Make the save create-only, as a second guard.**
   - File: create the wrap with `create_new` (fails if it exists), or link the temporary file
     into place instead of renaming over it.
   - Keychain: `add-generic-password` without `-U`, so a duplicate fails rather than replacing.
   - Secret Service: `secret-tool store` always replaces, so there the lock is the only guard.

   If a create-only save fails because a wrap now exists, treat it like step 2.

### Prompting while holding the lock

Don't hold the lock while waiting for the person to type a new password. A process left at the
prompt would block every other dqlrs process. Instead:

- Ask for the new password first, without the lock.
- Take the lock, look again, and create only if there's still no wrap.
- If a wrap appeared, tell the person another dqlrs process already set a password, and ask for
  that one.

In `dqlrs web`, the `POST /api/cache-key` handler follows the same steps. If a wrap appeared,
reply with the `locked` state so the page switches to the unlock form.

## Tests

- A unit test that runs `create` from two threads against one wrap file with the lock, and
  checks that both end with the same key.
- A unit test that a create-only save over an existing wrap fails and falls back to unlocking.
- A test that a held lock is released when its holder exits, using a child process.
