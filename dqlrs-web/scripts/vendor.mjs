#!/usr/bin/env node
// Writes static/vendor/ from the npm packages pinned in package.json.
//
//   npm run vendor           # regenerate the files (just web-vendor)
//   npm run vendor -- --check  # fail if the committed files differ (just web-vendor-check)
//
// The files stay committed: the dqlrs binary bundles static/ as it is (include_dir!), so building
// it needs no Node. This script is the only way they should change.
//
// - codemirror.js: one tree-shaken bundle of CodeMirror and Lezer. Its entry is generated from the
//   names that static/*.js imports, so only those and what they use are kept. The import map in
//   static/index.html points every CodeMirror and Lezer package name at this one file.
// - mermaid.js: mermaid's ESM build and its chunks as one module. The page imports it only when a
//   diagram is shown.
// - fonts/: the Noto Sans files and licence from @fontsource-variable/noto-sans. noto-sans.css is
//   written by hand and is not touched.
// - icons/ are copied from Google's material-design-icons repository, not npm, and are not
//   touched.
import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync, mkdirSync, copyFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";

const root = fileURLToPath(new URL("..", import.meta.url));
const staticDir = join(root, "static");
const vendorDir = join(staticDir, "vendor");
const modules = join(root, "node_modules");

// The packages that make up codemirror.js. A bare import of one of these in static/*.js becomes
// a named export of the bundle.
export const CODEMIRROR_PACKAGES = [
  "@codemirror/commands",
  "@codemirror/language",
  "@codemirror/state",
  "@codemirror/streamparser",
  "@codemirror/view",
  "@lezer/common",
  "@lezer/highlight",
];

// mermaid.js is 5.4 MB, and every version that is committed stays in git history for good. It is
// locked to this version: the build refuses any other, and tests/vendor.test.mjs fails unless
// package.json pins it exactly. To move it, change this line and package.json together, then
// run `npm install` and `just web-vendor`.
export const MERMAID_VERSION = "12.3.0";

const FONT_FILES = [
  "noto-sans-latin-ext-wght-italic.woff2",
  "noto-sans-latin-ext-wght-normal.woff2",
  "noto-sans-latin-wght-italic.woff2",
  "noto-sans-latin-wght-normal.woff2",
];

// Every `import { a, b as c } from "<package>"` in the app's own modules, by package.
// `./vendor/codemirror.js` counts as @codemirror/streamparser, for dql-tokens.js, which imports
// the bundle by path so it also loads in Node for the unit tests.
export function importedNames(dir = staticDir) {
  const byPackage = new Map(CODEMIRROR_PACKAGES.map((name) => [name, new Set()]));
  const pattern = /import\s*\{([^}]*)\}\s*from\s*["']([^"']+)["']/g;
  for (const file of readdirSync(dir)) {
    if (!file.endsWith(".js")) continue;
    const source = readFileSync(join(dir, file), "utf8");
    for (const [, names, from] of source.matchAll(pattern)) {
      const pkg = from === "./vendor/codemirror.js" ? "@codemirror/streamparser" : from;
      if (!byPackage.has(pkg)) continue;
      for (const part of names.split(",")) {
        const name = part.trim().split(/\s+as\s+/)[0].trim();
        if (name) byPackage.get(pkg).add(name);
      }
    }
  }
  return byPackage;
}

export function codemirrorEntry(byPackage = importedNames()) {
  const lines = [];
  for (const [pkg, names] of byPackage) {
    if (names.size) lines.push(`export { ${[...names].sort().join(", ")} } from "${pkg}";`);
  }
  return `${lines.join("\n")}\n`;
}

async function bundle(options) {
  const result = await build({
    bundle: true,
    format: "esm",
    minify: true,
    write: false,
    logLevel: "error",
    absWorkingDir: root,
    ...options,
  });
  return Buffer.from(result.outputFiles[0].contents);
}

function installedVersion(pkg) {
  return JSON.parse(readFileSync(join(modules, pkg, "package.json"), "utf8")).version;
}

async function generate(out) {
  const mermaid = installedVersion("mermaid");
  if (mermaid !== MERMAID_VERSION) {
    throw new Error(
      `mermaid is locked to ${MERMAID_VERSION}, but ${mermaid} is installed. ` +
        "Run `npm ci`, or move the lock in scripts/vendor.mjs on purpose.",
    );
  }
  mkdirSync(join(out, "fonts"), { recursive: true });
  writeFileSync(
    join(out, "codemirror.js"),
    await bundle({
      stdin: { contents: codemirrorEntry(), resolveDir: root, sourcefile: "codemirror-entry.js" },
      // CodeMirror marks its packages side-effect free; this keeps only the exports above.
      treeShaking: true,
    }),
  );
  writeFileSync(
    join(out, "mermaid.js"),
    await bundle({ entryPoints: [join(modules, "mermaid/dist/mermaid.esm.min.mjs")] }),
  );
  const fonts = join(modules, "@fontsource-variable/noto-sans");
  for (const file of FONT_FILES) copyFileSync(join(fonts, "files", file), join(out, "fonts", file));
  copyFileSync(join(fonts, "LICENSE"), join(out, "fonts", "OFL.txt"));
}

// The generated files, relative to static/vendor/.
const GENERATED = ["codemirror.js", "mermaid.js", ...FONT_FILES.map((f) => `fonts/${f}`), "fonts/OFL.txt"];

async function main() {
  const check = process.argv.includes("--check");
  if (!check) {
    await generate(vendorDir);
    console.log(`wrote ${GENERATED.length} files to static/vendor/`);
    return;
  }
  const out = mkdtempSync(join(tmpdir(), "dqlrs-vendor-"));
  try {
    await generate(out);
    const stale = GENERATED.filter((file) => {
      try {
        return !readFileSync(join(out, file)).equals(readFileSync(join(vendorDir, file)));
      } catch {
        return true;
      }
    });
    if (stale.length) {
      console.error(`static/vendor/ is out of date: ${stale.join(", ")}. Run \`just web-vendor\`.`);
      process.exit(1);
    }
    console.log("static/vendor/ matches the pinned npm packages");
  } finally {
    rmSync(out, { recursive: true, force: true });
  }
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) await main();
