# The cache status stays "Cache locked"

**Severity:** High

**Affected area:** Web UI header, `dqlrs-web/static/index.html` (`#cache-lock`) and `dqlrs-web/static/cache-key.js` (`paint`). The danger dot is `.cache-lock::before` in `dqlrs-web/static/app.css`.

**Description:** The header button is written as "Cache locked" and `paint` only shows or hides it. It does not change the label when the server state is `new` (choose a first password) or `upgrade` (put an older key behind a password). Both of those are setup, not a lock. The button uses a danger-colored dot, so first-time setup looks like an error. After "Not now" the same label is the only reminder; it does not say that workspace caches stay off.

This is a comparison of `feat/security` with `v-rust`. The button is not on `v-rust`.
