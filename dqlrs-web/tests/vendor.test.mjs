// The CodeMirror bundle in static/vendor is tree-shaken to the names the app imports. These
// tests catch an import the bundle doesn't provide before a browser test does. `just
// web-vendor-check` compares the committed files with a fresh build.
import { readFileSync } from "node:fs";
import { expect, test } from "vitest";
import { CODEMIRROR_PACKAGES, MERMAID_VERSION, codemirrorEntry, importedNames } from "../scripts/vendor.mjs";

test("the bundle exports every CodeMirror and Lezer name the app imports", async () => {
  const bundle = await import("../static/vendor/codemirror.js");
  const missing = [];
  for (const [pkg, names] of importedNames()) {
    for (const name of names) if (!(name in bundle)) missing.push(`${name} (${pkg})`);
  }
  expect(missing).toEqual([]);
});

test("the import map sends every bundled package to the bundle", () => {
  const page = readFileSync(new URL("../static/index.html", import.meta.url), "utf8");
  const map = JSON.parse(page.match(/<script type="importmap">([\s\S]*?)<\/script>/)[1]).imports;
  for (const pkg of CODEMIRROR_PACKAGES) expect(map[pkg]).toBe("/vendor/codemirror.js");
  expect(map.mermaid).toBe("/vendor/mermaid.js");
});

test("the entry lists each imported name once, by package", () => {
  const entry = codemirrorEntry(
    new Map([
      ["@codemirror/state", new Set(["EditorState", "Prec"])],
      ["@codemirror/view", new Set()],
    ]),
  );
  expect(entry).toBe('export { EditorState, Prec } from "@codemirror/state";\n');
});

test("mermaid is pinned to exactly the locked version", () => {
  const pkg = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8"));
  const lock = JSON.parse(readFileSync(new URL("../package-lock.json", import.meta.url), "utf8"));
  expect(pkg.dependencies.mermaid).toBe(MERMAID_VERSION);
  expect(lock.packages["node_modules/mermaid"].version).toBe(MERMAID_VERSION);
});
