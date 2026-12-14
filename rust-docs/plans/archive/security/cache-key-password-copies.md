# Cache key: copies of the web unlock password are not wiped

Found in the review of the password-wrapped cache key
([`password-wrapped-cache-key.md`](../../password-wrapped-cache-key.md)). Fixed on
`security/fix-20-cache-key-review`.

## What shipped

`POST /api/cache-key` parses its body straight into `UnlockBody { password: Zeroizing<String> }` (the `zeroize` crate's `serde` feature), and the request loop zeroes `Incoming.body` after the request. Bytes the `BufReader` read ahead into its own buffer are not wiped; it has no API for that.

## The problem

When the `dqlrs web` unlock form is submitted, `POST /api/cache-key` handles the password in
`cache_key_unlock` (`rust-impl/crates/dql-cli/src/web/server.rs`). The password passes through
three copies:

1. **The raw request body.** `Incoming.body` is a `Vec<u8>` holding `{"password":"…"}` as it
   arrived.
2. **The parsed JSON.** `parse_json` turns the body into a `serde_json::Value`, which holds the
   password as an ordinary `String`.
3. **The copy that is used.** `.to_string()` copies it into a `Zeroizing<String>`, which is passed
   to `cache_seal::unlock_with_password`.

Only copy 3 is overwritten with zeros when it's dropped. Copies 1 and 2 are freed, and freeing
memory doesn't erase it, so the password stays in the process's memory until the allocator
reuses that memory.

## Impact

Low. Reading those freed copies takes the ability to read dqlrs's memory: a debugger,
`/proc/<pid>/mem`, or a core dump. Anything that can do that can already read the unlocked cache
key, which is what the password protects.

The leftovers still matter in two places, because they hold the password itself, and people
reuse passwords:

- **Core dumps and crash reports**, which are written to disk and sometimes sent elsewhere.
- **Swap and hibernation files**, which can keep the password on disk after dqlrs exits.

## What is already fine

- **The terminal prompt.** `key_wrap::prompt` wraps the `String` from `rpassword` in
  `Zeroizing` straight away. `rpassword` reads into its own buffer and returns that buffer, so no
  extra copy is left behind.
- **Ctrl-C at the terminal prompt.** `rpassword` 7.5 switches off the terminal's own Ctrl-C
  handling while it reads. When Ctrl-C is pressed, it puts the terminal back before ending the
  process, so echo isn't left off. An earlier review note said otherwise; that was wrong.
- **The key itself.** `key_wrap::open` wipes the derived key and the decrypted buffer.

## The fix

1. **Parse into a struct that wipes itself.** Deserialize the body into
   `struct Unlock { password: Zeroizing<String> }` instead of a `Value`. That needs the `zeroize`
   crate's `serde` feature. The parsed copy is then wiped when it's dropped, and step 3's extra
   copy goes away.
2. **Wipe the raw body.** Zero `Incoming.body` once the handler has parsed it, for example by
   giving `dispatch_post` the body mutably for this route, or by zeroing it in the request loop
   after any `POST /api/cache-key`.
3. **Check the read buffer.** If the HTTP reader keeps a larger buffer that the body is copied
   out of, zero that buffer too for this route.

## Tests

- A unit test that `cache_key_unlock` leaves the request body zeroed after it runs.
- A unit test that the `Unlock` struct parses the same JSON the page sends, and rejects bodies
  without a string `password`.
