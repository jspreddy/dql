# 14 — Fix in `dqlrs`: mark the process non-dumpable, capture `AWS_*` into memory, and scrub `environ`

Addresses [`../attacks/14-credentials-in-process-environment.md`](../attacks/14-credentials-in-process-environment.md).

## Goal

Prevent same-UID processes from reading `AWS_*` secrets out of `/proc/<pid>/environ`, process
memory, `ps eww`, or any child process (`less`, `$EDITOR`, `git`, `java`, `docker`, `jupyter`,
`security`, `secret-tool`) spawned by `dqlrs`.

## Status: partly implemented (section 1 on Linux, section 3)

`process_guard.rs` (`harden`, `command`), called from `lib.rs` `run`, with tests in
`process_guard.rs`. What shipped:

- `harden()` runs first in `run()`: `prctl(PR_SET_DUMPABLE, 0)` on Linux and
  `setrlimit(RLIMIT_CORE, 0)` on Unix. The process can still read its own `/proc` entries.
- `process_guard::command(program)` is a `Command` without `AWS_ACCESS_KEY_ID`,
  `AWS_SECRET_ACCESS_KEY`, `AWS_SESSION_TOKEN`, `AWS_SECURITY_TOKEN`,
  `AWS_CREDENTIAL_EXPIRATION`, or the `AWS_CONTAINER_*` credential variables. Every child in
  `dynamo.rs`, `web/dynamodb_local.rs`, `web/init.rs`, `cache_seal.rs`, `repl/app.rs`, and the
  notebook's setup and shutdown steps uses it.
- **Not done.**
  - `jupyter lab` keeps the credentials, because its kernels run `dqlrs --serve` against AWS.
  - The shell meta command keeps them, because it runs what the person typed.
  - The pager in `dql-output` keeps them.
  - Moving the credentials out of `environ` into memory (section 2).
  - `PT_DENY_ATTACH` on macOS.

## Proposed change

### 1. Harden process dumpability immediately in `main()` (`dql-cli/src/main.rs`)

Before parsing arguments or starting Tokio:

- **Linux:** call `libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0)`. This changes
  `/proc/<pid>/environ`, `/proc/<pid>/mem`, `/proc/<pid>/maps`, and `/proc/<pid>/fd` to
  `root:root` mode `0400` and blocks unprivileged same-UID `ptrace` even when Yama is disabled or
  `ptrace_scope = 0`.
- **macOS:** call `libc::ptrace(libc::PT_DENY_ATTACH, 0, std::ptr::null_mut(), 0)` (`P_LNOATTACH`),
  which blocks unprivileged debugger attach. Whether it also makes XNU `sysctl_procargsx`
  (`KERN_PROCARGS2`, used by `ps eww` / `ps -E`) refuse to return the environment is **not
  verified**: confirm with `ps -E -p <pid>` against a hardened build before relying on it. Section 2
  (wiping `AWS_*` from the environment block) does not depend on it.
- Disable core dumps (`setrlimit(RLIMIT_CORE, 0)`) on all Unix targets so crashes never spill
  in-memory credentials to disk or crash-reporting daemons.

### 2. Move `AWS_*` credentials into `Zeroizing` memory and wipe `environ` while single-threaded

In `dql-cli/src/lib.rs:61` (still single-threaded, before `SdkBackend::connect` starts the
multi-threaded Tokio runtime at `dql-engine/src/aws.rs:83`):

1. Snapshot non-secret display metadata (`EnvFacts::from_env()` in `web/environment.rs:21`:
   `AWS_VAULT`, `AWS_REGION`, masked `AWS_ACCESS_KEY_ID`, `AWS_CREDENTIAL_EXPIRATION`) once and
   store it on `Session`.
2. Snapshot credential secrets (`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_SESSION_TOKEN`,
   `AWS_SECURITY_TOKEN`, and ECS container token variables `AWS_CONTAINER_CREDENTIALS_FULL_URI`,
   `AWS_CONTAINER_CREDENTIALS_RELATIVE_URI`, `AWS_CONTAINER_AUTHORIZATION_TOKEN`,
   `AWS_CONTAINER_AUTHORIZATION_TOKEN_FILE`) into `Zeroizing<String>` fields on `SdkConfig`
   (`dql-engine/src/aws.rs:39`).
3. Wire `SdkConfig`'s captured credentials provider into **all three** AWS SDK client builders:
   - `dql-engine/src/aws.rs:1340` (`build_client` for DynamoDB, passing `session_token` to
     `Credentials::new`),
   - `dql-engine/src/aws.rs:146` (`SdkBackend::caller_identity` for `whoami` and `/api/identity`,
     which currently calls `aws_config::defaults` without `self.config`),
   - `dql-engine/src/cloudwatch.rs:49` (`build_client` for consumed-capacity metrics).
4. Zero the backing bytes of those `AWS_*=...` entries in the initial stack `envp` strings in place,
   then call `std::env::remove_var` on every `AWS_*` credential/token variable while the process is
   still single-threaded.

### 3. Centralize child-process environment scrubbing

Route every `Command::new` site (`dql-output/src/display.rs:53` `less`, `repl/app.rs:75` `$EDITOR`,
`meta/lifecycle.rs:86` `shell`, `cache_seal.rs`, `web/init.rs`, `dynamo.rs`,
`web/dynamodb_local.rs`, `notebook/`) through a small `clean_command(program)` helper that strips
any `AWS_*` and `DQL_*` secret variables—including placeholder values set later in `lib.rs:166`.

## Tests

- Linux integration test spawning `dqlrs web` with `AWS_SECRET_ACCESS_KEY=secret` and asserting:
  1. `stat /proc/<pid>/environ` reports `uid = 0` and mode `0400` (unreadable by an unprivileged
     probe helper);
  2. `/api/environment` still displays the `AWS_VAULT` profile and masked key ID;
  3. a child spawned by `dqlrs` (`dynamo.rs` or `cache_seal.rs`) has zero `AWS_*` variables in its
     own `/proc/<child>/environ`.

## Feasibility and residual limits

Self-contained (~120 lines across `dql-cli` and `dql-engine`, using `libc` and `zeroize` already in
the dependency tree). Note one trade-off: with `--ecs-server`, `aws-vault` rotates temporary
credentials via the local HTTP container endpoint; capturing `AWS_CONTAINER_CREDENTIALS_FULL_URI` +
`AWS_CONTAINER_AUTHORIZATION_TOKEN` into an in-memory `HttpCredentialsProvider` (while scrubbing
both env vars) preserves automatic rotation without leaving either value in `environ`. Neither
`PR_SET_DUMPABLE=0` nor `PT_DENY_ATTACH` stops `root`, nor do they stop a same-UID agent from
wrapping `dqlrs` *before* startup ([`16-isolation`](16-isolation-immutable-home-and-separate-agent-user.md)).
