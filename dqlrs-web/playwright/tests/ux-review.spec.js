import { test, expect } from "../support/app.js";
import { playwrightArtifact } from "../support/artifacts.js";
import { openApp } from "../support/helpers.js";

// The usability notes in rust-docs/plans/ux-review/. cache-key.spec.js, mcp-grants.spec.js and
// mcp-token.spec.js cover the rest; these are the screens those specs don't show.

// `key_wrap` output for the key 0x11 * 32 and the password "correct horse" (see cache-key.spec.js).
const WRAP =
  "44514c57010108000000010000000100000035cc995d0fa842ab467db8e0ad697e504eaa59c071a898d6d2dea6cce416537babf7e5aebcf4eebb9f4b9cfeba99501cb37e4d2255089cc41fd57c3f7bb9c840e9a279b982e801835cb69d8f";

async function postpone(page) {
  await expect(page.locator("#cache-key-pop")).toBeVisible();
  await page.locator("#cache-key-later").click();
  await expect(page.locator("#cache-key-pop")).toBeHidden();
}

test.describe("choosing a first cache password", () => {
  test.use({ cacheLock: true });

  // Note 04: the length rule shows before submit, and one toggle shows both fields.
  test("shows the length rule and both passwords", async ({ page, app }, testInfo) => {
    await page.goto(`${app.baseURL}/`);
    await expect(page.locator("#cache-key-hint")).toHaveText("At least 8 characters, and at most 1024 bytes.");
    await page.locator("#cache-key-password").fill("battery staple");
    await page.locator("#cache-key-confirm").fill("battery staple");
    await page.locator("#cache-key-reveal").click();
    await expect(page.locator("#cache-key-reveal")).toHaveText("Hide password");
    await expect(page.locator("#cache-key-password")).toHaveAttribute("type", "text");
    await expect(page.locator("#cache-key-confirm")).toHaveAttribute("type", "text");
    await page.locator("#cache-key-pop").screenshot({ path: playwrightArtifact(`ux-password-shown-${testInfo.project.name}.png`) });
  });

  // Note 03: the header says a password is needed, without the danger dot.
  test("names the header by the missing password", async ({ page, app }, testInfo) => {
    await page.goto(`${app.baseURL}/`);
    await postpone(page);
    await expect(page.locator("#cache-lock")).toContainText("Set a password, caches off");
    await page.locator(".header-tools").screenshot({ path: playwrightArtifact(`ux-pill-new-${testInfo.project.name}.png`) });
  });
});

test.describe("protecting an older cache key", () => {
  test.use({ cacheLock: true, storedLegacyKey: "22".repeat(32) });

  test("names the header by the missing password", async ({ page, app }, testInfo) => {
    await page.goto(`${app.baseURL}/`);
    await postpone(page);
    await expect(page.locator("#cache-lock")).toContainText("Protect the cache, caches off");
    await page.locator(".header-tools").screenshot({ path: playwrightArtifact(`ux-pill-upgrade-${testInfo.project.name}.png`) });
  });
});

test.describe("unlocking a wrapped cache key", () => {
  test.use({ cacheLock: true, storedCacheWrap: WRAP });

  // Note 02: a request that never got a reply is not a wrong password.
  test("says the password could not be checked when the request fails", async ({ page, app }, testInfo) => {
    await page.goto(`${app.baseURL}/`);
    await expect(page.locator("#cache-key-pop")).toBeVisible();
    await page.route("**/api/cache-key", (route) =>
      route.request().method() === "POST" ? route.abort("failed") : route.continue(),
    );
    await page.locator("#cache-key-password").fill("correct horse");
    await page.locator("#cache-key-ok").click();
    await expect(page.locator("#cache-key-error")).toHaveText("The cache password could not be checked. Try again.");
    await page.screenshot({ path: playwrightArtifact(`ux-unlock-unreachable-${testInfo.project.name}.png`) });
    // The page also shows its "server went away" notice. The server is up, so Retry closes
    // it and leaves the unlock form with its message.
    const retry = page.locator("#server-retry");
    if (await retry.isVisible()) {
      await retry.click();
      await expect(page.locator("#server-pop")).toBeHidden();
    }
    await expect(page.locator("#cache-key-error")).toHaveText("The cache password could not be checked. Try again.");
    await page
      .locator("#cache-key-pop")
      .screenshot({ path: playwrightArtifact(`ux-unlock-unreachable-form-${testInfo.project.name}.png`) });
  });
});

test.describe("a server that has only the MCP token's hash", () => {
  test.use({ mcp: true, storedMcpToken: "a1".repeat(32) });

  // Notes 05 and 06: New config asks inside the menu, in plain words.
  test("asks about a new config inside the MCP menu", async ({ page, app }, testInfo) => {
    await openApp(page, app);
    await page.locator("#mcp-toggle").click();
    await expect(page.locator("#mcp-pop-hidden")).toContainText("fingerprint");
    await page.locator("#mcp-new-token").click();
    await expect(page.locator("#mcp-new-warn")).toBeVisible();
    await expect(page.locator("#mcp-new-go")).toBeVisible();
    await page.locator("#mcp-pop").screenshot({ path: playwrightArtifact(`ux-mcp-new-config-${testInfo.project.name}.png`) });
  });
});
