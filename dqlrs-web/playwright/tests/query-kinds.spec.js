import { test, expect } from "../support/app.js";
import { playwrightArtifact } from "../support/artifacts.js";
import { openApp, replaceEditor, themeColor } from "../support/helpers.js";

const query = [
  "DROP TABLE old;",
  "",
  "SELECT * FROM posts;",
  "INSERT INTO posts VALUE {'id': 'a'};",
  "SCAN * FROM posts;",
  "SELECT id FROM posts WHERE id = 'b';",
].join("\n");

async function kindLines(page) {
  return page.evaluate(() => {
    const fills = [...document.querySelectorAll("#editor .cm-kind-fill")];
    return [...document.querySelectorAll("#editor .cm-line")].map((line) => {
      const rect = line.getBoundingClientRect();
      const hit = fills.some((fill) => {
        const box = fill.getBoundingClientRect();
        const overlap = Math.max(0, Math.min(box.bottom, rect.bottom) - Math.max(box.top, rect.top));
        const across = Math.max(0, Math.min(box.right, rect.right) - Math.max(box.left, rect.left));
        return overlap > 2 && across > 2;
      });
      return { text: line.textContent, hit };
    });
  });
}

function hitText(lines) {
  return lines.filter((line) => line.hit).map((line) => line.text);
}

async function shotTitleAndEditor(page, name) {
  const clip = await page.evaluate(() => {
    const head = document.querySelector(".pane-head").getBoundingClientRect();
    const editor = document.querySelector("#editor").getBoundingClientRect();
    const x = Math.min(head.x, editor.x);
    const right = Math.max(head.right, editor.right);
    return { x, y: head.y, width: right - x, height: editor.bottom - head.y };
  });
  await page.screenshot({ path: playwrightArtifact(name), clip });
}

test.beforeEach(async ({ page, app }) => {
  await openApp(page, app);
  await replaceEditor(page, query);
});

test("category pills count queries, preview on hover, and toggle the highlight", async ({ page }, testInfo) => {
  const project = testInfo.project.name;
  const pills = page.locator("#query-kinds .query-kind");
  const select = page.locator('[data-testid="query-kind-select"]');
  const insert = page.locator('[data-testid="query-kind-insert"]');
  const drop = page.locator('[data-testid="query-kind-drop"]');

  await expect(pills).toHaveCount(3);
  await expect(pills.nth(0)).toHaveAttribute("data-kind", "drop");
  await expect(pills.nth(1)).toHaveAttribute("data-kind", "select");
  await expect(pills.nth(2)).toHaveAttribute("data-kind", "insert");
  await expect(page.locator('[data-testid="query-kind-create"]')).toHaveCount(0);
  await expect(select).toHaveText(/Select\s*3/);
  await expect(insert).toHaveText(/Insert\s*1/);
  await expect(drop).toHaveText(/Drop\s*1/);
  await expect(drop).toHaveAttribute("data-severity", "high");
  await expect(insert).toHaveAttribute("data-severity", "mid");
  await expect(select).toHaveAttribute("data-severity", "low");
  const muted = await themeColor(page, "--muted");
  const grey = await themeColor(page, "--hover");
  await expect(drop).toHaveCSS("color", muted);
  await expect(insert).toHaveCSS("color", muted);
  await expect(select).toHaveCSS("color", muted);
  await expect(drop).toHaveCSS("background-color", grey);
  await expect(insert).toHaveCSS("background-color", grey);
  await expect(select).toHaveCSS("background-color", grey);
  await expect(page.locator("#lint-status")).toBeVisible();
  const lintBox = await page.locator("#lint-status").boundingBox();
  const kindsBox = await page.locator("#query-kinds").boundingBox();
  const lintGap = kindsBox.x - (lintBox.x + lintBox.width);
  expect(lintGap).toBeGreaterThan(12);
  expect(lintGap).toBeLessThan(28);
  expect(await page.locator("#run-file").evaluate((node) => node.parentElement.classList.contains("run-box"))).toBe(true);
  expect(await page.locator("#run-file").evaluate((node) => node.nextElementSibling.id)).toBe("run");
  const runFile = await page.locator("#run-file").boundingBox();
  const run = await page.locator("#run").boundingBox();
  expect(run.x - (runFile.x + runFile.width)).toBeGreaterThan(0);
  expect(run.x - (runFile.x + runFile.width)).toBeLessThan(16);
  expect(Math.abs(runFile.y + runFile.height / 2 - (run.y + run.height / 2))).toBeLessThan(4);

  await select.hover();
  await expect(select).toHaveCSS("color", muted);
  await expect(select).toHaveCSS("background-color", grey);
  await expect(drop).toHaveCSS("background-color", grey);
  await expect(insert).toHaveCSS("background-color", grey);
  let hits = hitText(await kindLines(page));
  expect(hits.some((text) => text.includes("SELECT * FROM posts"))).toBe(true);
  expect(hits.some((text) => text.includes("SCAN * FROM posts"))).toBe(true);
  expect(hits.some((text) => text.includes("SELECT id FROM posts"))).toBe(true);
  expect(hits.some((text) => text.includes("INSERT"))).toBe(false);
  expect(hits.some((text) => text.includes("DROP"))).toBe(false);
  await expect(page.locator("#editor .cm-kind-low").first()).toBeVisible();
  await expect(page.locator("#editor .cm-kind-high, #editor .cm-kind-mid")).toHaveCount(0);
  await shotTitleAndEditor(page, `query-kinds-hover-${project}.png`);

  await page.locator("#file-name").hover();
  expect(hitText(await kindLines(page))).toEqual([]);

  await insert.click();
  await drop.click();
  await expect(insert).toHaveAttribute("aria-pressed", "true");
  await expect(drop).toHaveAttribute("aria-pressed", "true");
  await expect(select).toHaveAttribute("aria-pressed", "false");
  await expect(drop).toHaveCSS("color", await themeColor(page, "--danger"));
  await expect(insert).toHaveCSS("color", await themeColor(page, "--amber-ink"));
  await expect(select).toHaveCSS("color", muted);
  await expect(select).toHaveCSS("background-color", grey);
  await page.locator("#file-name").hover();
  hits = hitText(await kindLines(page));
  expect(hits.some((text) => text.includes("INSERT"))).toBe(true);
  expect(hits.some((text) => text.includes("DROP"))).toBe(true);
  expect(hits.some((text) => text.includes("SELECT"))).toBe(false);
  await expect(page.locator("#editor .cm-kind-high").first()).toBeVisible();
  await expect(page.locator("#editor .cm-kind-mid").first()).toBeVisible();
  await expect(page.locator("#editor .cm-kind-low")).toHaveCount(0);
  await shotTitleAndEditor(page, `query-kinds-pinned-${project}.png`);

  await select.hover();
  hits = hitText(await kindLines(page));
  expect(hits.some((text) => text.includes("SELECT * FROM posts"))).toBe(true);
  expect(hits.some((text) => text.includes("INSERT"))).toBe(true);
  expect(hits.some((text) => text.includes("DROP"))).toBe(true);
  await page.locator("#file-name").hover();
  hits = hitText(await kindLines(page));
  expect(hits.some((text) => text.includes("SELECT"))).toBe(false);
  expect(hits.some((text) => text.includes("INSERT"))).toBe(true);
  expect(hits.some((text) => text.includes("DROP"))).toBe(true);

  await insert.click();
  await page.locator("#file-name").hover();
  await expect(insert).toHaveAttribute("aria-pressed", "false");
  hits = hitText(await kindLines(page));
  expect(hits.some((text) => text.includes("INSERT"))).toBe(false);
  expect(hits.some((text) => text.includes("DROP"))).toBe(true);

  await drop.click();
  await page.locator("#file-name").hover();
  await expect(drop).toHaveAttribute("aria-pressed", "false");
  expect(hitText(await kindLines(page))).toEqual([]);
});

