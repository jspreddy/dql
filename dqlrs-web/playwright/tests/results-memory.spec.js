import fs from "node:fs";
import path from "node:path";
import { test, expect } from "../support/app.js";
import { playwrightArtifact } from "../support/artifacts.js";
import { openApp, openResultPane, pressMod, replaceEditor } from "../support/helpers.js";

// Attack 05 (rust-docs/security/attacks/05-result-cache-decryption.md): by default the server
// keeps query results in memory, so no row a person viewed is left on disk to decrypt.

function filesUnder(dir) {
  if (!fs.existsSync(dir)) return [];
  return fs.readdirSync(dir, { recursive: true }).map((name) => String(name));
}

test("query results stay in memory: history survives a reload, the disk holds none", async ({ page, app }, testInfo) => {
  await openApp(page, app);
  const marker = `planted${Date.now().toString(36)}`;
  const local = `pw${Date.now().toString(36)}${Math.random().toString(36).slice(2, 8)}`;
  fs.writeFileSync(path.join(app.workspace, "queries", "seen.csv"), `id,label\na,${marker}\n`);
  await replaceEditor(page, `CREATE LOCALTABLE ${local} AS './seen.csv';\nSCAN * FROM ${local};`);
  await pressMod(page, "A");
  await page.locator("#run").click();
  await expect(page.locator('[data-testid="run-status-ok"]')).toHaveCount(2);
  await openResultPane(page, "history");
  await expect(page.locator(".query-result")).toHaveCount(2);

  // The server holds them: a reload, or another tab, still shows the history.
  await page.reload();
  await expect(page.locator("#file-name")).toHaveText("edit.dql");
  await openResultPane(page, "history");
  await expect(page.locator(".query-result")).toHaveCount(2);
  await expect(page.locator(".query-result").nth(1)).toContainText(marker);
  await page.screenshot({ path: playwrightArtifact(`results-memory-${testInfo.project.name}.png`) });

  const cache = path.join(app.workspace, ".dqlrs-cache");
  const stored = filesUnder(cache);
  expect(stored.filter((name) => name.includes("query_result_") || name.split(path.sep).includes("results"))).toEqual([]);
  for (const name of stored) {
    const file = path.join(cache, name);
    if (fs.statSync(file).isFile()) expect(fs.readFileSync(file).includes(marker)).toBe(false);
  }

  // Clearing works the same way.
  await page.locator("#clear-results").click();
  await expect(page.locator(".query-result")).toHaveCount(0);
  await page.reload();
  await openResultPane(page, "history");
  await expect(page.locator(".query-result")).toHaveCount(0);
});
