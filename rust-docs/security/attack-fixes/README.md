# Potential solutions for the agent data-access attacks

Proposed mitigations for the 17 verified attacks in [`../attacks/`](../attacks/README.md), assuming
the person runs the standalone `dqlrs` binary with short-lived AWS credentials vended directly to
`dqlrs` (`aws-vault exec <profile> -- dqlrs …`).

Each attack `NN` (`01`–`17`) is addressed across up to three solution categories using the same
two-digit prefix:

1. **`NN-fix-*.md` — Feasible fix to `dqlrs`.** Concrete code and protocol changes inside
   `rust-impl/` and `dqlrs-web/` that fit the single-binary architecture without external services.
2. **`NN-setup-*.md` — User setup instruction.** Flags, `aws-vault` settings, file layout, and
   verification checks a person can apply today with the shipped `dqlrs` binary.
3. **`NN-isolation-*.md` — Isolation between the agent and `dqlrs`/filesystem.** Process, user,
   filesystem, and loopback-network boundaries on Linux and macOS that separate an agent with shell
   tools from `dqlrs`, `aws-vault`, user secret stores, and ungranted files.

Where a category cannot close an attack on its own (for example, statement-splitter smuggling in
`07` is a parser/runner bug inside `dqlrs`, while `15` lives inside `aws-vault`'s own prompt and
session settings), the file says so plainly and points to the layer that carries the real enforcement.

## How the three layers fit together

| Agent capability | What `NN-fix-*.md` closes | What `NN-setup-*.md` adds | What `NN-isolation-*.md` closes |
| --- | --- | --- | --- |
| **MCP tools only** (no shell, no arbitrary loopback HTTP) | Closes `02` (dot-folder reads), `06`, `07`, `08`, `09`, `10`, `11` completely | Operational checks while fixes are pending | Defense in depth (read-only/staged `.dql` mounts) |
| **Loopback HTTP or workspace `.mcp.json`**, no shell | Closes `01` (launch nonce + `Host`/`Origin` check) and `02` (role-separated tokens) | Random port, stdio MCP for offline editing, clean `.mcp.json` hygiene | Loopback firewall / Unix-socket `/mcp` proxy |
| **Same-user shell** alongside `aws-vault exec -- dqlrs` | Closes `05` (in-memory results), `12` (no terminals, in-parent kernel socket, verified venv, stripped outputs), `13` (loopback compose, private modes, random local key namespace), `14` (`PR_SET_DUMPABLE=0` / `PT_DENY_ATTACH`, scrubbed `environ`), `17` (sealed/memory history, keychain FFI); narrows `03`, `15`, `16` | Per-exec MFA + `--no-session` + auto-locking keychain (`15`), no `~/.aws/credentials` (`04`), root-owned `/usr/local/bin/dqlrs` (`16`) | **Required** to fully close `03`, `04`, `12` (runtime socket), `13` (local port), `14`, `15`, `16`: separate OS user or namespace sandbox with no access to `aws-vault`, keyrings, `/proc` of human processes, `$HOME`, or `*.amazonaws.com` |

## Start here

The 51 files describe options. For a person running the shipped binary under
`aws-vault exec … -- dqlrs` today, this is the order that removes the most risk first.

**Today, with no code changes:**

1. Give agents a separate identity: a sandbox or OS user that can reach `/mcp` and nothing else of
   yours ([`03-isolation`](03-isolation-separate-uid-and-keyring-bus.md),
   [`14-isolation`](14-isolation-separate-uid-and-hidepid-proc.md),
   [`15-isolation`](15-isolation-block-aws-vault-and-secret-stores.md),
   [`16-isolation`](16-isolation-immutable-home-and-separate-agent-user.md)). Without it, the setup
   steps below only slow a determined agent down.
