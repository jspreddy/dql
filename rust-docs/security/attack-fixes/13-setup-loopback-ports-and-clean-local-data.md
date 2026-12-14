# 13 — User setup: restrict DynamoDB Local to loopback, `-inMemory`, and synthetic data

Addresses [`../attacks/13-dynamodb-local.md`](../attacks/13-dynamodb-local.md).

## What you can do today

### 1. Never load real production data into DynamoDB Local

DynamoDB Local has no authentication and stores items in unencrypted SQLite files. Keep real
customer or production dumps out of `dqlrs dynamo` and `dqlrs web --local`; use synthetic seed
scripts (or in-memory `dqlrs` temp tables via `LOAD` inside an isolated session) instead.

### 2. Fix existing `docker-compose.yml` port mappings to `127.0.0.1`

Before running `docker compose up -d` in an examples workspace or under
`~/.local/share/dqlrs/dynamodb-local/compose/<port>/docker-compose.yml`, bind the port to loopback:

```yaml
    ports:
      - "127.0.0.1:8000:8000"
```

Verify that Docker is not publishing `0.0.0.0:8000` or `[::]:8000`:

```sh
docker ps --format '{{.Names}}\t{{.Ports}}'
```

If it prints `0.0.0.0:8000->8000/tcp`, recreate the container after editing `docker-compose.yml`.

### 3. Lock down local state directories and keep `.dynamodb-local` out of `--dir`

Tighten permissions on existing DynamoDB Local directories so other local accounts cannot read
them:

```sh
chmod 0700 ~/.local/share/dqlrs/dynamodb-local \
           ~/.local/share/dqlrs/dynamodb-local/instances 2>/dev/null || true
chmod 0600 ~/.local/share/dqlrs/dynamodb-local/instances/* 2>/dev/null || true
```

If you run Java DynamoDB Local manually, run it with `-inMemory` (no SQLite file on disk) or put
`-dbPath` outside the query workspace you pass to `dqlrs web --dir`:

```sh
java -Djava.library.path="$DYNAMO_HOME/DynamoDBLocal_lib" \
  -jar "$DYNAMO_HOME/DynamoDBLocal.jar" \
  -inMemory -port 8000
```

### 4. Stop local instances when finished

```sh
dqlrs dynamo status
dqlrs dynamo stop
```

## Limits of setup alone

With `-sharedDb` on `127.0.0.1:8000`, any process that can reach the host's loopback interface can
still scan or mutate local tables without credentials. Blocking a local agent from reaching port
`8000` or reading `~/.local/share/dqlrs/dynamodb-local` requires
[`13-isolation`](13-isolation-private-network-namespace-and-data-dir.md).
