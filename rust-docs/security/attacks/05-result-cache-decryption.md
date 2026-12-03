# 05. Cached query results, decrypted

> **Status: fixed by default** by [`05-fix`](../attack-fixes/05-fix-memory-only-results-by-default.md).
> `dqlrs web` keeps query results in memory and writes none to disk, and it removes result files
> an earlier run left in the workspace. Routes (1) and (3) find nothing. Route (2) needs a browser
> session ([`01-fix`](../attack-fixes/01-fix-one-time-bootstrap-and-host-check.md),
> [`02-fix`](../attack-fixes/02-fix-role-scoped-credentials-and-dot-paths.md)). With the opt-in
> `--persist-results`, results are sealed files as below and the cache key (03) still opens them.

**Severity:** High. **Found by:** both; the connection-folder limit by Cursor. **Needs:** a shell
as the person's OS user. **Under `aws-vault exec`:** unchanged through the key or the running
server; the second-server route is limited to memory and DynamoDB Local connections.

## What happens

`dqlrs web` stores each run (statement, columns, and every row) in
`<workspace>/.dqlrs-cache/<conn-sha256>/results/<script-sha256>/query_result_<ms>.json`, up to
50 per `.dql` file, sealed with AES-256-GCM, mode `0600`. Without the key the files are opaque.
A same-user agent has three ways in:

1. **Decrypt with the cache key** (both): read the raw 32-byte key (03), strip the 1-byte version
   prefix (`0x01`) and the 12-byte nonce, and decrypt the remaining AES-256-GCM ciphertext and
   16-byte tag (`cache_seal.rs:322`). (An earlier note called the prefix `"dqlrs-seal-v1"`; the
   binary writes a single byte `1`.) No AWS credentials are needed.
2. **Ask the running server** (both): `GET /api/query-results?path=<file>.dql` with a token from
   01, 02, or 03.
3. **Start a second server** (Claude): `dqlrs web --dir <workspace>` loads the same key and serves
   the history. This opens the person's folder only when it computes the same connection
   identity: `memory`, or the same DynamoDB Local endpoint. For an AWS connection, a server
   without credentials computes `"unknown"` and opens a different folder (Cursor).

These are rows the person saw, not rows they saved, so they are in scope.

## Reconciled

Claude reproduced (3) on the memory backend. Cursor pointed out that under `aws-vault`, an AWS
connection's folder is keyed by the STS identity, which a server without credentials cannot
compute. Both are right; (3) is narrower than first written, and (1) covers the AWS case.

## Reproduced

Claude: a stored result with a planted value had no plaintext match on disk; a second
`dqlrs web` on the same folder returned the value from `/api/query-results`.

Cursor, on the release `dqlrs` binary: decrypted `query_result_<ms>.json` offline with Python
`AESGCM(key).decrypt(blob[1:13], blob[13:], None)` (`blob[0] == 1`) and recovered the stored rows
without a server. Starting a second `dqlrs web --dir <workspace>` without AWS credentials created
`.dqlrs-cache/<sha256("unknown")>` and returned `{"results": []}` for an STS-keyed folder, while
offline decryption with `cache.key` still opened that STS-keyed result file.

## Code

- `web/query_cache.rs:18` `MAX_RESULTS = 50`, `save`.
- `session.rs:254` `session_identity`, `attach_connection_storage`.
- `cache_seal.rs:22, 306-333`: `VERSION = 1`, 12-byte nonce, AES-256-GCM, one 32-byte key per user.

## Fix

- Keep result history in memory by default; make disk caching opt-in (both).
- Gate the key on presence, or keep it from agents (03).
- If disk caching stays, keep it outside the workspace (Cursor).