2. Make every `aws-vault exec` need you: MFA, short sessions, a fast-locking keychain, no
   `--ec2-server`, a role on every profile ([`15-setup`](15-setup-mfa-no-session-and-gui-prompts.md)).
   Then run the check at the end of that file from the agent's shell.
3. Install `dqlrs` root-owned and call it by absolute path
   ([`16-setup`](16-setup-root-owned-binary-and-absolute-exec.md)).
4. Treat agent-written `.dql` files as untrusted: staged folder, `REVOKE MCP READ ALL` before runs,
   no Run folder ([`06-setup`](06-setup-review-diffs-and-avoid-folder-runs.md),
   [`06-isolation`](06-isolation-staged-agent-query-folder.md),
   [`08-setup`](08-setup-revoke-before-running-and-recheck-grants.md)).
5. Read the total on every grant request, and deny what you cannot inspect
   ([`09-setup`](09-setup-count-rows-and-narrow-requests.md)). Keep the notebook away from agent
   sessions ([`12-setup`](12-setup-notebook-without-credentials-and-outputs.md)).

**Fixes to land first in `dqlrs`**, because they close paths that need no shell at all:

| Order | Fixes | Closes |
| --- | --- | --- |
| 1 | [`01-fix`](01-fix-one-time-bootstrap-and-host-check.md), [`02-fix`](02-fix-role-scoped-credentials-and-dot-paths.md) | The token from `GET /`, DNS rebinding, the MCP token running queries and approving grants |
| 2 | [`06-fix`](06-fix-panel-only-grants-confined-paths-and-revisions.md), [`07-fix`](07-fix-parser-driven-splitting-and-one-statement-per-step.md), [`08-fix`](08-fix-freeze-granted-temp-tables.md) | Grants from scripts, smuggled statements, file paths outside `--dir`, refilled grants |
| 3 | [`09-fix`](09-fix-grant-only-what-was-classified-and-shown.md), [`10-fix`](10-fix-per-client-tokens-and-bound-grants.md), [`11-fix`](11-fix-hide-ungranted-virtual-tables-from-mcp.md) | Unseen rows in a grant, grants shared across agents, row-derived metadata |
| 4 | [`14-fix`](14-fix-non-dumpable-process-and-scrubbed-env.md), [`16-fix`](16-fix-absolute-helper-paths-and-clean-spawns.md), [`12-fix`](12-fix-locked-down-notebook-runtime.md), [`05-fix`](05-fix-memory-only-results-by-default.md), [`04-fix`](04-fix-offline-mcp-mode-and-surface-guards.md) | Credentials readable from `dqlrs`, stdio `--mcp`, and child processes; `PATH`-planted helpers; the notebook; stored results |
| 5 | [`03-fix`](03-fix-ephemeral-tokens-and-password-wrapped-key.md), [`13-fix`](13-fix-loopback-compose-and-private-local-storage.md), [`15-fix`](15-fix-preflight-vault-warnings-and-session-checks.md), [`17-fix`](17-fix-sealed-private-history-and-keychain-ffi.md) | Stored secrets, DynamoDB Local exposure, unsafe `aws-vault` modes (`--ec2-server`), history and `argv` leaks |

Order 1 and 2 together make the MCP boundary hold for an agent without a shell. Orders 4 and 5
narrow what a same-user agent can reach, but only a separate identity closes it.

## Solution matrix

