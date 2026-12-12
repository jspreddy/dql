import fs from "node:fs";
import path from "node:path";
import { test, expect } from "../support/app.js";
import { playwrightArtifact } from "../support/artifacts.js";

// The workspace caches are encrypted with a key that dqlrs stores only behind a password.
// `dqlrs web` asks for that password in the page, never at the terminal. These servers keep the
// wrapped key in a file (DQLRS_CACHE_WRAP_FILE, debug builds only) with a cheap Argon2.

// `key_wrap` output for the key 0x11 * 32 and the password "correct horse", made with the test
// Argon2 settings (8 KiB, 1 pass, 1 lane).
const WRAP =
  "44514c57010108000000010000000100000035cc995d0fa842ab467db8e0ad697e504eaa59c071a898d6d2dea6cce416537babf7e5aebcf4eebb9f4b9cfeba99501cb37e4d2255089cc41fd57c3f7bb9c840e9a279b982e801835cb69d8f";

async function keyState(page, app) {
  const response = await page.request.get(`${app.baseURL}/api/cache-key`);
  expect(response.ok()).toBe(true);
  return (await response.json()).state;
}

function configFile(app, name) {
  return path.join(app.configHome, "dqlrs", name);
}

test.describe("a first start with no cache key", () => {
  test.use({ cacheLock: true });

  test("asks for the other password when another dqlrs process set one first", async ({ page, app }) => {
    await page.goto(`${app.baseURL}/`);
    await expect(page.locator("#cache-key-title")).toHaveText("Choose a cache password");

    // Another dqlrs process saves its wrapped key while this page is choosing a password.
    fs.mkdirSync(path.join(app.configHome, "dqlrs"), { recursive: true });
    fs.writeFileSync(configFile(app, "cache.key.wrap"), Buffer.from(WRAP, "hex"));

    await page.locator("#cache-key-password").fill("a different one");
    await page.locator("#cache-key-confirm").fill("a different one");
    await page.locator("#cache-key-ok").click();
    await expect(page.locator("#cache-key-title")).toHaveText("Unlock the cache");
    await expect(page.locator("#cache-key-error")).toHaveText(
      "Another dqlrs process set the cache key password first; enter that password.",
    );
    await expect(page.locator("#cache-key-confirm")).toBeHidden();
    // The other process's wrap is kept, not replaced.
    expect(fs.readFileSync(configFile(app, "cache.key.wrap")).toString("hex")).toBe(WRAP);

    await page.locator("#cache-key-password").fill("correct horse");
    await page.locator("#cache-key-ok").click();
    await expect(page.locator("#cache-key-pop")).toBeHidden();
    expect(await keyState(page, app)).toBe("unlocked");
  });

  test("asks for a new password, checks it, and saves only the wrapped key", async ({ page, app }, testInfo) => {
    await page.goto(`${app.baseURL}/`);
    const dialog = page.locator("#cache-key-pop");
    await expect(dialog).toBeVisible();
    await expect(page.locator("#cache-key-title")).toHaveText("Choose a cache password");
    await expect(page.locator("#cache-key-confirm")).toBeVisible();
    await expect(page.locator("#cache-key-password")).toBeFocused();
    await expect(page.locator("#cache-lock")).toBeVisible();
    expect(await keyState(page, app)).toBe("new");
    await dialog.screenshot({ path: playwrightArtifact(`cache-key-new-${testInfo.project.name}.png`) });

    // Too short, then two different passwords: the page says so and sends nothing.
    await page.locator("#cache-key-password").fill("short");
    await page.locator("#cache-key-confirm").fill("short");
    await page.locator("#cache-key-ok").click();
    await expect(page.locator("#cache-key-error")).toHaveText("Use at least 8 characters.");
    await page.locator("#cache-key-password").fill("correct horse");
    await page.locator("#cache-key-confirm").fill("correct house");
    await page.locator("#cache-key-ok").click();
    await expect(page.locator("#cache-key-error")).toHaveText("The two passwords don't match.");
    expect(fs.existsSync(configFile(app, "cache.key.wrap"))).toBe(false);

    await page.locator("#cache-key-confirm").fill("correct horse");
    await page.locator("#cache-key-ok").click();
    await expect(dialog).toBeHidden();
    await expect(page.locator("#cache-lock")).toBeHidden();
    expect(await keyState(page, app)).toBe("unlocked");

    // Only the wrapped key is on disk, owner-only, and no readable key file was written.
    const wrap = configFile(app, "cache.key.wrap");
    expect(fs.readFileSync(wrap).subarray(0, 4).toString("latin1")).toBe("DQLW");
    if (process.platform !== "win32") expect(fs.statSync(wrap).mode & 0o777).toBe(0o600);
    expect(fs.existsSync(configFile(app, "cache.key"))).toBe(false);
  });
});

