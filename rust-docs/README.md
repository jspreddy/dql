# DQL Rust client (`dqlrs`)

[![Check](https://github.com/jspreddy/dql/actions/workflows/check.yml/badge.svg)](https://github.com/jspreddy/dql/actions/workflows/check.yml)

User guide for the Rust implementation of DynamoDB Query Language. The CLI
binary is `dqlrs`. Source lives in [`rust-impl/`](../rust-impl/). Maintainer
notes are in [`rust-impl/README.md`](../rust-impl/README.md).

This repository ([jspreddy/dql](https://github.com/jspreddy/dql)) is a fork of
[stevearc/dql](https://github.com/stevearc/dql).

## Documentation map

| Where | What |
| --- | --- |
| This file | Install, connect, flags, statements, web UI, `--serve`, notebook |
| [migration-from-python.md](migration-from-python.md) | Differences from the Python client |
| [architecture.html](architecture.html) | Crate, module, and runtime diagrams |
| [packaging.html](packaging.html) | How `dqlrs` is packaged, installed, and run (web assets included) |
| [notebook.html](notebook.html) | How `dqlrs notebook` installs, configures, and launches kernels |
| [release-plans.md](release-plans.md) | Plans for prebuilt binaries and a `dqlrs update` command |
| [`metrics/`](metrics/) | How long the rewrite took and what it cost: [by day](metrics/rewrite-metrics.html), [by hour](metrics/rewrite-metrics-hours.html), [Plotly charts](metrics/work-metrics.html) |
| [`plans/`](plans/README.md) | Architecture notes, testing strategy, open design debt, and the archive of finished plans (including the security design) |
| [`security/summary.html`](security/summary.html) | One page: a summary table of the 17 attacks, then each attack and its fix, setup, and isolation answers, with diagrams |
| [`security/review.html`](security/review.html) | Code review and full commit/file inventory from `v-rust` to `feat/security` |
| [`security/attacks/`](security/attacks/README.md) | Ways an agent on the same machine can get around the data-access model, with fixes |
| [`security/attack-fixes/`](security/attack-fixes/README.md) | Proposed `dqlrs` code fixes, `aws-vault` user setup steps, and OS/filesystem isolation per attack |

## Install

**Install script**, with no Rust needed. On macOS, Linux and WSL:

```bash
curl -fsSL https://raw.githubusercontent.com/jspreddy/dql/v-rust/scripts/install-dqlrs.sh | sh
```

On Windows, in PowerShell:

```powershell
irm https://raw.githubusercontent.com/jspreddy/dql/v-rust/scripts/install-dqlrs.ps1 | iex
```

Both download the newest release for your platform from the
[Releases page](https://github.com/jspreddy/dql/releases), check its SHA-256,
and install `dqlrs`. Options and manual downloads:
[Install in the main README](../README.md#install). The scripts are
[`scripts/install-dqlrs.sh`](../scripts/install-dqlrs.sh) and
[`scripts/install-dqlrs.ps1`](../scripts/install-dqlrs.ps1).

To build from source instead, use [Rust/Cargo](https://rustup.rs/):

**Latest release**, from the git URL (no checkout needed). Releases are tagged
`dqlrs-<version>`:

```bash
cargo install --git https://github.com/jspreddy/dql.git --tag dqlrs-0.7.11 \
  --locked --root ~/.local dql-cli
```

**Latest on `v-rust`**, the newest changes, released or not:

```bash
cargo install --git https://github.com/jspreddy/dql.git --branch v-rust \
  --locked --root ~/.local dql-cli
```

Run either command again to update. Plans for a `dqlrs update` command are in
[release-plans.md](release-plans.md).

**Local release build:**

```bash
cd rust-impl
cargo build --release -p dql-cli
install -m 0755 target/release/dqlrs ~/.local/bin/dqlrs
```

**From a git checkout** on the **`v-rust`** branch (the Cargo workspace is not
at the repository root):

```bash
git clone https://github.com/jspreddy/dql.git
cd dql
git checkout v-rust
cd rust-impl
cargo install --path crates/dql-cli --locked --root ~/.local
```

The binary is `~/.local/bin/dqlrs`. Add that directory to your `PATH` if needed.

## Connect

| Mode | How |
| --- | --- |
| Live AWS | `dqlrs` (default when `-H` is unset; uses the AWS SDK credential chain) |
| DynamoDB Local | `dqlrs -H localhost -p 8000` (start one with `dqlrs dynamo start`) |
| In-memory (offline) | `DQL_BACKEND=memory dqlrs …` |

Region defaults to `AWS_REGION`, else `us-west-1`. Override with `-r`.

Config and history paths: `~/.config/dql.json` and `~/.dql/history`.

You can use `$HOME/.aws/credentials` or `AWS_ACCESS_KEY_ID` /
`AWS_SECRET_ACCESS_KEY`.

## Usage and flags

```text
dqlrs [options]          Start the REPL (or run -c)
dqlrs web [options]      Serve the query editor and table browser
dqlrs web --init-examples
                         Start a new workspace in an empty folder from the examples
dqlrs notebook           Start JupyterLab with a DQL (Rust) kernel (this binary)

-c, --command <command>  Run this command and exit
-r, --region <region>    AWS region
-H, --host <host>        Local DynamoDB host
-p, --port <port>        Local DynamoDB port (default 8000)
    --json               With -c, print results as JSON
    --serve              Headless JSON-lines worker (stdio, or --bind on loopback)
    --bind <ADDR>        With --serve, listen on loopback HOST:PORT (or PORT as 127.0.0.1:PORT)
    --mcp                MCP tools. Alone, stdio. With web, HTTP at /mcp
    --listen <ADDR>      With web, listen on loopback HOST:PORT (default 127.0.0.1:8765)
    --dir <DIR>          With web or --mcp, folder of .dql files (default: current directory)
    --load-tables        With web, load every table definition (with progress)
                         before the server starts
    --init-examples      With web, after a confirm: git init an empty folder, copy the
                         examples in, and commit them
    --local              With web, start DynamoDB Local on --port (default 8000), or use
                         the one already there, and connect to it
    --dynamodb <MODE>    With web --init-examples or --local, run DynamoDB Local with java
                         or docker (--init-examples: or skip; else it asks, with --yes it skips)
    --yes                With web --init-examples, skip the confirmation
    --version            Print the version and exit
    -h, --help           Print help
```

## Statements and meta-commands

DQL statements: `SELECT`, `SCAN`, `INSERT`, `UPDATE`, `DELETE`, `CREATE`,
`DROP`, `ALTER`, `DUMP`, `LOAD`, `EXPLAIN`, `ANALYZE`.

In the REPL, type `help` or `help <statement>`. Meta-commands include `opt`,
`ls`, `use`, `local`, `file`, `throttle`, `unthrottle`, `whoami`, `unlock`, `shell`,
`clear`, `exit`, and `version`. Build with `--features watch` to enable the
`watch` CloudWatch dashboard.

Output formats (via `opt format`): `smart`, `column`, `expanded`, `json`,
`rich`. Non-TUI paths can page with `opt display less`.

## Web UI (`dqlrs web`)

`dqlrs web` serves the query editor and table browser on `127.0.0.1:8765`.
The server runs inside this binary. Browser assets are bundled with it.
`-H` and `-p` still choose DynamoDB Local; omit `-H` to use AWS.

```bash
dqlrs web -H localhost -p 8000
dqlrs web --listen 127.0.0.1:9000 --dir ~/queries
dqlrs web --init-examples --dir ~/dql-examples
dqlrs web --load-tables -H localhost -p 8000
```

`--load-tables` loads the table list and every table definition before the
server starts. In a terminal the first line names the connection (on AWS, the
region, account, and the role or user from STS) and the second shows a progress
bar and a count, then how many definitions loaded and how long it took. Only a table whose definition fails to
load gets its own line, a red cross with the error; the server starts either way.

`--init-examples` sets up an empty (or missing) folder before serving it. It
checks that the folder is empty and that git is properly installed and ready to
commit. For DynamoDB Local, which the examples run against, it checks for Java 17
or newer and for a running Docker with compose, and notes when DynamoDB Local
already answers on `localhost:8000`. It asks which to use (Java, Docker, or
skip), prints the plan, and asks before it changes anything (`--yes` skips both
questions and skips DynamoDB Local unless `--dynamodb java|docker` is given;
without a terminal `--yes` is required). Then it runs `git init`, copies
`dqlrs-web/examples` (bundled into the binary without its ignored caches), and
commits it as "Initialized dqlrs web examples".

The workspace caches (table definitions, local tables, and web query results)
are sealed with a cache key that dqlrs keeps only behind a password. The first
time a process needs the cache, dqlrs asks for that password:

- **CLI and REPL:** at the terminal, when stdin is a terminal.
- **`dqlrs web`:** in the page. A **Cache locked** pill reopens the form after
  **Not now**.
- **MCP over stdio, `--serve`, and the notebook:** never. They run without
  caches.
- **`DQLRS_NO_CACHE_PROMPT=1`:** never, in any mode. For scripts that run
  `dqlrs` from a terminal and should not wait for a password.

When nothing can ask, `dqlrs` skips its disk caches for that run and writes
nothing to `.dqlrs-cache`. A CLI run with piped stdin is one of those.

The first run asks you to choose a password (at least 8 characters). An older
readable cache key is wrapped with it and then deleted, so existing caches stay
readable. The wrapped key is kept in the login keychain on macOS, the Secret
Service on Linux, or a DPAPI-protected file on Windows, with a file in the
dqlrs config folder as the fallback. The files on disk stay encrypted while
dqlrs runs. If you forget the password, delete `cache.key.wrap` (or the
`dqlrs-cache-key-wrap` keychain item, or the Secret Service item) to start
over; the caches fill again as you work. See
[`password-wrapped-cache-key`](plans/password-wrapped-cache-key.md).

DynamoDB Local is not bundled. `--init-examples` starts it through
[`dqlrs dynamo start`](#dynamodb-local-dqlrs-dynamo) on port 8000. With Java it
downloads AWS's `dynamodb_local_latest.tar.gz` once into the shared folder,
checks it against AWS's published SHA-256, unpacks it, and starts it in the
background with this workspace's data in `.dynamodb-local/data` (ignored by
git). With Docker, it runs `docker compose up -d` with the examples'
`docker-compose.yml` (`amazon/dynamodb-local`, data in a named volume). Either
way it waits for `localhost:8000`, and when no `-H` was given the web UI serves
against it.

## DynamoDB Local (`dqlrs dynamo`)

```text
dqlrs dynamo list [--json]
dqlrs dynamo start [--java | --docker] [--port N|auto] [--dir DIR] [--data DIR]
dqlrs dynamo stop  [PORT | --all]
dqlrs dynamo clean [PORT | --all] [--purge] [--yes]
dqlrs dynamo logs  [PORT]
```

- **`list`** shows every server `dqlrs` started or can see: port, runtime, status,
  data, when it started, and who started it. Servers started some other way (a
  `java … DynamoDBLocal.jar` process or an `amazon/dynamodb-local` container)
  show as `other`.
- **`start`** uses Java when it is installed (17 or newer), else Docker, on port
  8000 unless `--port` says otherwise (`auto` takes the next free port). A
  stopped server starts again with the same settings. Java data goes in
  `DIR/.dynamodb-local/data`, or `--data`. Docker uses the workspace's
  `docker-compose.yml` when it is the examples' file, else a compose file it
  writes for that port.
- **`stop`** stops a server and keeps its data. **`clean`** stops a server
  `dqlrs` started and deletes its data (Java: the data folder; Docker:
  `docker compose down -v`). It asks first; `--yes` skips the question.
  `--purge` also removes the shared Java download or the Docker image.
- **`logs`** prints the Java log, or `docker logs`.
- A PORT can be left out when only one server is known. `--all` and `clean`
  never touch servers `dqlrs` did not start.

The shared folder is `~/.local/share/dqlrs/dynamodb-local` (`DQLRS_DYNAMO_HOME`
overrides it): `install/` holds the Java download, `instances/` a record and a
log per port, `compose/` the generated compose files.

`dqlrs web --local` connects the web UI to DynamoDB Local on `--port` (default
8000): it uses the server already answering there, or runs `dqlrs dynamo start`
for that port with this workspace's data. `--dynamodb java|docker` picks the
runtime; `-H` cannot be combined with it.

In `dqlrs web`, the endpoint chip shows a green dot while a local endpoint's
DynamoDB Local answers and a red one when it does not. Click it for the
server's runtime, data, start time, and the `dqlrs dynamo` commands for it.

From a checkout, `just web` builds `dqlrs`, starts DynamoDB Local when port 8000
is down, and opens the UI on `dqlrs-web/examples`. Details:
[`dqlrs-web/README.md`](../dqlrs-web/README.md).

## MCP (`dqlrs --mcp` and `dqlrs web --mcp`)

`dqlrs --mcp` speaks MCP on stdio. `dqlrs web --mcp` serves the same tools at
`/mcp` on the web host, using that process's session. An agent can search,
lint, and edit `.dql` files. It cannot run a query.

Each tool has a title, hints that say whether it only reads (all but
`create_query_file`, `update_query_file` and `request_access`), whether it
overwrites (`update_query_file`), and whether it asks DynamoDB (`list_tables`
and `describe_tables`), and an output schema for its result. A failed call
returns its message as text with `isError` set. When DynamoDB does not answer,
the message names the address, such as `DynamoDB is unreachable at
http://localhost:8000 (connection refused)`.

In `dqlrs web`, the MCP pill next to the endpoint shows whether `/mcp` is on.
It opens a menu with a switch to turn MCP on or off, the `/mcp` address, and
the Cursor (`.cursor/mcp.json`) or Claude (`.mcp.json`) config to copy, with
this server's token in it. That token works only on `/mcp`: it cannot call the
web API, run a query, approve an access request, or turn MCP back on. `dqlrs`
stores only the token's hash, so the menu shows the config only in the process
that made the token. After a restart, agents already set up keep working;
**New config** makes a new token and the old one stops working. Against live
AWS, the menu (and the startup output) also lists AWS credentials an agent could
use without `dqlrs`, such as keys in `~/.aws/credentials`; start `dqlrs` with
`aws-vault exec` and keep no keys on disk. The file
view and the MCP file tools also leave out hidden folders such as `.cursor` and
`.claude`. `--mcp` only sets where MCP starts. Off, `/mcp`
answers 404 and open agent streams close. Grants and pending access requests
stay, so turning MCP back on picks up where it was.

### MCP grants

Grant read access to a temp table while this server runs:

```sql
CREATE TEMPTABLE late_orders AS (SELECT * FROM orders WHERE status = 'late');
GRANT MCP READ ON TEMPTABLE late_orders;
```

`REVOKE MCP READ ON TEMPTABLE late_orders` takes one grant back.
`REVOKE MCP READ ALL` clears every grant. `SHOW MCP GRANTS` lists them.
In `dqlrs web`, a run that contains `GRANT MCP READ` asks before anything runs
and names the tables, because an agent can write a `GRANT` into a `.dql` file.
Only temp tables can be granted. A grant is not saved. `DROP TEMPTABLE`
removes it, and a new temp table of the same name is not granted.

With MCP on in `dqlrs web`, the agent then calls `list_granted_tables` and
`read_granted_table`. Those tools read the in-memory rows only. A read returns
100 rows by default and 1000 at most. Anywhere else, `GRANT` still succeeds and
adds: no agent can read it here, because only `dqlrs web` with MCP on serves
grants.

### Debugging with the MCP Inspector

The [MCP Inspector](https://github.com/modelcontextprotocol/inspector) is a
browser UI and CLI that connects to an MCP server, lists its tools, calls them
with arguments you type, and shows every protocol message. From a checkout of
this repository:

```bash
just mcp-inspect                  # web UI on dqlrs --mcp (stdio), examples folder, DynamoDB Local
just mcp-inspect http             # web UI on a running `just web` at http://127.0.0.1:8765/mcp
just mcp-inspect http http://127.0.0.1:9000/mcp
just mcp-inspect cli --method tools/list
just mcp-inspect cli --method tools/call --tool-name help --tool-arg topic=select
just mcp-inspect-check            # the Inspector's CLI lists the tools; no DynamoDB needed
```

- **Version:** the Inspector is pinned in `tools/mcp-inspector` and installed
  there on first use. It needs Node 22.23.4+, 24.22.1+ or 26.12.1+.
- **HTTP token:** `http` mode needs the `/mcp` token. It asks for it, or reads
  `DQLRS_MCP_TOKEN`. Copy it from **Agent setup** in `dqlrs web`; **New config**
  makes a new one when this process didn't make the current one.
- **Where settings live:** the script writes the Inspector's server settings,
  token included, to a private temporary file and deletes it on exit. The
  Inspector keeps secrets in memory only.
- **Stdio mode:** runs without the disk caches, since there is no terminal to
  unlock the cache key in.
- **Without a checkout:** point the Inspector at the binary yourself:
  `npx @modelcontextprotocol/inspector --cli dqlrs --mcp --dir . --method tools/list`.

## Headless worker (`--serve`)

`dqlrs --serve` keeps one `Session` and speaks **JSON-lines** (one JSON object
per line). It is not a TTY REPL: no ratatui, no pager, no `~/.dql_history`.
`--json` is implied. Mutually exclusive with `-c`.

```bash
# stdio (tests, embedding)
DQL_BACKEND=memory dqlrs --serve

# loopback TCP (notebook kernels and other tools)
dqlrs --serve --bind 127.0.0.1:7400
dqlrs --serve --bind 127.0.0.1:0    # prints `dqlrs serve listen 127.0.0.1:<port>` on stderr
dqlrs --serve --bind 7400           # same as 127.0.0.1:7400
```

`--bind` requires `--serve` and **refuses non-loopback** addresses (`0.0.0.0`,
public IPs) before listen. One TCP client at a time; extra connections are
dropped with `dqlrs serve refuse: already connected` on stderr. Disconnecting
keeps the process and session (reconnect is allowed). `{"op":"shutdown"}` exits
0.

Client ops: `exec` (DQL or meta text), `ping`, `shutdown`, `interrupt` (no-op
in v1). Each reply is one envelope:

```json
{"id":"1","ok":true,"kind":"items","items":[{"id":"a"}],"affected":null,"message":null,"partial":false}
```

During `exec`, the worker may emit **progress** lines *before* the envelope
(no `ok` field — older clients skip them):

```json
{"id":"1","event":"progress","done":25,"total":1000,"phase":"write"}
```

`phase` is `write` (INSERT / LOAD / UPDATE / DELETE) or `read` (paged SCAN /
SELECT). INSERT/LOAD emit at least `0`, each 25-item chunk, and the final count.

`kind` is `none` / `items` / `affected` / `status` / `schema` / `text`. Errors
use `"ok": false`, `"kind": "error"`, and `"error": {"code":"...","message":"..."}`
with `code` of `parse` | `runtime` | `unsupported` | `protocol`. The process
stays up.

Unsupported meta (envelope `unsupported`, no crash): `watch`, `clear` / `cls` /
`c`, `exit` / `quit` (use `op: shutdown`), `shell`.

This is **Rust-only**. Python `dql` has no `--serve`; notebook Python cells set
`DQL_PROGRESS_JSON=1` so `dql -c` prints the same progress events on stderr.
`-c --json` stays concatenated item objects (not this envelope).

## Notebook (`dqlrs notebook`)

How install, configuration, and kernel launch fit together:
[notebook.html](notebook.html).

After `cargo install`, the same binary can start JupyterLab:

```bash
dqlrs notebook --local --no-browser
# same:
dqlrs --notebook --local
# from another terminal:
dqlrs notebook --shutdown
```

Ctrl-C in the terminal that started Lab shuts the server down. `--shutdown`
stops a notebook server this command left running. If several are running, it
lists them and asks which ones to stop.

This does **not** embed Jupyter (too large). On first run it creates
`~/.local/share/dqlrs/notebook` (override with `DQLRS_NOTEBOOK_HOME`), installs
JupyterLab + ipykernel into a venv (via `uv` or `python3 -m venv`), writes a
**DQL (Rust)** kernelspec with `DQLRS_BIN` set to this executable, and launches
Lab on `127.0.0.1`. Later runs reuse the venv.

Needs Python 3.10+ or [uv](https://docs.astral.sh/uv/). `--local` points cells
at DynamoDB Local (`localhost:8000`) and sets dummy AWS keys if they are unset.
Start Local yourself; this command does not bundle it.

Saving a notebook drops cell outputs, so query results are not left in `.ipynb` files or their
checkpoints; `--save-outputs` keeps them. Lab's terminals are off, because they would inherit
the AWS credentials dqlrs was started with. Each start clears the `jupyter-config` folder and any
`sitecustomize.py` in the venv, and the notebook folder is readable only by you.

Repo checkout alternative (Python + Rust kernels): [`../notebook/README.md`](../notebook/README.md)
`./notebook/start.sh`.

## SAVE / LOAD

| Format | Extensions |
| --- | --- |
| JSON lines | `.json`, `.json.gz` |
| CSV | `.csv`, `.csv.gz` |
| MessagePack | `.msgpack`, `.msgpack.gz` (default binary) |

Legacy pickle (`.p` / `.pkl` / `.pickle`) is rejected; re-export from Python as
JSON or CSV first if needed.

In `dqlrs web`, `SAVE`, `LOAD`, and `CREATE LOCALTABLE` files must be inside the
workspace (`--dir`). Absolute paths, `..` above the workspace, hidden folders
such as `.cursor`, tool folders such as `node_modules`, and symlinks that lead
out are refused, since an agent can write a `.dql` file you run. The REPL and
`-c` take any path.

## Quick examples

```bash
dqlrs --version
dqlrs -c "ls"
dqlrs --json -c "SCAN * FROM mytable LIMIT 5"
dqlrs -H localhost -p 8000 -c "CREATE TABLE t (id STRING HASH KEY); SCAN * FROM t"
DQL_BACKEND=memory dqlrs -c "CREATE TABLE t (id STRING HASH KEY); INSERT INTO t (id) VALUES ('a'); SCAN * FROM t"
printf '%s\n' '{"op":"ping"}' '{"op":"shutdown"}' | DQL_BACKEND=memory dqlrs --serve
```

REPL examples:

```text
us-west-1> CREATE TABLE forum_threads (name STRING HASH KEY,
         >                             subject STRING RANGE KEY,
         >                             THROUGHPUT (4, 2));
us-west-1> INSERT INTO forum_threads (name, subject, views, replies)
         > VALUES ('Self Defense', 'Defense from Banana', 67, 4);
us-west-1> SCAN * FROM forum_threads;
us-west-1> SELECT * FROM forum_threads WHERE name = 'Self Defense';
```

Use `help` in the REPL for statement details.
