# Cache errors say the wrong thing

**Severity:** High

**Affected area:** Web UI `dqlrs-web/static/cache-key.js`; CLI `rust-impl/crates/dql-cli/src/cache_seal.rs` and `rust-impl/crates/dql-cli/src/cache_seal/unlock.rs`; REPL note in `rust-impl/crates/dql-cli/src/meta/mod.rs`.

**Description:** Several messages describe a different outcome from the one the person gets.

- The web form's fallback is "That password didn't unlock the cache." It is also used when the form is creating or upgrading a password, and when the request fails with no message. Those cases are not a wrong password for an existing cache.
- The upgrade text says "The caches you have stay readable." That is true only after a password is saved. "Not now" leaves the existing caches unreadable for the session. The terminal warning before a new password says the same thing, then a failed prompt turns the caches off.
- After a failed terminal prompt, `cache_seal.rs` warns that caches are off "for this run." The next line tells the person to run `unlock` to try again in this session. "This run" sounds final and disagrees with the recovery.

This is a comparison of `feat/security` with `v-rust`.
