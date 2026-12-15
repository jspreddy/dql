# Confirmations block the screen in the middle of a task

**Severity:** Medium

**Affected area:** Web UI `dqlrs-web/static/app.js` (`postRun`, the "New config" handler) and `dqlrs-web/static/cache-key.js`.

**Description:** The new dialogs are modal, so the page behind them cannot be used.

- Running a script that grants MCP access stops before anything runs and opens "Grant MCP read access." Declining it writes "Not run: it grants MCP read access…" into the result, so the person dismisses the dialog and then sees the refusal again.
- "New config" opens "New MCP config" over the MCP menu before a token is minted.
- The cache password dialog is modal as well. Escape is handled by a `cancel` listener that closes it, rather than by the dialog's own dismiss, and it can sit on top of the page while boot is still loading the tree.

This is a comparison of `feat/security` with `v-rust`.
