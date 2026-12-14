# 04 — User setup: vend credentials exclusively to `dqlrs` with `aws-vault exec`

Addresses [`../attacks/04-agent-runs-dqlrs-or-the-aws-sdk.md`](../attacks/04-agent-runs-dqlrs-or-the-aws-sdk.md).

## Goal

Ensure the AWS SDK credential chain in the coding agent's shell finds **zero** AWS credentials, so
running `dqlrs -c "SCAN …"`, `dqlrs web`, or `aws dynamodb scan` from the agent fails immediately.

## Setup steps

### 1. Remove ambient AWS credentials from `~/.aws/`

1. Keep `~/.aws/credentials` absent or empty (move any profiles into `aws-vault add <profile>`).
2. In `~/.aws/config`, define role ARNs, regions, and `mfa_serial`, **never**
   `credential_process = aws-vault export …` (which silently hands credentials to any SDK call the
   agent makes).
3. Clear cached AWS CLI / SSO tokens when not actively needed, or keep SSO unused on profiles
   whose data requires MCP grant approval:
   ```bash
   rm -rf ~/.aws/sso/cache ~/.aws/cli/cache
   ```

### 2. Launch `dqlrs` — never the editor or agent — inside `aws-vault exec`

- **Correct:** start Cursor, Claude Code, or your terminal normally (outside `aws-vault`), and in
  a separate human terminal run only `dqlrs` under `aws-vault`:
  ```bash
  aws-vault exec <profile> --no-session -- dqlrs web --mcp --dir ~/dql-queries
  ```
  (or with a short `--duration=15m` when STS session tokens are required for MFA; see `15-setup`).
- **Wrong:** running `aws-vault exec <profile> -- cursor .`, `aws-vault exec <profile> -- claude`,
  or starting an `aws-vault` subshell (`aws-vault exec <profile> -- $SHELL`) and launching the
  agent from there. Every child process would inherit `AWS_ACCESS_KEY_ID`,
  `AWS_SECRET_ACCESS_KEY`, and `AWS_SESSION_TOKEN` from birth.

## Verification

From the coding agent's own shell (or a plain terminal matching the agent's environment), verify
both commands fail with missing credentials:

```bash
aws sts get-caller-identity
dqlrs -r us-east-1 -c "SHOW TABLES"
```

Note: closing `04` narrows a same-user shell agent to `13` (DynamoDB Local), `14` (reading
`/proc/<pid>/environ` of the running `dqlrs`), `15` (invoking `aws-vault` itself), and `16`
(shadowing binaries). Pair this setup with those mitigations.
