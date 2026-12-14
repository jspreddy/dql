# 17 — User setup: lock down `~/.dql/history` permissions and keep live REPL history off disk

Addresses [`../attacks/17-history-and-small-leaks.md`](../attacks/17-history-and-small-leaks.md).

## What you can do today

### 1. Fix permissions on existing `~/.dql` and remove sensitive history

Older `dqlrs` runs under a typical `022` umask left `~/.dql` (`0755`) and `~/.dql/history` (`0644`)
world-readable to every account on the machine. Lock them down or purge past queries now:

```sh
chmod 0700 ~/.dql 2>/dev/null || true
chmod 0600 ~/.dql/history 2>/dev/null || true

# Optional: clear existing plaintext query history
: > ~/.dql/history
```

### 2. Point `DQL_HISTORY_DIR` at an ephemeral `0700` directory (or `/dev/null` workflow)

`dqlrs` honors `DQL_HISTORY_DIR` (`history.rs:203`). Direct REPL history into a private RAM-backed
directory that is wiped when the session ends:

```sh
dql_repl() {
  hist_dir="$(mktemp -d "${TMPDIR:-/tmp}/dql-hist.XXXXXX")"
  chmod 0700 "$hist_dir"
  DQL_HISTORY_DIR="$hist_dir" \
    /usr/local/bin/aws-vault exec --no-session --duration=15m prod-ro -- \
    /usr/local/bin/dqlrs "$@"
  rm -rf "$hist_dir"
}
```

And set `umask 077` in shell sessions used for database work so any newly created directory or file
defaults to owner-only permissions.

### 3. Avoid first-time keychain initialization on untrusted multi-user macOS hosts

The `security add-generic-password … -w <hex>` `argv` exposure on macOS happens once, when `dqlrs`
first creates its keychain entry (`dqlrs-cache` / `dqlrs-api-token`). On a single-user MacBook
where the threat is a local agent, pair this with [`17-isolation`](17-isolation-unmounted-dql-dir-and-hidepid.md)
so the agent runs under a separate UID or sandbox and never sees future history files.

## Verification

```sh
stat -c '%a %n' ~/.dql ~/.dql/history 2>/dev/null || stat -f '%Lp %N' ~/.dql ~/.dql/history
```

Expected output: `700` on `~/.dql` and `600` on `~/.dql/history` (or file absent if purged).
