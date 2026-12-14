# 15 — Isolation: deny the agent access to `aws-vault`, vault backends, and AWS STS/DynamoDB endpoints

Addresses [`../attacks/15-agent-runs-aws-vault.md`](../attacks/15-agent-runs-aws-vault.md).

## Boundary required

Prompting and keychain auto-lock (`15-setup`) still rely on the person never approving an
unexpected prompt while busy. Process and network isolation removes `aws-vault` from the agent's
reach altogether so the agent cannot invoke `aws-vault`, read its encrypted store or keyring, reach
`169.254.169.254`, or talk to AWS endpoints even if it obtained a token.

## Concrete enforcement

### 1. Unmount vault stores, `~/.aws`, and D-Bus / GPG sockets (Linux `bwrap`)

Inside the agent's Bubblewrap sandbox (combining [`03-isolation`](03-isolation-separate-uid-and-keyring-bus.md)
and [`04-isolation`](04-isolation-credential-and-egress-sandbox.md)):

- Do **not** bind `~/.aws`, `~/.awsvault`, `~/.password-store`, `~/.gnupg`,
  `$XDG_RUNTIME_DIR/bus` (Secret Service D-Bus), or `$XDG_RUNTIME_DIR/gnupg` (`gpg-agent` socket).
- Scrub `AWS_*`, `AWS_VAULT*`, `DBUS_SESSION_BUS_ADDRESS`, and `GPG_AGENT_INFO` via `--clearenv`.
- Optionally mask `/usr/bin/aws-vault` and `/usr/local/bin/aws-vault` (or omit `/usr/local/bin` if
  only standard toolchain binaries are needed).

Even if `aws-vault` exists inside `/usr/bin`, without `~/.aws/config`, `~/.awsvault`, D-Bus, or
`gpg-agent`, `aws-vault list` and `aws-vault exec` have zero profiles and zero credential backends.

### 2. Separate OS user (`agent`) on Linux and macOS

When the agent runs as dedicated user `agent`:

- `~/Library/Keychains/aws-vault.keychain-db` (macOS), `~/.awsvault/keys/` (`file` backend),
  `~/.password-store` (`pass` backend), the human user's `$XDG_RUNTIME_DIR/bus` (Linux Secret
  Service), and `~/.aws/sso/cache/` are all owned by the human UID (`0700`/`0600`) and unreadable
  by `agent`.
- Block `169.254.169.254` for `agent` in `nftables` (Linux) or `pf` (macOS) so even an accidental
  `--ec2-server` on the host cannot be queried by `agent`:
  ```sh
  # Linux nftables
  sudo nft add rule inet filter output meta skuid agent ip daddr 169.254.169.254 reject
  ```
  ```pf
  # macOS pf
  block return out quick proto tcp from any to 169.254.169.254 user agent
  ```

### 3. Egress firewall blocking `*.amazonaws.com` for the agent

Pair backend isolation with the egress rule from [`04-isolation`](04-isolation-credential-and-egress-sandbox.md)
blocking outbound connections from `agent` (or via `--unshare-net`) to `sts.*.amazonaws.com`,
`sts.amazonaws.com`, and `dynamodb.*.amazonaws.com`.

## Verification

From inside the agent shell:

1. `aws-vault list` fails or lists no profiles/sessions.
2. `aws-vault exec <profile> -- true </dev/null` fails immediately without prompting the human's
   GUI session.
3. `curl -sS --max-time 2 http://169.254.169.254/latest/meta-data/` is rejected.
