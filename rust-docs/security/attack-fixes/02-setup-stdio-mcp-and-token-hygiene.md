# 02 — User setup: prefer uncredentialed stdio MCP for editing; protect HTTP MCP tokens

Addresses [`../attacks/02-shared-token-api-escalation.md`](../attacks/02-shared-token-api-escalation.md)
on the shipped `dqlrs` binary before `02-fix` lands.

## Understanding the current binary's constraint

On the current `dqlrs` binary, enabling HTTP MCP (`dqlrs web --mcp` or turning the MCP pill on) and
giving the printed `"Authorization": "Bearer <token>"` to an agent gives that agent the **same
token** used by `/api/run` and `/api/mcp-access/grant`. No flag on the shipped binary separates the
two tokens yet; separating them today requires an external HTTP filter
([`02-isolation`](02-isolation-mcp-only-reverse-proxy.md)).

## Practical setup options today

### 1. When the agent only needs `.dql` authoring, linting, and cached schemas (no row grants)

Do **not** enable `--mcp` on the `aws-vault`-credentialed `dqlrs web` process. Instead:

1. Populate the workspace's sealed schema cache once as the person:
   ```bash
   aws-vault exec <profile> -- dqlrs web --load-tables --dir ~/dql-queries
   ```
2. Configure the coding agent to run **stdio** `dqlrs --mcp` **outside** `aws-vault` (for example
   against `-H localhost -p 8000` or with no AWS credentials; note that if the agent has a shell
   and can read `~/.config/dqlrs/cache.key` or `api-token`, see `03`):
   - `dqlrs --mcp` on stdio exposes `help`, `lint_query`, `lint_query_file`, `global_search`,
     `list_query_files`, `create_query_file`, `read_query_file`, and `update_query_file` without
     needing any HTTP bearer token in `.cursor/mcp.json` or `.mcp.json`.

### 2. When using `dqlrs web --mcp` for `request_access`

- Store the MCP server definition in the client's **user-level** config (outside `--dir`) rather
  than `<workspace>/.cursor/mcp.json` or `<workspace>/.mcp.json`, so untrusted workspace scripts
  and `GET /api/file` cannot read it from `--dir`.
- Treat the MCP pill's **Off** toggle as a polite disconnect rather than a security boundary: to
  actually cut off an agent that already saw the token, stop `dqlrs web`, delete the stored
  `api-token` (`rm ~/.config/dqlrs/api-token` on Linux without keyring, or `security
  delete-generic-password -s dqlrs-api-token -a dqlrs` on macOS), and restart `dqlrs web` without
  `--mcp`.

## Verification

- Check that no bearer token is committed or sitting inside `--dir`:
  `rg -uu "Bearer [0-9a-f]{64}" <workspace>`.
