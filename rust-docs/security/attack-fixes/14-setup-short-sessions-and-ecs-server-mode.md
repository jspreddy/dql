# 14 — User setup: bound credential lifetime, avoid child-spawning commands under `aws-vault`, and prefer short STS sessions

Addresses [`../attacks/14-credentials-in-process-environment.md`](../attacks/14-credentials-in-process-environment.md).

## What you can do today

Until `dqlrs` marks itself non-dumpable and scrubs `AWS_*` from child environments
([`14-fix`](14-fix-non-dumpable-process-and-scrubbed-env.md)), any `aws-vault exec` environment
variables live in `/proc/<pid>/environ` on Linux and are inherited by child processes `dqlrs`
starts. You can shrink both the exposure window and what leaks into long-lived children:

### 1. Start `dqlrs dynamo` *outside* `aws-vault exec`

`dqlrs dynamo start` spawns a detached Java or Docker process that outlives `dqlrs`. Never invoke
it inside `aws-vault exec`:

```sh
# Wrong: detached Java process inherits AWS_SECRET_ACCESS_KEY and AWS_SESSION_TOKEN
aws-vault exec prod-ro -- dqlrs web --local

# Right: local mode needs no AWS credentials at all
dqlrs dynamo start
dqlrs web --local
```

Likewise, avoid `\!` (`shell`) and `\e` (`$EDITOR`) inside an `aws-vault exec` REPL session when
working in a shared workspace.

### 2. Shorten STS session lifetime (`--duration=15m`) or use `--ecs-server`

Limit how long stolen `AWS_SESSION_TOKEN` credentials remain valid:

```sh
aws-vault exec --duration=15m prod-ro -- /usr/local/bin/dqlrs web --mcp
```

Or use `aws-vault exec --ecs-server`:

```sh
aws-vault exec --ecs-server --duration=15m prod-ro -- /usr/local/bin/dqlrs web --mcp
```

With `--ecs-server`, `aws-vault` puts an ephemeral local HTTP URI and bearer token in `dqlrs`'s
environment instead of raw STS keys, and shuts down that local credential server the moment `dqlrs`
exits—so even if a detached child inherited the environment, the token stops working as soon as
`dqlrs` closes. (**Never** pass `--ec2-server`, which serves credentials without a token on
`169.254.169.254` to every local process.)

### 3. Scope the IAM role to read-only DynamoDB actions

Use a dedicated read-only profile (`dynamodb:DescribeTable`, `dynamodb:ListTables`,
`dynamodb:GetItem`, `dynamodb:BatchGetItem`, `dynamodb:Query`, `dynamodb:Scan`) for `dqlrs`
sessions alongside an agent so leaked session credentials cannot mutate or delete tables or pivot
to other AWS services (`s3`, `iam`, `secretsmanager`).

## Limits of setup alone

While `aws-vault exec` is running on Linux, a same-UID shell process can still read either the STS
keys or `AWS_CONTAINER_AUTHORIZATION_TOKEN` from `/proc/<dqlrs-pid>/environ` and use them until
`dqlrs` exits or the 15-minute session expires. Closing `/proc/<pid>/environ` before `14-fix` ships
requires running the agent under a separate UID or a separate PID namespace
([`14-isolation`](14-isolation-separate-uid-and-hidepid-proc.md)).
