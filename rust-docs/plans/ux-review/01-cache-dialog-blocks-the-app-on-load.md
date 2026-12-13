# The cache password dialog blocks the app on load

**Severity:** High

**Affected area:** Web UI, `dqlrs-web/static/cache-key.js` (`startCacheKey`), opened from `dqlrs-web/static/app.js` during `boot`.

**Description:** On `feat/security`, `dqlrs web` asks for the cache password in the page, not at the terminal. The first `GET /api/cache-key` that returns `locked`, `new`, or `upgrade` calls `dialog.showModal()` immediately. The dialog covers the editor, the file tree, and Run, and it takes keyboard focus. The caches are optional — the dialog has "Not now" — but the person cannot use the page until they answer. Reloading the page opens the dialog again.

This is a comparison of `feat/security` with `v-rust`. The dialog is not on `v-rust`.
