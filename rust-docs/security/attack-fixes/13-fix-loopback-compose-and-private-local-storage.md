# 13 — Fix in `dqlrs`: loopback-only Docker bindings, private state, and per-instance key namespaces

Addresses [`../attacks/13-dynamodb-local.md`](../attacks/13-dynamodb-local.md).

## Goal

Keep `dqlrs`-managed DynamoDB Local off LAN interfaces, keep its SQLite database and instance
records out of the workspace and unreadable to other users, and prevent dummy `AWS_ACCESS_KEY_ID`
values from reaching the person's local tables.

## Status: partly implemented

`dynamo.rs` (`generated_compose`, `write_record`, `start_java`, `private_dir`, `private_file`)
and `dqlrs-web/examples/docker-compose.yml`, with tests in `dynamo.rs` and
`web/dynamodb_local.rs`. What shipped:

- `"127.0.0.1:<port>:8000"` in the compose file `dqlrs dynamo start --docker` writes and in the
  bundled examples' compose file.
- `instances/` is `0700`. `<port>.json` is written with `write_private` (`0600`), and `<port>.log`
  is created `0600`.
- The Java `-dbPath` folder is created or tightened to `0700`.
- `SKIP_DIRS` already names `.dynamodb-local` (fixed with `02-fix`).
- **Not done.** Moving `-dbPath` out of the workspace or defaulting to `-inMemory`. DynamoDB
  Local's lack of authentication is outside dqlrs; keeping agents off the port needs isolation.

## Proposed change

### 1. Bind Docker ports to `127.0.0.1` (`dynamo.rs:686`, `dqlrs-web/examples/docker-compose.yml:13`)

- In `generated_compose(port)` (`rust-impl/crates/dql-cli/src/dynamo.rs:675`), change:
  ```yaml
  ports:
    - "127.0.0.1:{port}:8000"
  ```
- Make the same `"127.0.0.1:8000:8000"` change in `dqlrs-web/examples/docker-compose.yml` (embedded
  by `dqlrs web --init-examples`).
- In `compose_file_for` (`dynamo.rs:658`), warn if an existing workspace `docker-compose.yml`
  publishes `"8000:8000"` without a loopback host IP.

### 2. Move Java `-dbPath` out of the workspace and tighten permissions (`dynamo.rs:621`, `web/dynamodb_local.rs`)

- Store persistent Java data under `~/.local/share/dqlrs/dynamodb-local/data/<workspace-id>/`
  created with mode `0700` instead of `<workspace>/.dynamodb-local/data`, or default to
  `-inMemory` unless `--persist` is passed.
- Create `~/.local/share/dqlrs/dynamodb-local/` and `instances/` as `0700`, and write
  `<port>.json` and `<port>.log` with `OpenOptionsExt::mode(0o600)`.
- Fix the typo in `web/files.rs` `SKIP_DIRS` (`.dynamo-local` -> `.dynamodb-local`) alongside the
  dot-segment block in [`02-fix`](02-fix-role-scoped-credentials-and-dot-paths.md) so legacy
  workspace `.dynamodb-local` directories are skipped consistently.

### 3. Drop `-sharedDb` and use a random per-instance `AWS_ACCESS_KEY_ID`

- DynamoDB Local does not verify signatures, **but** when started *without* `-sharedDb`, it
  partitions storage into `<accessKeyId>_<region>.db`.
- Generate a 128-bit random token (`dql_<32-hex>`) when starting or initializing a local instance,
  store it inside the `0600` `<port>.json` instance record, and pass it as `SdkConfig.access_key`
  (`dql-engine/src/aws.rs:48`) instead of hardcoded `"test"` or `"fakeid"` (`lib.rs:166`).
- An unprivileged process or container probing `127.0.0.1:<port>` with `AWS_ACCESS_KEY_ID=x` lands
  in an empty `x_<region>.db` file rather than the person's tables. (Pass `--shared-db` only when
  the person explicitly wants external tools with arbitrary keys to share the instance.)

## Tests

- Unit test on `generated_compose(8000)` and embedded `examples/docker-compose.yml` asserting
  every `ports:` entry starts with `127.0.0.1:`.
- Integration test on Unix asserting `instances/` and `data/` are mode `0700` and `<port>.json` is
  `0600`.
- Integration test against DynamoDB Local without `-sharedDb` verifying a client with
  `AWS_ACCESS_KEY_ID=x` sees `TableNames: []` while `dqlrs` sees the created tables.

## Feasibility and residual limits

Straightforward changes in `dynamo.rs`, `web/dynamodb_local.rs`, `web/files.rs`, and
`examples/docker-compose.yml`. A same-UID shell process can still read the `0600` `<port>.json` or
SQLite file directly unless isolated by [`13-isolation`](13-isolation-private-network-namespace-and-data-dir.md).
