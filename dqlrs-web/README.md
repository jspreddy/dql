# DQLRS Web

A compact local UI for `.dql` files. On Query, the left side is the folder tree of the directory you start in. Right-click a file or folder there to create, duplicate, rename, move, or delete it. Drag an entry onto a folder to move it, or double-click its name to rename it. The top bar switches between a query editor and a table browser. On Tables, that same nav lists tables.

```bash
dqlrs web
dqlrs web -H localhost -p 8000 --dir /path/to/queries
dqlrs web --init-examples --dir /path/to/new-folder
just web
```

`dqlrs web --init-examples` turns an empty folder into a git repository holding a copy of `examples/`, committed as "Initialized dqlrs web examples", after a confirm. The examples are bundled into the binary at build time. It also offers to start DynamoDB Local, either by downloading it from AWS (Java 17 or newer) or with `examples/docker-compose.yml` (Docker).

The server is the `dqlrs` binary. `just web` builds it, serves `examples/`, and starts DynamoDB Local when port 8000 is down. Extra arguments are passed through to `dqlrs-web/run.sh`: `just web -- --port 9000`. `just web -- --aws` talks to AWS and does not start Local. Set `DQLRS_BIN` if `dqlrs` is not on `PATH` or under `rust-impl/target`. `--listen` stays on loopback.

In the editor, **Run selection** runs the highlighted text. With no highlight, it runs the query at the cursor. The query selection window is a blue border 5px out from that range, as one block when it covers more than one line. Selected text has its own highlight behind the glyphs, so syntax colors stay visible. When that selection covers only part of a line, the window still wraps the whole line. A circular play button sits just to the left of the window and runs that same range. Ctrl+Enter (⌘Enter on a Mac) does the same while the editor is focused. Results open underneath. An explain plan lists the table name, index, projection expression, key condition expression, filter expression, attribute names, and attribute values, then any other detail. The JSON toggle beside the Explain title shows those same fields in that order. Drag the handle along the top of the Results bar to change how tall that pane is; a double-click returns it to the usual height. While a query runs, a progress bar sits next to the Results title. The gutter shows a blue mark on that query, then a green check or a red cross. A query over several lines folds to its first line: hover the gutter for a chevron and a guide down to the query's last line, then click the chevron. Ctrl+Shift+[ folds the query at the cursor and Ctrl+Shift+] opens it (⌘⌥[ and ⌘⌥] on a Mac); Ctrl+Alt+[ and Ctrl+Alt+] fold and open every query. The editor is CodeMirror with a DQL mode: add words in `static/dql-tokens.js` to extend highlighting. Even reads get a light background. Writes (`insert`, `update`, `delete`, `drop`, `create`, `alter`, `load`) get a light red background, and even writes use a darker red so neighboring writes stay separate. A blank line ends a highlight and keeps the previous color. A comment that touches a query, above or below, uses that query's color. `DROP` and `DELETE` are red. **Write highlight** is Off, Minimal, or Row. Off draws no write mark. Minimal draws a red gutter bar. Row fills the write with a red background. **Even/odd highlight** turns the alternating bands on or off. Both choices are saved in the browser.

In the editor, `DESCRIBE posts;` prints that table's description, the same text as `ls posts`. `ls post*` prints the description when one table matches, and a list when several do. `SHOW TABLES LIKE 'alpha%';` returns matching table names (`%` is any sequence, `_` is one character). `ls alpha* refresh=True` lists or describes the glob and reloads cached descriptions. **Tables** lists `ls` output in the left nav. The refresh button beside the Tables title runs `ls refresh=true`, which drops the cached table descriptions and loads the list again. The search box uses the same glob patterns as `ls` (`nb_*`, `*foo*`, `foo-*`). Opening a table shows 50 rows at a time in the main pane. **Count**, next to Run, runs the current Scan or Query as `count(*)` and shows the number, with its capacity and time, in the pills beside it. It reads every matching item, so it costs the same capacity as reading them all. A Scan reads the whole table, or the whole index it uses, whatever its filters. So a Scan count asks first when DynamoDB reports more than 100,000 items in that table or index (from DescribeTable, which it updates about every six hours) or when the size can't be read. A sparse index on a big table doesn't ask. It asks once per table, and once per index, in a page. A Query count never asks. Keys mode has no Count.

**AI**, the third page in the top bar, gathers what MCP agents can reach in three panes. It adds to the MCP menu and the request panel, which work as before:

