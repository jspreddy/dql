# Cache key: upgrading with two different old keys loses one set of caches

Found in the review of the password-wrapped cache key
([`password-wrapped-cache-key.md`](../../password-wrapped-cache-key.md)). Fixed on
`security/fix-20-cache-key-review`.

## What shipped

Every distinct old key is wrapped in a version 2 wrap, the store's key first. `cache_seal::open_with_cache_keys` tries the older keys when the current one fails, and the table cache, web results and local tables write a file back sealed with the current key when an older key opened it. `dqlrs cache rekey` was not added.

## How someone ends up with two keys

Before the password wrap, the cache key was kept readable in the OS store, with a file in the
dqlrs config folder as the fallback. The fallback could create a second, different key while the
first one still existed:

- **macOS:** `security` lookups had a 3-second limit. A timeout counted as "keychain
  unavailable" (`keychain_unavailable`), so dqlrs fell back to `~/.config/dqlrs/cache.key` and,
  if that file didn't exist, created a new key there. That could happen over SSH, before the
  keychain was unlocked, or with a dialog left unanswered. The keychain item `dqlrs-cache-key`
  still held the first key.
- **Linux:** when `secret-tool store` failed for a new key, dqlrs fell back to the file the same
  way.

From then on, which key a run used depended on whether the store answered in time. Caches
written in each case were sealed with different keys.

## What the upgrade does

On first run, `Places::find_legacy` (`rust-impl/crates/dql-cli/src/cache_seal/unlock.rs`) looks
in the old OS store and in the old `cache.key` file:

1. If the store has a key, that key is kept.
2. The file is also read. Its key is used only if the store had none, but the file is still added
   to the list of places to clean up.
3. `create` wraps the kept key with the new password, then `Legacy::forget` deletes **both** the
   store item and the file.

When the two keys differ, the file's key is deleted without being wrapped. Every cache file
sealed with it can no longer be opened. dqlrs treats those as cache misses, and doesn't say why.

## Impact

Low to medium. It only affects people who hit the old timeout or store-failure fallback, mostly
macOS users who ran dqlrs over SSH or before unlocking the keychain.

- Only cache data is lost: table definitions, local tables, and saved web query results. No
  DynamoDB data is affected.
- Table definitions refill as dqlrs runs. **Local tables** and **saved web results** sealed with
  the lost key are gone for good.
- It's silent. Nothing tells the person that part of their cache was dropped.

## The fix: wrap every old key, not just one

Make the wrap hold the current key and any older keys, and let sealed files be opened with any of
them.

1. **Collect every distinct old key.** `find_legacy` returns all keys it finds (store and file),
   without duplicates, instead of just the first.
2. **Wrap them all.** Bump the wrap's format version. The plaintext becomes the primary key
   followed by zero or more older keys, each 32 bytes. The primary is the one used for new
   writes: the store's key, as today.
3. **Open with any wrapped key.** `cache_seal` keeps the older keys for the process. When a sealed
   file fails to open with the primary key, try the older ones before calling it a miss. When an
   older key works, write the entry back sealed with the primary key, so the older keys are used
   less over time.
4. **Say what happened.** When more than one old key is wrapped, print one line saying caches
   from both earlier keys stay readable.
5. **Retire old keys later** (optional). A `dqlrs cache rekey` command could re-seal the current
   workspace's caches with the primary key and drop older keys from the wrap. Without it, the
   older keys just stay wrapped, which costs 32 bytes each.

A version 1 wrap, holding one key, still opens. A version 2 wrap with no older keys behaves the
same as version 1.

### A simpler alternative

Keep the version 1 format, but when the two old keys differ, wrap the one that opens more of the
current workspace's cache files. That's cheaper, but it still drops one set of caches. Caches are
spread across workspaces dqlrs can't list, so it can't count them all. Wrapping every key avoids
the guess.

## Tests

- `find_legacy` with different keys in the store and the file returns both.
- A version 2 wrap round-trips a primary key and one older key; a version 1 wrap still opens.
- A cache file sealed with the older key opens after the upgrade, and is re-sealed with the
  primary key on the next write.
- With the same key in both places, the wrap holds one key and nothing is printed.
