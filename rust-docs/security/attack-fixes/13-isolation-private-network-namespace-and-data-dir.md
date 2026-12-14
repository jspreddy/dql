# 13 — Isolation: keep DynamoDB Local in a separate network and filesystem namespace from the agent

Addresses [`../attacks/13-dynamodb-local.md`](../attacks/13-dynamodb-local.md).

## Boundary required

Even when DynamoDB Local binds `127.0.0.1:8000` and stores SQLite outside the workspace, a local
agent sharing the host network namespace and UID can connect to `127.0.0.1:8000` or open the SQLite
file directly. Isolation must block:

1. **TCP access to `127.0.0.1:<dynamo-port>`** from the agent's network namespace or UID; and
2. **Filesystem access to `.dynamodb-local/` and `~/.local/share/dqlrs/dynamodb-local/`** (plus the
   Docker daemon socket `/var/run/docker.sock`).

## Concrete enforcement

### Linux: unshared network namespace + Unix-socket MCP bridge

Run the agent inside `bwrap --unshare-net` (see [`01-isolation`](01-isolation-loopback-and-mcp-proxy.md)):

- Inside `--unshare-net`, `127.0.0.1:8000` is the sandbox's own empty loopback interface—the host's
  DynamoDB Local port is unreachable.
- Mount only the query subfolder into `/work`, omitting `<workspace>/.dynamodb-local`,
  `~/.local/share/dqlrs/dynamodb-local`, and `/var/run/docker.sock`.
- Expose only `dqlrs`'s `/mcp` endpoint into the sandbox over a forwarded Unix socket (`socat`),
  so the agent can query local tables solely through `dqlrs` grants.

Alternatively, with a dedicated `agent` OS user (`uid != human`) on the host network:

```sh
# Block the agent UID from reaching DynamoDB Local on loopback
sudo nft add rule inet filter output meta skuid agent ip daddr 127.0.0.1 tcp dport 8000 reject
sudo nft add rule inet filter output meta skuid agent ip6 daddr ::1 tcp dport 8000 reject
```

Keep the `agent` user out of the `docker` group (`id -nG agent` must not include `docker`), and
keep `~/.local/share/dqlrs/dynamodb-local` mode `0700` owned by the human user.

### Docker mode: internal bridge network between `dqlrs` and `dynamodb-local`

If `dqlrs` and `dynamodb-local` run in Compose, omit host `ports:` on `dynamodb-local` altogether
so port `8000` is never published on `127.0.0.1` or `0.0.0.0`, and attach both services to an
`internal: true` bridge network while publishing only `dqlrs`'s `/mcp` listener to the host.

### macOS: separate `agent` user + `pf` owner filter + hidden data directory

Run the agent as a separate standard macOS user (`agent`, no Docker socket access), keep
`~/.local/share/dqlrs` and the real workspace `0700` under the human account, and block `agent`
from connecting to `127.0.0.1:8000`:

```pf
block return out quick on lo0 proto tcp from any to 127.0.0.1 port 8000 user agent
block return out quick on lo0 proto tcp from any to ::1 port 8000 user agent
```

## Verification

From inside the agent shell:

1. `curl -sS --max-time 2 http://127.0.0.1:8000/` fails with connection refused/reset.
2. `ls ~/.local/share/dqlrs/dynamodb-local .dynamodb-local /var/run/docker.sock` fails with
   `Permission denied` or `No such file or directory`.