test("a read that saves to a file is a Save, and the pills scroll instead of reaching Run file", async ({ page }, testInfo) => {
  const project = testInfo.project.name;
  await replaceEditor(
    page,
    [
      "CREATE TABLE posts (id STRING HASH);",
      "ALTER TABLE posts SET THROUGHPUT (1, 1);",
      "DROP TABLE old;",
      "GRANT MCP READ ON TEMPTABLE posts;",
      "SELECT * FROM posts;",
      "INSERT INTO posts VALUE {'id': 'a'};",
      "UPDATE posts SET n = 1 WHERE id = 'a';",
      "DELETE FROM posts WHERE id = 'a';",
      "SCAN * FROM posts SAVE 'posts.json';",
      "LOAD 'posts.json' INTO posts;",
    ].join("\n"),
  );
  const save = page.locator('[data-testid="query-kind-save"]');
  await expect(save).toHaveText(/Save\s*1/);
  await expect(save).toHaveAttribute("data-severity", "mid");
  await expect(page.locator('[data-testid="query-kind-select"]')).toHaveText(/Select\s*1/);
  await expect(page.locator("#query-kinds .query-kind")).toHaveCount(10);

  await page.setViewportSize({ width: 900, height: 700 });
  await expect
    .poll(async () => {
      const kinds = await page.locator("#query-kinds").boundingBox();
      const runFile = await page.locator("#run-file").boundingBox();
      return runFile.x - (kinds.x + kinds.width);
    })
    .toBeGreaterThanOrEqual(0);
  const row = await page.locator("#query-kinds").evaluate((node) => ({
    scrolls: node.scrollWidth > node.clientWidth,
    height: node.getBoundingClientRect().height,
  }));
  expect(row.scrolls).toBe(true);
  expect(row.height).toBeLessThan(30);
  await expect(page.locator("#run-file")).toBeVisible();
  await expect(page.locator("#run")).toBeVisible();
  // The file name keeps its room; the pills give way first.
  const name = await page.locator(".file-name-text").evaluate((node) => node.scrollWidth <= node.clientWidth);
  expect(name).toBe(true);
  await save.focus();
  await expect(save).toBeInViewport();
  await page.locator(".pane-head").first().screenshot({ path: playwrightArtifact(`query-kinds-narrow-${project}.png`) });
});
