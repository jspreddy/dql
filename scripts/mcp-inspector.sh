#!/usr/bin/env bash
# Run the MCP Inspector (https://github.com/modelcontextprotocol/inspector) against dqlrs.
#
#   scripts/mcp-inspector.sh stdio [inspector args...]       web UI, dqlrs --mcp on the examples
#   scripts/mcp-inspector.sh http [URL] [inspector args...]  web UI, a running dqlrs web's /mcp
#   scripts/mcp-inspector.sh cli [inspector args...]         CLI, dqlrs --mcp on the examples
#   scripts/mcp-inspector.sh check                           CLI: list tools, check the core ones
#
# The Inspector is pinned in tools/mcp-inspector. Its server settings go in a config file this
# script writes to a private temporary folder and deletes on exit, so the HTTP token never
# appears in a process list. The Inspector keeps secrets in memory only
# (MCP_INSPECTOR_SECRET_STORE=memory), so nothing it is given is written to disk.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
tool="$root/tools/mcp-inspector"
binary="${DQLRS_BIN:-$root/rust-impl/target/debug/dqlrs}"
mode="${1:-stdio}"
shift || true

if ! node -e 'const [a,b]=process.versions.node.split(".").map(Number);process.exit((a===22&&b>=23)||(a===24&&b>=22)||a>=26?0:1)'; then
    echo "The MCP Inspector needs Node 22.23.4+, 24.22.1+ or 26.12.1+; this is $(node --version)." >&2
    exit 1
fi
if [[ ! -f "$tool/node_modules/.package-lock.json" || "$tool/package-lock.json" -nt "$tool/node_modules/.package-lock.json" ]]; then
    (cd "$tool" && npm ci --no-fund --no-audit --ignore-scripts)
fi
inspector="$tool/node_modules/.bin/mcp-inspector"

export MCP_INSPECTOR_SECRET_STORE=memory
export DO_NOT_TRACK=1
work="$(mktemp -d)"
chmod 700 "$work"
trap 'rm -rf "$work"' EXIT
config="$work/mcp.json"

# dqlrs --mcp on the bundled examples, against DynamoDB Local (as `just mcp`).
write_stdio_config() {
    if [[ ! -x "$binary" ]]; then
        echo "dqlrs was not found at $binary. Build it with: cd rust-impl && cargo build -p dql-cli" >&2
        exit 1
    fi
    python3 - "$config" "$binary" "$root/dqlrs-web/examples" "${DQL_HOST:-localhost}" "${DQL_PORT:-8000}" "${AWS_REGION:-us-west-1}" <<'EOF'
import json, os, sys
path, binary, examples, host, port, region = sys.argv[1:]
env = {
    "AWS_ACCESS_KEY_ID": os.environ.get("AWS_ACCESS_KEY_ID", "fakeid"),
    "AWS_SECRET_ACCESS_KEY": os.environ.get("AWS_SECRET_ACCESS_KEY", "fakekey"),
    "AWS_REGION": region,
    "AWS_EC2_METADATA_DISABLED": "true",
    # No terminal to unlock the cache key in: run without the disk caches.
    "DQLRS_NO_CACHE_PROMPT": "1",
}
server = {
    "command": binary,
    "args": ["--mcp", "--dir", examples, "-H", host, "-p", port, "-r", region],
    "env": env,
}
with open(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600), "w") as out:
    json.dump({"mcpServers": {"dqlrs": server}}, out)
EOF
}

# A running `dqlrs web --mcp`: its /mcp URL and the bearer token from Agent setup.
write_http_config() {
    local url="$1"
    local token="${DQLRS_MCP_TOKEN:-}"
    if [[ -z "$token" ]]; then
        if [[ ! -t 0 ]]; then
            echo "Set DQLRS_MCP_TOKEN to the token from Agent setup in dqlrs web." >&2
            exit 1
        fi
        read -r -s -p "MCP token (from Agent setup in dqlrs web; New config makes one): " token
        echo
    fi
    token="${token#Bearer }"
    TOKEN="$token" python3 - "$config" "$url" <<'EOF'
import json, os, sys
path, url = sys.argv[1:]
server = {"type": "streamable-http", "url": url, "headers": {"Authorization": "Bearer " + os.environ["TOKEN"]}}
with open(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600), "w") as out:
    json.dump({"mcpServers": {"dqlrs-web": server}}, out)
EOF
}

case "$mode" in
    stdio)
        write_stdio_config
        "$inspector" --web --config "$config" "$@"
        ;;
    http)
        url="http://127.0.0.1:8765/mcp"
        if [[ $# -gt 0 && "$1" != -* ]]; then
            url="$1"
            shift
        fi
        write_http_config "$url"
        "$inspector" --web --config "$config" "$@"
        ;;
    cli)
        write_stdio_config
        "$inspector" --cli --config "$config" --server dqlrs "$@"
        ;;
    check)
        write_stdio_config
        listed="$("$inspector" --cli --config "$config" --server dqlrs --method tools/list 2>/dev/null)"
        LISTED="$listed" python3 - <<'EOF'
import json, os, sys
names = {tool["name"] for tool in json.loads(os.environ["LISTED"])["tools"]}
want = {"help", "lint_query", "request_access", "read_granted_table", "list_tables"}
missing = sorted(want - names)
if missing:
    sys.exit(f"MCP Inspector: dqlrs did not list {', '.join(missing)}")
print(f"MCP Inspector reached dqlrs over stdio: {len(names)} tools, including {', '.join(sorted(want))}")
EOF
        # The Inspector checks each result against the tool's outputSchema and fails on a mismatch.
        cli=("$inspector" --cli --config "$config" --server dqlrs --method tools/call)
        "${cli[@]}" --tool-name help --tool-arg topic=select > /dev/null 2>&1
        "${cli[@]}" --tool-name lint_query --tool-arg "text=SCAN FROM;" > /dev/null 2>&1
        "${cli[@]}" --tool-name list_query_files > /dev/null 2>&1
        "${cli[@]}" --tool-name global_search --tool-arg query=posts > /dev/null 2>&1
        # An error is text only, with isError, so it never fails the schema check.
        set +e
        "${cli[@]}" --tool-name lint_query > "$work/error.json" 2> /dev/null
        set -e
        python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); assert d["isError"] and "structuredContent" not in d, d' "$work/error.json"
        echo "MCP Inspector checked help, lint_query, list_query_files and global_search results against their output schemas"
        ;;
    *)
        echo "usage: $0 stdio|http [URL]|cli|check [inspector args...]" >&2
        exit 2
        ;;
esac
