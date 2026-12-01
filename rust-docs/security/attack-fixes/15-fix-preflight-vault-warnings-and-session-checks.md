# 15 — Fix in `dqlrs`: preflight checks and warnings for unsafe `aws-vault` and ambient AWS setups

Addresses [`../attacks/15-agent-runs-aws-vault.md`](../attacks/15-agent-runs-aws-vault.md).

## Goal

`dqlrs` cannot change how an external `aws-vault` binary authenticates the user—closing `15`
depends primarily on [`15-setup`](15-setup-mfa-no-session-and-gui-prompts.md) and
[`15-isolation`](15-isolation-block-aws-vault-and-secret-stores.md). What `dqlrs` *can* do is
detect silent-vending configurations at startup (especially when `--mcp` is enabled) and warn or
refuse to start before an agent can exploit them.

## Proposed change

### 1. Detect and refuse `--ec2-server` (`web/environment.rs`, `dql-cli/src/lib.rs`)

- Set `AWS_EC2_METADATA_DISABLED=true` inside `dqlrs` whenever explicit environment or ECS
  credentials are present, so `dqlrs` itself never queries `169.254.169.254`.
- When `AWS_VAULT` is set and `--mcp` is enabled, check whether `AWS_EC2_METADATA_SERVICE_ENDPOINT`
  is set or whether `AWS_ACCESS_KEY_ID` is absent while `169.254.169.254:80` answers on loopback
  (the signature of `aws-vault exec --ec2-server`). Refuse `--mcp` startup with a clear message
  explaining that `--ec2-server` exposes AWS credentials to every local process and advising plain
  `aws-vault exec` or `--ecs-server`.

### 2. Warn on passphrase variables, long session TTLs, and ambient credential files

When `dqlrs web --mcp` or `dqlrs --mcp` starts against live AWS:

- **Passphrase env vars:** check `std::env::var_os("AWS_VAULT_FILE_PASSPHRASE")` and
  `AWS_VAULT_PASS_PASSWORD`; warn loudly on `stderr` and in `/api/environment` (`warnings: [...]`),
  and scrub them alongside `AWS_*` (`14-fix`).
- **Long cached sessions:** parse `AWS_CREDENTIAL_EXPIRATION` (`EnvFacts` in
  `web/environment.rs:27`). If remaining validity exceeds 1 hour, display a warning pill next to
  the header profile badge (`prod · us-east-1 — 7h 45m remaining`).
- **Ambient files on disk:** inspect `~/.aws/credentials` (existence of `aws_secret_access_key`),
  `~/.aws/sso/cache/` (unexpired `accessToken`), and `~/.aws/config` (`credential_process` entries)
  without reading secret values into logs, and surface a startup warning when `--mcp` is active so
  the person knows a local shell agent could bypass `dqlrs` grants (`04`, `15`).
- Provide `--strict-env` (or config key `mcp.strict_env = true`) to turn those warnings into hard
  startup refusals.

## Tests

- Unit tests on the preflight inspector with synthetic env maps and temp `~/.aws/` directories
  covering `--ec2-server`, `AWS_VAULT_FILE_PASSPHRASE`, >1h `AWS_CREDENTIAL_EXPIRATION`,
  `credential_process`, and clean `aws-vault exec --no-session` environments.

## Feasibility and residual limits

Small read-only startup inspection in `web/environment.rs` with zero new dependencies. Because
`dqlrs` cannot inspect macOS Keychain lock timeouts or `aws-vault`'s cached STS sessions stored in
Keychain/Secret Service, [`15-setup`](15-setup-mfa-no-session-and-gui-prompts.md) and
[`15-isolation`](15-isolation-block-aws-vault-and-secret-stores.md) remain essential.
