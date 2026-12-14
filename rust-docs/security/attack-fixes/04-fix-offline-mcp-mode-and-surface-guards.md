# 04 — Fix in `dqlrs`: credential-free `dqlrs --mcp` mode and explicit human-surface guards

Addresses [`../attacks/04-agent-runs-dqlrs-or-the-aws-sdk.md`](../attacks/04-agent-runs-dqlrs-or-the-aws-sdk.md).

## Status: implemented (sections 2 and 3)

`web/environment.rs`, `web/server.rs`, `args.rs`, and the MCP menu in `dqlrs-web/static/`, with
tests in `web/environment.rs`, `web/server.rs`, `args.rs`, and
`dqlrs-web/playwright/tests/mcp-token.spec.js`. What shipped, and where it differs from the
proposal below:

- **The exposure check** (`credential_exposure`) runs only for a live AWS session, not memory or
  DynamoDB Local. It reports:
  - a shared credentials file (`AWS_SHARED_CREDENTIALS_FILE` or `~/.aws/credentials`) with a
    non-empty `aws_access_key_id`;
  - `.json` files in `~/.aws/sso/cache`;
  - `AWS_ACCESS_KEY_ID` in the environment without `AWS_VAULT`.

  It reads only key names and file names; no value is kept or shown. Unlike the proposal it
  reports the credentials file and SSO cache under `aws-vault` too, because an agent can use
  them whether or not `dqlrs` was started through `aws-vault`.
- **Where it shows:** every `dqlrs web` start prints one `AWS` line per finding and what to do,
  whether or not `--mcp` is on, since MCP can be turned on later from the menu. `GET /api/mcp`
  returns `exposure` and `exposure_hint`, and the MCP menu shows them in an amber note above the
  address.
- **`dqlrs --help`** has a "Who runs what" section: the REPL, `-c`, `--serve`, `notebook`, and
  `web` run any statement with the credentials they find and are for people; agents get
  `--mcp`; start `dqlrs` with `aws-vault exec`.
- **Section 1 (credential-free stdio `--mcp`) is not done.** It would not stop an agent with a
  shell from running `dqlrs -c` or the AWS CLI with the same credentials, which is this attack,
  and it would take table search away from stdio MCP. Credentials in a process's environment are
  attack 14.

## Why `dqlrs` code alone cannot stop `04` when ambient AWS credentials exist

If an agent's shell already has valid AWS credentials (`~/.aws/credentials`, SSO cache, instance
profile, or an unlocked `aws-vault`), the agent does not need `dqlrs` at all — it can call
`aws dynamodb scan` or send signed HTTPS requests directly to DynamoDB. Preventing ambient
credentials from reaching the agent requires [`04-setup`](04-setup-aws-vault-only-no-ambient-creds.md)
and [`04-isolation`](04-isolation-credential-and-egress-sandbox.md).

## Feasible defense-in-depth changes inside `dqlrs`

### 1. Make stdio `dqlrs --mcp` scrub and refuse AWS credentials by default (`mcp.rs`, `main.rs`)

Today `dqlrs --mcp` constructs a full `Session` (`main.rs` → `Session::connect`), which connects
`SdkBackend` using any ambient AWS credentials if `DQL_BACKEND=memory` and `-H` are unset. If a
person accidentally configures stdio `dqlrs --mcp` inside an editor that inherited `AWS_*`, that
child `dqlrs --mcp` process holds live AWS credentials in `/proc/<pid>/environ` (`14`).

- Default stdio `dqlrs --mcp` to an **offline metadata-and-files session** that immediately clears
  `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_SESSION_TOKEN`, `AWS_PROFILE`, and
  `AWS_CONTAINER_AUTHORIZATION_TOKEN` from its own process environment and reads only `.dql` files
  and already-cached `TableMeta` definitions on disk unless `--online` is explicitly passed.

### 2. Warn when `dqlrs` detects static `~/.aws/credentials` alongside MCP (`web/environment.rs`)

When `dqlrs web --mcp` starts, inspect `EnvFacts` (`web/environment.rs`):

- If `AWS_VAULT` is **not** set and `~/.aws/credentials` (or static long-lived `AKIA…` key IDs)
  are active while `/mcp` is enabled, display a prominent warning in `stderr` and in the web UI's
  MCP popover explaining that any local shell agent on the machine shares those ambient AWS
  credentials and can run `dqlrs -c` or `aws dynamodb` directly without grants.

### 3. Document human vs. agent surfaces in `--help`

State explicitly in `dqlrs --help` and `dqlrs web --help` that `-c`, the REPL, `--serve`,
`notebook`, and `web` execute arbitrary DQL with caller credentials, and that `/mcp` is an
application-level boundary that assumes AWS credentials are vended exclusively to the `dqlrs web`
process (`aws-vault exec`).