- **Left, Agents:** each agent is a chat, listed like files and tables on the other pages, newest activity first. An agent appears as soon as it connects, with the name it gave (its MCP `clientInfo`) and a green dot while connected; it drops off a minute after its last request. A chat keeps one name across reconnects and restarts; an agent that gives no name gets a chat per session. Grants and revokes from running .dql files have their own chat. A red mark shows a chat with a request waiting for you, and the AI tab counts them.
- **Middle, the agent's history:** a Chat | Timeline | Grants switch in its title bar picks one of three views, and the choice is kept for the next visit. Everything here is a record for you; nothing in it is sent to an agent.
  - **Chat:** the history as chat bubbles: what the agent asked for, Ran, Granted as or Denied, dqlrs refusing a request, and grants and revokes. Consecutive events from the same sender share one bubble, each with its own short title, time and request id. Each grant or deny has a small results button with the row count; it opens the rows Run returned in place. A request still waiting sits at the foot with the same Run, Grant and Deny as the request panel.
  - **Timeline:** newest first, one full-width card per request on a vertical line, colored by where it stands (waiting, granted, denied, revoked). A waiting request carries Run, its rows and the check, and Grant or Deny inside its card. A decided card keeps what Run showed, the check and the rows, with one line of what happened (Ran, 3 rows · Granted as mcp_r1 · Revoked mcp_r1). Those results are saved like query results: sealed with the cache key in `.dqlrs-cache/<connection>/grant-results/`, the newest 100 per connection, or in memory for the run when caches are off or locked.
  - **Grants:** the agent's live grants, each with its query, columns and row count. Inspect data shows the rows the agent can read, 200 at a time, read the same way the agent reads them.
  - **Restarts:** grants live in memory, so they end when dqlrs web stops. When a timeline carries on from an earlier run, a bar marks where dqlrs restarted, in Chat and Timeline, saying grants made before it no longer exist; a request granted before it reads **Ended by restart**.
- **Right, settings:** the MCP server (on/off switch, address, AWS credentials agents could use, and **Agent setup**, which opens the MCP menu with the config and its token), the temp tables agents may read, the reads seen since the window opened, and where timelines are kept.

Timelines are stored per workspace and connection in `.dqlrs-cache/<connection>/agent-chats.json`, sealed with the cache key, keeping the newest 500 events per agent. While the cache is locked or off they are kept in memory, and merged into the stored timeline once the cache unlocks.

Design guidelines, the shared components (`static/components.css`), and the latest design review are in [DESIGN.md](DESIGN.md).

## Front-end project

`dqlrs-web/` is an npm project (`package.json`, `package-lock.json`) with Vite, Vitest, and Biome. The browser code in `static/` is plain ES modules, and the `dqlrs` binary bundles and serves those files as they are, so building `dqlrs` needs no Node. The npm tools are for working on them:

| Command | npm script | What it does |
| --- | --- | --- |
| `just web-dev` | `npm run dev` | Vite dev server on `127.0.0.1:5173` with hot reload, in front of a running `just web`. `/api` and the launch link go to `dqlrs` (`DQLRS_WEB_URL`, default `http://127.0.0.1:8765`). |
| `just web-unit` | `npm test` | Vitest unit tests in `tests/*.test.mjs`. `npm run test:watch` reruns them on save. |
| `just web-lint` | `npm run lint` | Biome lint of `static/`, `tests/`, and `playwright/`. Warnings fail it, as errors do. `npm run lint:fix` applies safe fixes. The formatter is off, so existing files keep their layout. |
| `just web-vendor` | `npm run vendor` | Writes `static/vendor/` from the npm packages pinned in `package.json` (see below). `just web-vendor-check` (`npm run vendor -- --check`) fails when the committed files differ. |
| `just web-build` | `npm run build` | Vite production build into `dist/` (ignored by git). It checks that the module graph resolves and bundles; `npm run preview` serves it. The binary does not ship `dist/`. |

To work with the dev server, start `just web`, then `just web-dev`, and open the launch link `dqlrs` prints with port `5173` in place of `8765`. The session cookie is for `127.0.0.1`, which both ports share. The import names in the import map in `static/index.html` (`@codemirror/state`, `mermaid`, …) are repeated as aliases in `vite.config.js`; change both together.

### Vendored libraries

The libraries the page loads are npm dependencies pinned to exact versions in `package.json`. `just web-vendor` (`scripts/vendor.mjs`) writes them into `static/vendor/`, and those files are committed, so the binary bundles them with the rest of `static/` and building `dqlrs` needs no Node:

- `codemirror.js`: CodeMirror and Lezer as one bundle, tree-shaken by esbuild to the names `static/*.js` imports. The script finds those imports itself. The import map points every CodeMirror and Lezer package name at this file.
- `mermaid.js`: mermaid's ESM build as one module, loaded only when a diagram is shown.
- `fonts/`: the Noto Sans files and licence from `@fontsource-variable/noto-sans`. `fonts/noto-sans.css` is written by hand.
- `icons/` come from Google's material-design-icons repository, not npm, and the script leaves them alone.

`.gitattributes` marks the generated scripts as generated, so GitHub collapses them in diffs and `git diff` doesn't print them.

To update a library, change its version in `package.json`, run `npm install` and `just web-vendor`, and commit both. When you import a CodeMirror or Lezer name the app didn't use before, run `just web-vendor` too. `just web-unit` fails until the bundle exports it.

`just verify` runs `web-unit`, `web-lint`, `web-vendor-check`, and `web-build`. The recipes run `npm ci` when `node_modules` is missing or older than `package-lock.json`.

Playwright coverage lives in `playwright/`. `just web-test` runs the suite in system Chrome against a temporary copy of `playwright/fixtures` and DynamoDB Local. Pass Playwright arguments after `--`, for example `just web-test -- tests/editor.spec.js`. Review screenshots are off unless you pass `--with-screenshots` (`just web-test -- --with-screenshots`). From `playwright/`, `npm test` is the same suite, and `PLAYWRIGHT_SCREENSHOTS=1` turns the shots on.
