# 04 — Isolation: strip AWS credentials and block `*.amazonaws.com` egress from the agent

Addresses [`../attacks/04-agent-runs-dqlrs-or-the-aws-sdk.md`](../attacks/04-agent-runs-dqlrs-or-the-aws-sdk.md).

## Defense in depth across two planes

Even if an agent runs `dqlrs` or `aws` (or steals a temporary STS token via another vector), it
can only read live DynamoDB rows if **both** of these hold:

1. it can reach credentials, and
2. its network stack can open TLS connections to `dynamodb.<region>.amazonaws.com` (and
   `sts.*.amazonaws.com`).

Isolating both planes ensures that neither `dqlrs -c` nor the AWS SDK works from the agent.

## Concrete isolation patterns

### 1. Filesystem and binary isolation

- Do **not** mount `~/.aws`, `~/.config/aws-vault`, or `~/.awsvault` into the agent's sandbox or
  OS account (`dql-agent`).
- Optionally omit `dqlrs` and `aws` from the agent's `PATH` when the agent talks to `dqlrs` solely
  over HTTP `/mcp` (`http://127.0.0.1:<proxy-port>/mcp`).

### 2. Outbound network egress allowlist (blocks direct DynamoDB calls even with stolen keys)

Coding agents only need outbound HTTPS to their model API endpoints (for example
`api.anthropic.com`, `api2.cursor.sh`) and loopback access to the `/mcp` proxy (`02-isolation`) —
they do **not** need direct access to AWS APIs when DynamoDB access is mediated by `dqlrs`:

- **Linux (`bwrap --unshare-net` + HTTP CONNECT proxy, or container egress firewall):** give the
  agent sandbox no default route, and expose an allowlisting HTTP CONNECT proxy that permits only
  required LLM/package domains while denying `*.amazonaws.com` and `169.254.169.254`.
- **macOS (`pf` per-user rule or Little Snitch / LuLu rule for `dql-agent`):** block outbound TCP
  443 from user `dql-agent` to AWS IP ranges / `169.254.169.254`, while allowing `person` (running
  `aws-vault exec -- dqlrs web`) full outbound access to DynamoDB.
