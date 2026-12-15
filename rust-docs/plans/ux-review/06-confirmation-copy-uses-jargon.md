# Confirmation copy uses jargon

**Severity:** Medium

**Affected area:** Web UI `dqlrs-web/static/app.js` (`postRun`, `paintMcpConfig`) and `dqlrs-web/static/index.html` (`#mcp-pop-hidden`). The AWS note is `EXPOSURE_HINT` in `rust-impl/crates/dql-cli/src/web/environment.rs`.

**Description:** The grant dialog says "grants MCP read access" and "Check who wrote the GRANT" without saying, in plain language, that an agent will be allowed to read every row of the named tables. The button is "Run and grant."

The MCP menu, when it cannot show the config, says "dqlrs keeps only a hash of the token." The exposure note is one long sentence about AWS credentials, grants, the MCP switch, and `aws-vault exec`. A person deciding whether to turn agents on has to parse that before the action is clear.

This is a comparison of `feat/security` with `v-rust`.