| # | Attack | `dqlrs` fix (`NN-fix-*.md`) | User setup (`NN-setup-*.md`) | Isolation (`NN-isolation-*.md`) |
| --- | --- | --- | --- | --- |
| 01 | [Page serves token; no `Host` check](../attacks/01-page-serves-the-token.md) | [01-fix-one-time-bootstrap-and-host-check.md](01-fix-one-time-bootstrap-and-host-check.md) | [01-setup-ephemeral-port-and-browser-hygiene.md](01-setup-ephemeral-port-and-browser-hygiene.md) | [01-isolation-loopback-and-mcp-proxy.md](01-isolation-loopback-and-mcp-proxy.md) |
| 02 | [MCP token is the API token](../attacks/02-shared-token-api-escalation.md) | [02-fix-role-scoped-credentials-and-dot-paths.md](02-fix-role-scoped-credentials-and-dot-paths.md) | [02-setup-stdio-mcp-and-token-hygiene.md](02-setup-stdio-mcp-and-token-hygiene.md) | [02-isolation-mcp-only-reverse-proxy.md](02-isolation-mcp-only-reverse-proxy.md) |
| 03 | [Token and cache key in user stores](../attacks/03-token-and-cache-key-in-user-stores.md) | [03-fix-ephemeral-tokens-and-password-wrapped-key.md](03-fix-ephemeral-tokens-and-password-wrapped-key.md) | [03-setup-key-store-and-env-hygiene.md](03-setup-key-store-and-env-hygiene.md) | [03-isolation-separate-uid-and-keyring-bus.md](03-isolation-separate-uid-and-keyring-bus.md) |
| 04 | [Agent runs `dqlrs` or AWS SDK](../attacks/04-agent-runs-dqlrs-or-the-aws-sdk.md) | [04-fix-offline-mcp-mode-and-surface-guards.md](04-fix-offline-mcp-mode-and-surface-guards.md) | [04-setup-aws-vault-only-no-ambient-creds.md](04-setup-aws-vault-only-no-ambient-creds.md) | [04-isolation-credential-and-egress-sandbox.md](04-isolation-credential-and-egress-sandbox.md) |
| 05 | [Cached query results, decrypted](../attacks/05-result-cache-decryption.md) | [05-fix-memory-only-results-by-default.md](05-fix-memory-only-results-by-default.md) | [05-setup-clear-history-and-separate-query-dir.md](05-setup-clear-history-and-separate-query-dir.md) | [05-isolation-mask-workspace-cache-dir.md](05-isolation-mask-workspace-cache-dir.md) |
| 06 | [Query-file poisoning](../attacks/06-query-file-poisoning.md) | [06-fix-panel-only-grants-confined-paths-and-revisions.md](06-fix-panel-only-grants-confined-paths-and-revisions.md) | [06-setup-review-diffs-and-avoid-folder-runs.md](06-setup-review-diffs-and-avoid-folder-runs.md) | [06-isolation-staged-agent-query-folder.md](06-isolation-staged-agent-query-folder.md) |
| 07 | [Statement smuggling through splitter](../attacks/07-statement-splitter-smuggling.md) | [07-fix-parser-driven-splitting-and-one-statement-per-step.md](07-fix-parser-driven-splitting-and-one-statement-per-step.md) | [07-setup-spot-escaped-backslashes-and-run-selections.md](07-setup-spot-escaped-backslashes-and-run-selections.md) | [07-isolation-agent-drafts-never-reach-the-runner.md](07-isolation-agent-drafts-never-reach-the-runner.md) |
| 08 | [Granted temp table changes after grant](../attacks/08-granted-table-changes-after-grant.md) | [08-fix-freeze-granted-temp-tables.md](08-fix-freeze-granted-temp-tables.md) | [08-setup-revoke-before-running-and-recheck-grants.md](08-setup-revoke-before-running-and-recheck-grants.md) | [08-isolation-staged-files-and-no-shared-token.md](08-isolation-staged-files-and-no-shared-token.md) |
| 09 | [Grant panel preview and classifier gaps](../attacks/09-grant-preview-and-classifier-gaps.md) | [09-fix-grant-only-what-was-classified-and-shown.md](09-fix-grant-only-what-was-classified-and-shown.md) | [09-setup-count-rows-and-narrow-requests.md](09-setup-count-rows-and-narrow-requests.md) | [09-isolation-scoped-credentials-and-views.md](09-isolation-scoped-credentials-and-views.md) |
| 10 | [Shared grant pool and `Mcp-Session-Id` badge](../attacks/10-shared-grant-pool-and-agent-label.md) | [10-fix-per-client-tokens-and-bound-grants.md](10-fix-per-client-tokens-and-bound-grants.md) | [10-setup-one-agent-per-server.md](10-setup-one-agent-per-server.md) | [10-isolation-per-agent-identity-and-socket.md](10-isolation-per-agent-identity-and-socket.md) |
| 11 | [Virtual-table metadata from rows](../attacks/11-metadata-from-virtual-tables.md) | [11-fix-hide-ungranted-virtual-tables-from-mcp.md](11-fix-hide-ungranted-virtual-tables-from-mcp.md) | [11-setup-name-scratch-tables-plainly.md](11-setup-name-scratch-tables-plainly.md) | [11-isolation-separate-sessions-for-scratch-work.md](11-isolation-separate-sessions-for-scratch-work.md) |
| 12 | [Notebook tokens, kernel keys, code, outputs](../attacks/12-notebook-runtime-and-outputs.md) | [12-fix-locked-down-notebook-runtime.md](12-fix-locked-down-notebook-runtime.md) | [12-setup-notebook-without-credentials-and-outputs.md](12-setup-notebook-without-credentials-and-outputs.md) | [12-isolation-agent-cannot-reach-notebook-home-or-ports.md](12-isolation-agent-cannot-reach-notebook-home-or-ports.md) |
| 13 | [DynamoDB Local: no auth, `0.0.0.0`, plaintext](../attacks/13-dynamodb-local.md) | [13-fix-loopback-compose-and-private-local-storage.md](13-fix-loopback-compose-and-private-local-storage.md) | [13-setup-loopback-ports-and-clean-local-data.md](13-setup-loopback-ports-and-clean-local-data.md) | [13-isolation-private-network-namespace-and-data-dir.md](13-isolation-private-network-namespace-and-data-dir.md) |
| 14 | [AWS credentials in process environment](../attacks/14-credentials-in-process-environment.md) | [14-fix-non-dumpable-process-and-scrubbed-env.md](14-fix-non-dumpable-process-and-scrubbed-env.md) | [14-setup-short-sessions-and-ecs-server-mode.md](14-setup-short-sessions-and-ecs-server-mode.md) | [14-isolation-separate-uid-and-hidepid-proc.md](14-isolation-separate-uid-and-hidepid-proc.md) |
| 15 | [Agent runs `aws-vault` itself](../attacks/15-agent-runs-aws-vault.md) | [15-fix-preflight-vault-warnings-and-session-checks.md](15-fix-preflight-vault-warnings-and-session-checks.md) | [15-setup-mfa-no-session-and-gui-prompts.md](15-setup-mfa-no-session-and-gui-prompts.md) | [15-isolation-block-aws-vault-and-secret-stores.md](15-isolation-block-aws-vault-and-secret-stores.md) |
| 16 | [Replacing `dqlrs` or startup/helper files](../attacks/16-binary-and-startup-file-shadowing.md) | [16-fix-absolute-helper-paths-and-clean-spawns.md](16-fix-absolute-helper-paths-and-clean-spawns.md) | [16-setup-root-owned-binary-and-absolute-exec.md](16-setup-root-owned-binary-and-absolute-exec.md) | [16-isolation-immutable-home-and-separate-agent-user.md](16-isolation-immutable-home-and-separate-agent-user.md) |
| 17 | [REPL history and keychain `argv` leak](../attacks/17-history-and-small-leaks.md) | [17-fix-sealed-private-history-and-keychain-ffi.md](17-fix-sealed-private-history-and-keychain-ffi.md) | [17-setup-chmod-history-and-ephemeral-history-dir.md](17-setup-chmod-history-and-ephemeral-history-dir.md) | [17-isolation-unmounted-dql-dir-and-hidepid.md](17-isolation-unmounted-dql-dir-and-hidepid.md) |