test.describe("a start with a wrapped cache key", () => {
  test.use({ cacheLock: true, storedCacheWrap: WRAP });

  test("refuses a wrong password, can wait, and unlocks with the right one", async ({ page, app }, testInfo) => {
    await page.goto(`${app.baseURL}/`);
    const dialog = page.locator("#cache-key-pop");
    await expect(dialog).toBeVisible();
    await expect(page.locator("#cache-key-title")).toHaveText("Unlock the cache");
    await expect(page.locator("#cache-key-confirm")).toBeHidden();
    expect(await keyState(page, app)).toBe("locked");

    await page.locator("#cache-key-password").fill("wrong horse");
    await page.locator("#cache-key-ok").click();
    await expect(page.locator("#cache-key-error")).toHaveText("The cache key password was not accepted.");
    expect(await keyState(page, app)).toBe("locked");
    await dialog.screenshot({ path: playwrightArtifact(`cache-key-wrong-${testInfo.project.name}.png`) });

    // "Not now" closes the form; the header pill opens it again.
    await page.locator("#cache-key-later").click();
    await expect(dialog).toBeHidden();
    await expect(page.locator("#cache-lock")).toBeVisible();
    await page.locator(".header-tools").screenshot({ path: playwrightArtifact(`cache-key-pill-${testInfo.project.name}.png`) });
    await page.locator("#cache-lock").click();
    await expect(dialog).toBeVisible();
    await expect(page.locator("#cache-key-error")).toBeHidden();

    await page.locator("#cache-key-password").fill("correct horse");
    await page.keyboard.press("Enter");
    await expect(dialog).toBeHidden();
    await expect(page.locator("#cache-lock")).toBeHidden();
    expect(await keyState(page, app)).toBe("unlocked");
  });

  test("another tab drops its form when one tab unlocks", async ({ page, app, context }) => {
    await page.goto(`${app.baseURL}/`);
    await expect(page.locator("#cache-key-pop")).toBeVisible();
    const other = await context.newPage();
    await other.goto(`${app.baseURL}/`);
    await expect(other.locator("#cache-key-pop")).toBeVisible();

    await page.locator("#cache-key-password").fill("correct horse");
    await page.locator("#cache-key-ok").click();
    await expect(page.locator("#cache-key-pop")).toBeHidden();
    await expect(other.locator("#cache-key-pop")).toBeHidden();
    await expect(other.locator("#cache-lock")).toBeHidden();
  });
});

test.describe("an upgrade from a readable cache key", () => {
  test.use({ cacheLock: true, storedLegacyKey: "22".repeat(32) });

  test("wraps the old key with a new password and deletes the readable copy", async ({ page, app }, testInfo) => {
    await page.goto(`${app.baseURL}/`);
    const dialog = page.locator("#cache-key-pop");
    await expect(dialog).toBeVisible();
    await expect(page.locator("#cache-key-title")).toHaveText("Protect the cache with a password");
    expect(await keyState(page, app)).toBe("upgrade");
    await dialog.screenshot({ path: playwrightArtifact(`cache-key-upgrade-${testInfo.project.name}.png`) });

    await page.locator("#cache-key-password").fill("battery staple");
    await page.locator("#cache-key-confirm").fill("battery staple");
    await page.locator("#cache-key-ok").click();
    await expect(dialog).toBeHidden();
    expect(await keyState(page, app)).toBe("unlocked");
    expect(fs.existsSync(configFile(app, "cache.key"))).toBe(false);
    expect(fs.existsSync(configFile(app, "cache.key.wrap"))).toBe(true);
  });
});

test("a test server with a raw key file never shows the form", async ({ page, app }) => {
  await page.goto(`${app.baseURL}/`);
  await expect(page.locator("#file-name")).toHaveText("edit.dql");
  expect(await keyState(page, app)).toBe("unlocked");
  await expect(page.locator("#cache-key-pop")).toBeHidden();
  await expect(page.locator("#cache-lock")).toBeHidden();
});
