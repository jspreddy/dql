# 17. Smaller leaks: REPL history and the keychain secret in `argv`

> **Status: partly fixed** by [`17-fix`](../attack-fixes/17-fix-sealed-private-history-and-keychain-ffi.md).
> The REPL history folder is `0700` and its file `0600`, and older ones are tightened on the next
> write, so other users cannot read it. The macOS keychain item is written with `security -i`,
> which reads the command from stdin, so the secret never appears in `ps`. **Still open:** the
> history is plaintext, so programs running as the person can still read it.

**Severity:** Low. **Found by:** both; `argv` by Claude, file modes by Cursor. **Under `aws-vault
exec`:** unchanged.

The token on terminal streams, which earlier drafts listed here, is in 01.

## REPL history in plaintext

**Found by:** both. The REPL appends every command to `~/.dql/history` (or
`$DQL_HISTORY_DIR/history`), unencrypted (`history.rs:203`). It creates the folder and file with
the process umask, typically `0755` and `0644`, so on a shared machine other users can read it too
(Cursor). Commands carry literal values from `WHERE` clauses and `INSERT`s: keys, emails, IDs.

Claude, on the release binary with umask `022`: starting the REPL created `~/.dql` as `755` and
`~/.dql/history` as `644`. Cursor drove the release binary's REPL over a PTY (`SELECT * FROM users
WHERE email = 'repl-secret@example.com';` followed by `exit;`) and confirmed `~/.dql/history`
recorded that exact query line in plaintext.

**Fix:** seal the history with the cache key and create it `0700`/`0600`, or keep it in memory
unless the person turns it on.

## The keychain secret in `argv`

**Found by:** Claude. On macOS, `keychain_store` runs `security add-generic-password … -w <hex>`
(`cache_seal.rs:549`). While it runs, the secret is in its arguments, visible to every user through
`ps`. It happens once, when the key is created.

**Fix:** write the item through the Security framework instead of the `security` CLI. The same
change allows the presence check in 03.
