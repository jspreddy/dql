// Vite for the dqlrs web UI.
//
// `dqlrs` serves `static/` as it is: the files are plain ES modules, bundled into the binary by
// `include_dir!` (rust-impl/crates/dql-cli/src/web/server.rs). Vite adds a dev server with
// hot reload in front of a running `dqlrs web`, and `vite build`, which checks that the module
// graph resolves and bundles. Its output (`dist/`) is not what the binary ships.
//
//   just web -- --port 8765        # dqlrs web, the API and the sign-in
//   npm run dev                     # this dev server on 127.0.0.1:5173
//
// Open the launch link dqlrs prints with port 5173 instead of 8765. The session cookie it sets
// is for 127.0.0.1, which both ports share.
import { cpSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";

const here = (path) => fileURLToPath(new URL(path, import.meta.url));
const vendor = (file) => here(`./static/vendor/${file}`);

// The same names as the import map in static/index.html, which the browser uses when dqlrs
// serves the files directly.
const importMap = {
  "@codemirror/state": vendor("codemirror-state.js"),
  "@codemirror/view": vendor("codemirror-view.js"),
  "@codemirror/language": vendor("codemirror-language.js"),
  "@codemirror/commands": vendor("codemirror-commands.js"),
  "@codemirror/streamparser": vendor("streamparser.js"),
  "@lezer/common": vendor("lezer-common.js"),
  "@lezer/highlight": vendor("lezer-highlight.js"),
  "@marijn/find-cluster-break": vendor("find-cluster-break.js"),
  crelt: vendor("crelt.js"),
  "style-mod": vendor("style-mod.js"),
  "w3c-keyname": vendor("w3c-keyname.js"),
  mermaid: vendor("mermaid.js"),
};

const dqlrs = process.env.DQLRS_WEB_URL ?? "http://127.0.0.1:8765";
const devHost = "127.0.0.1";
const devPort = 5173;
const devOrigin = `http://${devHost}:${devPort}`;

// dqlrs refuses API requests whose Origin is not its own (a page on another loopback port is
// same-site). Only this dev server's own page is passed on as dqlrs's origin; any other
// Origin goes through unchanged, so dqlrs still refuses it.
const toDqlrs = {
  target: dqlrs,
  changeOrigin: true,
  configure(proxy) {
    proxy.on("proxyReq", (request) => {
      if (request.getHeader("origin") === devOrigin) {
        request.setHeader("origin", new URL(dqlrs).origin);
      }
    });
  },
};

// Icons are referenced by a path built at runtime (`/vendor/icons/${name}.svg`), so the bundle
// can't see them. Copy them, so `vite preview` shows a complete page.
const copyRuntimeAssets = {
  name: "dqlrs-copy-runtime-assets",
  apply: "build",
  closeBundle() {
    cpSync(here("./static/vendor/icons"), here("./dist/vendor/icons"), { recursive: true });
  },
};

// The bundle resolves these names itself, so the built page needs no import map.
const dropImportMap = {
  name: "dqlrs-drop-import-map",
  apply: "build",
  transformIndexHtml(html) {
    return html.replace(/\s*<script type="importmap">[\s\S]*?<\/script>/, "");
  },
};

export default defineConfig({
  root: here("./static"),
  publicDir: false,
  resolve: { alias: importMap },
  plugins: [dropImportMap, copyRuntimeAssets],
  server: {
    host: devHost,
    port: devPort,
    strictPort: true,
    proxy: {
      "/api": toDqlrs,
      // The launch link: dqlrs trades the code for a session cookie and redirects to `/`.
      "^/\\?launch=": toDqlrs,
    },
  },
  preview: { host: devHost, port: 4173, proxy: { "/api": toDqlrs, "^/\\?launch=": toDqlrs } },
  build: {
    outDir: here("./dist"),
    emptyOutDir: true,
    // mermaid is one large vendored module, loaded only when a diagram is shown.
    chunkSizeWarningLimit: 6000,
  },
});
