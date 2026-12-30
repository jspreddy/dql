import { test, expect } from "../support/app.js";
import { playwrightArtifact } from "../support/artifacts.js";
import { openApp, replaceEditor, themeColor } from "../support/helpers.js";

const query = ["SELECT *", "FROM posts", "WHERE id = 'a';", "", "SELECT 1;"].join("\n");

async function opacity(locator) {
  return locator.evaluate((node) => getComputedStyle(node).opacity);
}

test.beforeEach(async ({ page, app }) => {
  await openApp(page, app);
  await replaceEditor(page, query);
});

test("the gutter shows fold icons and guides for a multiline query", async ({ page }, testInfo) => {
  const icon = page.locator('[data-testid="query-fold"]');
  const guides = page.locator('[data-testid="query-fold-guide"]');
  await expect(icon).toHaveCount(1);
  await expect(guides).toHaveCount(3);
  await expect(guides.nth(0)).toHaveAttribute("data-fold", "start");
  await expect(guides.nth(1)).toHaveAttribute("data-fold", "mid");
  await expect(guides.nth(2)).toHaveAttribute("data-fold", "end");
  expect(await opacity(icon)).toBe("0");
  expect(await opacity(guides.first())).toBe("0");

  await page.locator(".cm-gutters").hover();
  expect(await opacity(icon)).toBe("1");
  expect(await opacity(guides.first())).toBe("1");
  expect(await opacity(guides.nth(2))).toBe("1");
  await page.locator("#editor").screenshot({
    path: playwrightArtifact(`query-fold-guides-${testInfo.project.name}.png`),
  });

  const editor = page.locator("#editor-content");
  await icon.click();
  await expect(page.locator(".cm-foldPlaceholder")).toBeVisible();
  await expect(page.locator(".cm-foldPlaceholder")).toHaveCSS("background-color", await themeColor(page, "--raised"));
  await expect(editor).toContainText("SELECT *");
  await expect(editor).not.toContainText("FROM posts");
  await expect(editor).not.toContainText("WHERE id");
  await expect(editor).toContainText("SELECT 1");
  await expect(guides).toHaveCount(0);
  await expect(icon).toHaveAttribute("aria-expanded", "false");

  await page.locator("#file-name").hover();
  expect(await opacity(icon)).toBe("1");
  await page.locator("#editor").screenshot({
    path: playwrightArtifact(`query-fold-closed-${testInfo.project.name}.png`),
  });

  await icon.click();
  await expect(editor).toContainText("FROM posts");
  await expect(editor).toContainText("WHERE id = 'a'");
  await expect(page.locator(".cm-foldPlaceholder")).toHaveCount(0);
  await expect(guides).toHaveCount(3);
});

test("a folded query keeps the run frame's full width", async ({ page }, testInfo) => {
  const fill = page.locator(".cm-run-fill");
  const height = async () => (await fill.boundingBox())?.height ?? 0;
  // The frame moves on the next animation frame, and is already visible around SELECT 1, where
  // the cursor starts. Its height says when it has moved to the query, and then to the fold.
  await expect(fill).toBeVisible();
  const single = await height();
  await page.locator(".cm-line").first().click();
  await expect.poll(height).toBeGreaterThan(single);
  const open = await fill.boundingBox();
  await page.locator(".cm-gutters").hover();
  await page.locator('[data-testid="query-fold"]').click();
  await expect(page.locator(".cm-foldPlaceholder")).toBeVisible();
  await page.locator(".cm-line").first().click();
  await expect.poll(height).toBeLessThan(open.height);
  const folded = await fill.boundingBox();
  expect(Math.abs(folded.x - open.x)).toBeLessThanOrEqual(1);
  expect(Math.abs(folded.width - open.width)).toBeLessThanOrEqual(1);
  // The placeholder sits inside the frame.
  const placeholder = await page.locator(".cm-foldPlaceholder").boundingBox();
  expect(placeholder.x + placeholder.width).toBeLessThanOrEqual(folded.x + folded.width);
  await page.locator("#file-name").hover();
  await page.locator("#editor").screenshot({
    path: playwrightArtifact(`query-fold-run-frame-${testInfo.project.name}.png`),
  });
});

test("the chevron stays out of the Tab order; the keyboard folds the query at the cursor", async ({ page }) => {
  const icon = page.locator('[data-testid="query-fold"]');
  await expect(icon).toHaveAttribute("tabindex", "-1");
  await expect(icon).toHaveAttribute("data-tip", /^Fold query \((Ctrl\+Shift\+\[|⌘⌥\[)\)$/);
  await page.locator(".cm-line").nth(1).click();
  // BracketLeft, as a keyboard sends it: with Shift held the key is "{".
  await page.keyboard.press(process.platform === "darwin" ? "Meta+Alt+BracketLeft" : "Control+Shift+BracketLeft");
  await expect(page.locator(".cm-foldPlaceholder")).toBeVisible();
  await expect(icon).toHaveAttribute("data-tip", /^Unfold query/);
  await page.keyboard.press(process.platform === "darwin" ? "Meta+Alt+BracketRight" : "Control+Shift+BracketRight");
  await expect(page.locator(".cm-foldPlaceholder")).toHaveCount(0);
  await expect(page.locator("#editor-content")).toContainText("FROM posts");
});
