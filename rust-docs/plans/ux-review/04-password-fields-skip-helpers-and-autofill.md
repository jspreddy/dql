# Password fields skip the usual helpers and autofill

**Severity:** Medium

**Affected area:** Web UI `dqlrs-web/static/cache-key.js` (`field`, `paint`). The length rules live in `rust-impl/crates/dql-cli/src/key_wrap.rs` (`MIN_NEW_PASSWORD`, `check_passphrase`).

**Description:** Both inputs are created with `autocomplete="off"`. `paint` then sets the first field to `current-password` or `new-password` and leaves "Type it again" at `off`, so a password manager does not treat the pair as one new password. There is no control to show the password. The eight-character minimum appears only after submit ("Use at least 8 characters."), not next to the field. The form never mentions the 1024-byte maximum the server enforces.

This is a comparison of `feat/security` with `v-rust`.
