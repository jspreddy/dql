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
