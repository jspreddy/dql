import fs from "node:fs";
import path from "node:path";
import { test, expect } from "../support/app.js";
import { playwrightArtifact } from "../support/artifacts.js";
import { lineBox, lineByText, lineOverlaps, mod, node, openApp, openResultPane, pressMod, replaceEditor, reveal, runFromDialog, themeColor } from "../support/helpers.js";

// dragTo jumps in one move. Chrome sometimes delivers that move after mouseup,
// so the gesture collapses to a cursor. Step the pointer while the button is down.
async function dragAcrossLines(page, fromText, toText) {
  const from = await lineBox(page, fromText);
  const to = await lineBox(page, toText);
  await page.mouse.move(from.x + 28, from.y + 8);
  await page.mouse.down();
  await page.mouse.move(to.x + 28, to.y + 8, { steps: 8 });
  await page.mouse.up();
}

// Results live in <workspace>/.dqlrs-cache/<connection>/results/<file>/query_result_<ms>.json.
function resultFolders(workspace) {
  const root = path.join(workspace, ".dqlrs-cache");
  if (!fs.existsSync(root)) return [];
  const folders = [];
  for (const connection of fs.readdirSync(root)) {
    const results = path.join(root, connection, "results");
    if (!fs.existsSync(results)) continue;
    for (const dir of fs.readdirSync(results)) {
      const folder = path.join(results, dir);
      if (fs.statSync(folder).isDirectory()) folders.push(folder);
    }
  }
  return folders;
}

function cachedResults(workspace) {
  const files = [];
  for (const folder of resultFolders(workspace)) {
    for (const name of fs.readdirSync(folder)) {
      const stamp = /^query_result_(\d+)\.json$/.exec(name);
      if (!stamp) continue;
      const file = path.join(folder, name);
      files.push({
        stamp: Number(stamp[1]),
        bytes: fs.readFileSync(file),
        mode: fs.statSync(file).mode & 0o777,
      });
    }
  }
  return files.sort((left, right) => left.stamp - right.stamp);
}

function expectSealed(file, secrets) {
  expect(file.bytes.length).toBeGreaterThanOrEqual(29);
  expect(file.bytes[0]).toBe(1);
  expect(file.mode).toBe(0o600);
  for (const secret of secrets) {
    expect(file.bytes.includes(Buffer.from(secret))).toBe(false);
  }
}

test.beforeEach(async ({ page, app }) => {
  await openApp(page, app);
});

test("saves the color theme in the browser and restores it", async ({ page }) => {
  const toggle = page.locator("#theme-toggle");
  await expect(toggle).toBeVisible();
  const before = await page.evaluate(() => document.documentElement.dataset.theme || "light");
  const paperBefore = await themeColor(page, "--paper");
  await expect(page.locator("body")).toHaveCSS("background-color", paperBefore);
  await expect(toggle).toHaveAttribute("aria-pressed", before === "dark" ? "true" : "false");

  await toggle.click();
  const after = before === "dark" ? "light" : "dark";
  await expect(toggle).toHaveAttribute("aria-pressed", after === "dark" ? "true" : "false");
  await expect(toggle).toHaveAttribute("aria-label", after === "dark" ? "Switch to light mode" : "Switch to dark mode");
  await expect.poll(() => page.evaluate(() => localStorage.getItem("dqlrs-web.theme"))).toBe(after);
  await expect.poll(() => page.evaluate(() => document.documentElement.dataset.theme)).toBe(after);
  const paperAfter = await themeColor(page, "--paper");
  expect(paperAfter).not.toBe(paperBefore);
  await expect(page.locator("body")).toHaveCSS("background-color", paperAfter);

  await page.reload();
  await expect(page.locator("#file-name")).toHaveText("edit.dql");
  await expect.poll(() => page.evaluate(() => document.documentElement.dataset.theme)).toBe(after);
  await expect(page.locator("body")).toHaveCSS("background-color", paperAfter);
  await expect(page.locator("#theme-toggle")).toHaveAttribute("aria-pressed", after === "dark" ? "true" : "false");
});

test("switches the editor caret between black and white", async ({ page }) => {
  const toggle = page.locator("#theme-toggle");
  await expect(toggle).toBeVisible();
  await page.locator("#editor").click();
  const caret = page.locator(".cm-cursor").first();
  await expect(caret).toBeAttached();

  const black = "rgb(0, 0, 0)";
  const white = "rgb(255, 255, 255)";
  const caretColor = (theme) => (theme === "dark" ? white : black);
  const before = await page.evaluate(() => document.documentElement.dataset.theme || "light");
  await expect(caret).toHaveCSS("border-left-color", caretColor(before));
  expect(await themeColor(page, "--cursor")).toBe(caretColor(before));

  await toggle.click();
  const after = before === "dark" ? "light" : "dark";
  await expect(toggle).toHaveAttribute("aria-pressed", after === "dark" ? "true" : "false");
  await expect.poll(() => page.evaluate(() => document.documentElement.dataset.theme)).toBe(after);
  await expect(caret).toHaveCSS("border-left-color", caretColor(after));
  expect(await themeColor(page, "--cursor")).toBe(caretColor(after));

  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-pressed", before === "dark" ? "true" : "false");
  await expect.poll(() => page.evaluate(() => document.documentElement.dataset.theme)).toBe(before);
  await expect(caret).toHaveCSS("border-left-color", caretColor(before));
  expect(await themeColor(page, "--cursor")).toBe(caretColor(before));
});

test("resizes the results pane from the top handle", async ({ page }) => {
  const results = page.locator("#results");
  const handle = page.locator("#results-resize");
  const resultsGrip = page.locator("#results-resize .results-grip");
  const sideGrip = page.locator("#side-resize .side-grip");
  await expect(handle).toBeVisible();
  const gripColor = await themeColor(page, "--grip");
  await expect(resultsGrip).toHaveCSS("background-color", gripColor);
  await expect(resultsGrip).toHaveCSS("opacity", "0.45");
  await expect(resultsGrip).toHaveCSS("height", "4px");
  await expect(resultsGrip).toHaveCSS("width", "42px");
  await expect(sideGrip).toHaveCSS("background-color", gripColor);
  await expect(sideGrip).toHaveCSS("opacity", "0.45");
  await expect(sideGrip).toHaveCSS("width", "4px");
  await expect(sideGrip).toHaveCSS("height", "42px");
  await expect(handle).toHaveCSS("background-color", "rgba(0, 0, 0, 0)");
  await handle.hover();
  await expect(resultsGrip).toHaveCSS("opacity", "1");
  await expect(resultsGrip).toHaveCSS("width", "56px");
  const before = await results.boundingBox();
  const grip = await handle.boundingBox();
  const x = grip.x + grip.width / 2;
  await page.mouse.move(x, grip.y + grip.height / 2);
  await page.mouse.down();
  await page.mouse.move(x, grip.y - 90, { steps: 8 });
  await page.mouse.up();
  const taller = await results.boundingBox();
  expect(taller.height).toBeGreaterThan(before.height + 60);
  const stored = Number(await page.evaluate(() => localStorage.getItem("dqlrs-web.results-height")));
  expect(Math.abs(stored - taller.height)).toBeLessThan(3);

  await page.reload();
  await expect(page.locator("#file-name")).toHaveText("edit.dql");
  const restored = await page.locator("#results").boundingBox();
  expect(Math.abs(restored.height - taller.height)).toBeLessThan(3);

  await handle.focus();
  await page.keyboard.press("ArrowDown");
  const shorter = await page.locator("#results").boundingBox();
  expect(shorter.height).toBeLessThan(restored.height - 10);

  const edge = await handle.boundingBox();
  await page.mouse.move(edge.x + edge.width / 2, edge.y + 4);
  await page.mouse.down();
  await page.mouse.move(edge.x + edge.width / 2, 0, { steps: 6 });
  await page.mouse.up();
  const editor = await page.locator(".editor").boundingBox();
  expect(editor.height).toBeGreaterThan(140);

  await handle.dblclick();
  await expect.poll(() => page.evaluate(() => localStorage.getItem("dqlrs-web.results-height"))).toBeNull();
  const reset = await page.locator("#results").boundingBox();
  const view = await page.locator("#query-view").boundingBox();
  expect(Math.abs(reset.height - view.height * 0.46)).toBeLessThan(8);
});

test("shows the endpoint and the editor shortcut", async ({ page }) => {
  const mac = mod === "Meta";
  await expect(page.locator("#endpoint")).toHaveText("localhost:8000");
  await expect(page.locator("#endpoint")).toHaveAttribute("data-kind", "local");
  // A local endpoint's chip shows whether DynamoDB Local answers, and opens its details.
  await expect(page.locator("#endpoint")).toHaveAttribute("aria-haspopup", "dialog");
  await expect(page.locator("#endpoint")).toHaveAttribute("data-dynamo", "running");
  await page.locator("#endpoint").click();
  await expect(page.locator("#env-pop")).toBeVisible();
  await expect(page.locator("#env-pop .env-pop-kicker")).toHaveText("DynamoDB Local");
  await expect(page.locator('[data-testid="dynamo-facts"]')).toContainText("StatusRunning");
  await expect(page.locator('[data-testid="dynamo-commands"]')).toContainText("dqlrs dynamo");
  await page.keyboard.press("Escape");
  await expect(page.locator("#env-pop")).toBeHidden();
  await expect(page.locator("#run-shortcut")).toHaveText(mac ? "⌘ + Enter" : "Ctrl + Enter");
  await expect(page.locator("#run .run-play")).toBeVisible();
  await expect(page.locator("#run")).toHaveCSS("height", "22px");
  await expect(page.locator("#run")).toHaveAttribute("aria-label", "Run selection");
  await expect(page.locator("#run")).not.toHaveAttribute("title");
  await expect(page.locator("#run")).toHaveAttribute(
    "aria-keyshortcuts",
    mac ? "Meta+Enter Meta+\\" : "Control+Enter Control+\\",
  );
  // The Run button shows its shortcut, so its tip waits the slow tooltip delay (400 ms).
  const tip = page.locator("#run-tip");
  await page.locator("#run").hover();
  await page.waitForTimeout(250);
  await expect(tip).toBeHidden();
  await page.waitForTimeout(400);
  await expect(tip).toBeVisible();
  await expect(tip).toHaveText("Run selection");
});

test("opens aws environment details from the header", async ({ page }) => {
  await page.route("**/api/config", async (route) => {
    const response = await route.fetch();
    const json = await response.json();
    json.environment = {
      kind: "aws",
      label: "jonsmith · us-east-1",
      profile: "jonsmith",
      region: "us-east-1",
      access_key: "AKIA…MPLE",
      expiration: "2020-04-16T11:16:27Z",
    };
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify(json),
    });
  });
  await page.route("**/api/identity", async (route) => {
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        ok: true,
        account: "123456789012",
        arn: "arn:aws:iam::123456789012:user/jonsmith",
        user_id: "AIDAEXAMPLEUSER",
        principal: "jonsmith",
      }),
    });
  });
  await page.reload();
  await expect(page.locator("#file-name")).toHaveText("edit.dql");
  const chip = page.locator("#endpoint");
  await expect(chip).toHaveText("jonsmith · us-east-1");
  await expect(chip).toHaveAttribute("data-kind", "aws");
  await chip.click();
  const pop = page.locator("#env-pop");
  await expect(pop).toBeVisible();
  await expect(pop).toContainText("Environment");
  await expect(pop).toContainText("jonsmith");
  await expect(pop).toContainText("us-east-1");
  await expect(pop).toContainText("AKIA…MPLE");
  await expect(pop).toContainText("expired");
  await expect(pop).toContainText("123456789012");
  await expect(pop).toContainText("arn:aws:iam::123456789012:user/jonsmith");
  await expect(pop).toContainText("AIDAEXAMPLEUSER");
  await expect(pop).not.toContainText("AKIAIOSFODNN7EXAMPLE");
  await chip.click();
  await expect(pop).toBeHidden();
});

test("pads one line above the editor and five lines below it", async ({ page }) => {
  const ratio = await page.evaluate(() => {
    const content = document.querySelector(".cm-content");
    const line = document.querySelector(".cm-line");
    const style = getComputedStyle(content);
    const lineHeight = line.getBoundingClientRect().height;
    return {
      top: parseFloat(style.paddingTop) / lineHeight,
      bottom: parseFloat(style.paddingBottom) / lineHeight,
    };
  });
  expect(ratio.top).toBeGreaterThan(0.85);
  expect(ratio.top).toBeLessThan(1.2);
  expect(ratio.bottom).toBeGreaterThan(4.7);
  expect(ratio.bottom).toBeLessThan(5.3);
});

test("colors SELECT and outlines the current query without covering the next one", async ({ page }) => {
  await node(page, "queries/read.dql").click();
  await expect(page.locator("#file-name")).toHaveText("read.dql");
  await expect(page.locator(".cm-run-fill")).toHaveCount(0);

  await page.locator("#run").click();
  await expect(page.locator("#result-meta")).toHaveText("Nothing to run");

  const color = await page.evaluate(() => {
    const span = [...document.querySelectorAll(".cm-content span")].find((el) => el.textContent === "SELECT");
    return span ? getComputedStyle(span).color : "";
  });
  expect(color).toBe(await themeColor(page, "--tok-keyword"));

  await page.locator(".cm-line", { hasText: "WHERE id = 'a'" }).click();
  await expect(page.locator(".cm-run-fill")).toBeVisible();
  const cursor = await lineOverlaps(page);
  expect(lineByText(cursor, "-- header stays with the select").overlap).toBeGreaterThan(
    lineByText(cursor, "-- header stays with the select").height * 0.8,
  );
  expect(lineByText(cursor, "SELECT * FROM pw_missing_table").overlap).toBeGreaterThan(
    lineByText(cursor, "SELECT * FROM pw_missing_table").height * 0.8,
  );
  expect(lineByText(cursor, "WHERE id = 'a'").overlap).toBeGreaterThan(
    lineByText(cursor, "WHERE id = 'a'").height * 0.8,
  );
  const nextHeader = lineByText(cursor, "-- next");
  expect(nextHeader.overlap).toBeGreaterThan(2);
  expect(nextHeader.overlap).toBeLessThan(12);
  expect(lineByText(cursor, "SCAN * FROM pw_missing_table").overlap).toBeLessThan(2);

  await dragAcrossLines(page, "SELECT * FROM pw_missing_table", "WHERE id = 'a'");
  const selected = await lineOverlaps(page);
  expect(lineByText(selected, "SELECT * FROM pw_missing_table").overlap).toBeGreaterThan(
    lineByText(selected, "SELECT * FROM pw_missing_table").height * 0.8,
  );
  expect(lineByText(selected, "WHERE id = 'a'").overlap).toBeGreaterThan(
    lineByText(selected, "WHERE id = 'a'").height * 0.8,
  );
  expect(lineByText(selected, "-- header stays with the select").overlap).toBeLessThan(12);
  expect(lineByText(selected, "-- next").overlap).toBeLessThan(2);
  await expect(page.locator(".cm-run-fill")).toHaveCount(1);
});

test("frames a partial line selection as a whole line and highlights the text", async ({ page }) => {
  await node(page, "queries/read.dql").click();
  const box = await lineBox(page, "SELECT * FROM pw_missing_table");
  await page.mouse.move(box.x + 14, box.y + box.height / 2);
  await page.mouse.down();
  await page.mouse.move(box.x + 52, box.y + box.height / 2, { steps: 4 });
  await page.mouse.up();

  await expect(page.locator(".cm-selectionBackground").first()).toBeVisible();
  await expect(page.locator(".cm-run-fill")).toBeVisible();
  const metrics = await page.evaluate(() => {
    const fill = document.querySelector(".cm-run-fill").getBoundingClientRect();
    const selected = [...document.querySelectorAll(".cm-selectionBackground")].map((el) => el.getBoundingClientRect());
    const selectLeft = Math.min(...selected.map((rect) => rect.left));
    const selectRight = Math.max(...selected.map((rect) => rect.right));
    const row = [...document.querySelectorAll(".cm-content .cm-line")].find((el) =>
      el.textContent.includes("SELECT * FROM pw_missing_table"),
    );
    const range = document.createRange();
    range.selectNodeContents(row);
    const text = range.getBoundingClientRect();
    const keyword = [...row.querySelectorAll("span")].find((el) => el.textContent === "SELECT");
    return {
      fillLeft: fill.left,
      fillRight: fill.right,
      textLeft: text.left,
      textRight: text.right,
      selectWidth: selectRight - selectLeft,
      textWidth: text.width,
      keyword: keyword ? getComputedStyle(keyword).color : "",
      highlight: getComputedStyle(document.querySelector(".cm-selectionBackground")).backgroundColor,
    };
  });
  expect(metrics.fillLeft).toBeLessThanOrEqual(metrics.textLeft + 1);
  expect(metrics.fillRight).toBeGreaterThanOrEqual(metrics.textRight - 1);
  expect(metrics.selectWidth).toBeGreaterThan(4);
  expect(metrics.selectWidth).toBeLessThan(metrics.textWidth * 0.75);
  expect(metrics.keyword).toBe(await themeColor(page, "--tok-keyword"));
  expect(metrics.highlight).not.toBe("rgba(0, 0, 0, 0)");
  const layerOrder = await page.evaluate(() => {
    const z = (selector) => Number(getComputedStyle(document.querySelector(selector)).zIndex);
    return { selection: z(".cm-selectionLayer"), band: z(".cm-band-layer"), window: z(".cm-run-fill-layer") };
  });
  expect(layerOrder.selection).toBeGreaterThan(layerOrder.band);
  expect(layerOrder.window).toBeGreaterThan(layerOrder.selection);

  const framed = await lineOverlaps(page);
  expect(lineByText(framed, "SELECT * FROM pw_missing_table").overlap).toBeGreaterThan(
    lineByText(framed, "SELECT * FROM pw_missing_table").height * 0.8,
  );
  expect(lineByText(framed, "WHERE id = 'a'").overlap).toBeLessThan(12);
  expect(lineByText(framed, "-- header stays with the select").overlap).toBeLessThan(12);
});

test("saves write highlight and switches off, a gutter bar, and a row", async ({ page }, testInfo) => {
  const project = testInfo.project.name;
  await node(page, "queries/read.dql").click();
  await expect(page.locator(".cm-band-alt").first()).toBeVisible();
  await expect(page.locator(".cm-band-write-even").first()).toBeVisible();
  const evenWrites = await page.locator(".cm-band-write-even").allTextContents();
  await page.locator("#editor").screenshot({
    path: playwrightArtifact(`write-highlight-row-${project}.png`),
  });

  await page.locator("#settings-toggle").click();
  await expect(page.locator("#settings-pop")).toBeVisible();
  await expect(page.locator('#opt-write-highlight [data-value="row"]')).toHaveAttribute("aria-checked", "true");
  await page.locator("#settings-pop").screenshot({
    path: playwrightArtifact(`write-highlight-settings-${project}.png`),
  });

  await page.locator('#opt-write-highlight [data-value="off"]').click();
  await expect(page.locator(".cm-band-write, .cm-band-write-even")).toHaveCount(0);
  await expect.poll(() => visibleWriteBars(page)).toBe(0);
  await expect(page.locator(".cm-band-alt").first()).toBeVisible();
  // Off keeps the even/odd stripes: an even write gets the same stripe as an even read.
  const altLines = await page.locator(".cm-band-alt").allTextContents();
  for (const text of evenWrites) expect(altLines).toContain(text);
  await page.keyboard.press("Escape");
  await page.locator("#editor").screenshot({
    path: playwrightArtifact(`write-highlight-off-${project}.png`),
  });

  await page.locator("#settings-toggle").click();
  await page.locator('#opt-write-highlight [data-value="minimal"]').click();
  await expect.poll(() => visibleWriteBars(page)).toBeGreaterThan(0);
  await expect(page.locator(".cm-band-write, .cm-band-write-even")).toHaveCount(0);
  await expect(page.locator(".cm-band-alt").first()).toBeVisible();
  await page.keyboard.press("Escape");
  await page.locator("#editor").screenshot({
    path: playwrightArtifact(`write-highlight-minimal-${project}.png`),
  });

  await page.locator("#settings-toggle").click();
  await page.locator("#opt-even-odd").uncheck();
  await expect(page.locator(".cm-band-alt")).toHaveCount(0);
  await expect.poll(() => visibleWriteBars(page)).toBeGreaterThan(0);

  const stored = await page.evaluate(() => JSON.parse(localStorage.getItem("dqlrs-web.highlight")));
  expect(stored).toEqual({ writeHighlight: "minimal", evenOdd: false });

  await page.reload();
  await reveal(page, "queries/read.dql");
  await page.locator("#settings-toggle").click();
  await expect(page.locator("#settings-pop")).toBeVisible();
  await expect(page.locator('#opt-write-highlight [data-value="minimal"]')).toHaveAttribute("aria-checked", "true");
  await expect(page.locator("#opt-even-odd")).not.toBeChecked();
  await node(page, "queries/read.dql").click();
  await expect.poll(() => visibleWriteBars(page)).toBeGreaterThan(0);
  await expect(page.locator(".cm-band-alt")).toHaveCount(0);
  await expect(page.locator(".cm-band-write, .cm-band-write-even")).toHaveCount(0);
});

async function visibleWriteBars(page) {
  return page.locator(".cm-write-bar").evaluateAll((elements) =>
    elements.filter((element) => {
      const rect = element.getBoundingClientRect();
      const style = getComputedStyle(element);
      return rect.height > 2 && rect.width > 1 && style.visibility !== "hidden";
    }).length,
  );
}

test("runs the query at the cursor with Ctrl+Enter and marks a failure", async ({ page }) => {
  await node(page, "queries/read.dql").click();
  await page.locator(".cm-line", { hasText: "SELECT * FROM pw_missing_table" }).click();
  await pressMod(page, "Enter");
  const error = page.locator('[data-testid="result-note"].error');
  await expect(error).toBeVisible();
  await expect(error).not.toHaveText("");
  await expect(page.locator('[data-testid="run-status-error"]')).toBeVisible();
  await expect(page.locator("#run-progress")).toBeHidden();
  await expect(page.locator("#run")).toBeEnabled();
});

test("runs the query at the cursor with Ctrl+backslash", async ({ page }) => {
  await node(page, "queries/read.dql").click();
  await page.locator(".cm-line", { hasText: "SELECT * FROM pw_missing_table" }).click();
  await pressMod(page, "Backslash");
  const error = page.locator('[data-testid="result-note"].error');
  await expect(error).toBeVisible();
  await expect(error).not.toHaveText("");
  await expect(page.locator('[data-testid="run-status-error"]')).toBeVisible();
  await expect(page.locator("#run")).toBeEnabled();
});

test("lists keyboard shortcuts in settings", async ({ page }, testInfo) => {
  const mac = mod === "Meta";
  const modLabel = mac ? "⌘" : "Ctrl";
  await expect(page.locator("#run-shortcut")).toHaveText(mac ? "⌘ + Enter" : "Ctrl + Enter");
  await page.locator("#settings-toggle").click();
  const menu = page.locator("#settings-pop");
  await expect(menu).toBeVisible();
  await expect(menu.locator("[data-action='run'] kbd")).toHaveText([
    `${modLabel} + Enter`,
    `${modLabel} + \\`,
  ]);
  await expect(menu.locator("[data-action='stop'] kbd")).toHaveText("Esc");
  await menu.screenshot({ path: playwrightArtifact(`settings-shortcuts-${testInfo.project.name}.png`) });
});

test("runs the whole file from the button beside Run", async ({ page, app }, testInfo) => {
  const name = uniqueTable();
  app.trackTable(name);
  await expect(page.locator("#run-file")).toBeVisible();
  await expect(page.locator("#run-file .ff-icon")).toBeVisible();
  await expect(page.locator("#run-file")).toHaveCSS("color", await themeColor(page, "--danger"));
  const nameBox = await page.locator("#file-name").boundingBox();
  const buttonBox = await page.locator("#run-file").boundingBox();
  const runBox = await page.locator("#run").boundingBox();
  expect(buttonBox.x).toBeGreaterThan(nameBox.x + nameBox.width - 1);
  expect(runBox.x - (buttonBox.x + buttonBox.width)).toBeGreaterThan(0);
  expect(runBox.x - (buttonBox.x + buttonBox.width)).toBeLessThan(16);
  expect(Math.abs(buttonBox.y + buttonBox.height / 2 - (runBox.y + runBox.height / 2))).toBeLessThan(4);

  await replaceEditor(
    page,
    [
      `DROP TABLE IF EXISTS ${name};`,
      `CREATE TABLE ${name} (id STRING HASH KEY);`,
      `INSERT INTO ${name} (id, label) VALUES ('a', 'alpha'), ('b', 'beta');`,
      `SELECT * FROM ${name} WHERE id = 'a';`,
      `SELECT * FROM ${name} WHERE id = 'b';`,
    ].join("\n"),
  );
  await page.locator("#run-file").click();
  await expect(page.locator("#result-tab-result")).toHaveAttribute("aria-selected", "true");
  await expect(page.locator(".query-result")).toHaveCount(1);
  await expect(page.locator("#result-count")).toHaveText("1 result");
  await expect(page.locator("#result-meta")).toBeEmpty();
  await expect(page.locator(".result-card")).toHaveCount(1);
  await expect(page.locator(".result-card").locator(".result-card-meta")).toHaveText("1 row");
  await expect(page.locator("#result-body")).toContainText("beta");
  await expect(page.locator("#result-body")).not.toContainText("alpha");
  await page.locator("#results").screenshot({
    path: playwrightArtifact(`result-tab-latest-${testInfo.project.name}.png`),
  });

  await openResultPane(page, "history");
  await expect(page.locator(".query-result")).toHaveCount(5);
  await expect(page.locator("#result-count")).toHaveText("5 results");
  await expect(page.locator(".result-card")).toHaveCount(2);
  await expect(page.locator(".query-result").last()).toContainText("beta");
  await expect(page.locator("#result-body")).toContainText("alpha");
  await expect(page.locator("#result-body")).toContainText("beta");
  await page.locator("#result-body").evaluate((node) => {
    node.scrollTop = 0;
  });
  await page.locator("#results").screenshot({
    path: playwrightArtifact(`history-tab-${testInfo.project.name}.png`),
  });

  await page.locator(".cm-line", { hasText: "id = 'a'" }).click();
  await page.locator("#run").click();
  await expect(page.locator("#result-tab-result")).toHaveAttribute("aria-selected", "true");
  const latest = page.locator(".query-result");
  await expect(latest).toHaveCount(1);
  await expect(latest.locator(".result-card")).toHaveCount(1);
  await expect(latest).toContainText("alpha");
  await expect(latest).not.toContainText("beta");
  await openResultPane(page, "history");
  await expect(page.locator(".query-result")).toHaveCount(6);
  await expect(page.locator(".query-result").last()).toContainText("alpha");
  await expect(page.locator("#result-count")).toHaveText("6 results");
});

test("runs every dql file in a folder from the context menu", async ({ page, app }) => {
  const name = uniqueTable();
  app.trackTable(name);
  const folder = `batch${name}`;
  await writeWorkspaceFile(
    page,
    `${folder}/one.dql`,
    [
      `DROP TABLE IF EXISTS ${name};`,
      `CREATE TABLE ${name} (id STRING HASH KEY);`,
      `INSERT INTO ${name} (id, label) VALUES ('a', 'from-a');`,
      `SELECT * FROM ${name} WHERE id = 'a';`,
    ].join("\n"),
  );
  await writeWorkspaceFile(
    page,
    `${folder}/two.dql`,
    [
      `INSERT INTO ${name} (id, label) VALUES ('b', 'from-b');`,
      `SELECT * FROM ${name} WHERE id = 'b';`,
    ].join("\n"),
  );
  await writeWorkspaceFile(
    page,
    `${folder}/nested/three.dql`,
    [
      `INSERT INTO ${name} (id, label) VALUES ('c', 'from-c');`,
      `SELECT * FROM ${name} WHERE id = 'c';`,
    ].join("\n"),
  );
  fs.writeFileSync(
    path.join(app.workspace, folder, "README.md"),
    "# Skip\n\nSELECT * FROM should_not_run WHERE id = 'leak';\n",
  );
  fs.writeFileSync(
    path.join(app.workspace, folder, "page.html"),
    "<p>SELECT * FROM should_not_run WHERE id = 'html-leak';</p>\n",
  );
  fs.writeFileSync(path.join(app.workspace, folder, "rows.csv"), "id,label\nleak,nope\n");
  await page.reload();
  await expect(page.locator("#file-name")).toBeVisible();
  await reveal(page, `${folder}/one.dql`);
  await node(page, `${folder}/one.dql`).click({ button: "right" });
  await expect(page.locator("#menu-run-folder")).toHaveCount(0);
  await page.locator("#file-name").click();
  await expect(page.locator("#file-menu")).toBeHidden();
  await node(page, folder).click({ button: "right" });
  await expect(page.locator("#menu-clear-results")).toBeVisible();
  await expect(page.locator("#menu-clear-cache")).toHaveCount(0);
  await page.locator("#menu-run-folder").click();
  await runFromDialog(page);
  await expect(page.locator("#run")).toBeEnabled();
  await expect(page.locator("#result-body")).not.toContainText("should_not_run");
  await node(page, `${folder}/one.dql`).click();
  await expect(page.locator(".query-result").last()).toContainText("from-a");
  await expect(page.locator(".query-result").filter({ hasText: "from-b" })).toHaveCount(0);
  await node(page, `${folder}/two.dql`).click();
  await expect(page.locator(".query-result").filter({ hasText: "from-b" })).toHaveCount(1);
  await expect(page.locator(".query-result").filter({ hasText: "from-a" })).toHaveCount(0);
  await reveal(page, `${folder}/nested/three.dql`);
  await node(page, `${folder}/nested/three.dql`).click();
  await expect(page.locator(".query-result").filter({ hasText: "from-c" })).toHaveCount(1);
  await expect(page.locator(".query-result").filter({ hasText: "from-b" })).toHaveCount(0);
});

test("clears stored results for each file under a right-clicked folder", async ({ page, app }, testInfo) => {
  const name = uniqueTable();
  const kept = `${name}_keep`;
  const one = `${name}_one`;
  const two = `${name}_two`;
  app.trackTable(kept);
  app.trackTable(one);
  app.trackTable(two);
  const folder = `cache${name}`;

  await replaceEditor(page, `CREATE TABLE ${kept} (id STRING HASH KEY);`);
  await pressMod(page, "A");
  await page.locator("#run").click();
  await expect(page.locator('[data-testid="run-status-ok"]')).toBeVisible();

  await writeWorkspaceFile(page, `${folder}/one.dql`, `CREATE TABLE ${one} (id STRING HASH KEY);\n`);
  await writeWorkspaceFile(page, `${folder}/nested/two.dql`, `CREATE TABLE ${two} (id STRING HASH KEY);\n`);
  await page.reload();
  await expect(page.locator("#file-name")).toBeVisible();
  await node(page, folder).click({ button: "right" });
  await expect(page.locator("#menu-clear-results")).toBeVisible();
  await expect(page.locator("#menu-clear-cache")).toHaveCount(0);
  await page.locator("#menu-run-folder").click();
  await runFromDialog(page);

  const results = () => cachedResults(app.workspace);
  await expect.poll(() => results().length).toBe(3);
  for (const file of results()) {
    expectSealed(file, [one, two, kept, "CREATE"]);
  }
  expect(fs.existsSync(path.join(app.workspace, ".cache"))).toBe(false);
  expect(fs.existsSync(path.join(app.workspace, ".dqlrs-web-cache"))).toBe(false);
  expect(fs.statSync(path.join(app.workspace, ".dqlrs-cache")).mode & 0o777).toBe(0o700);

  await node(page, folder).click({ button: "right" });
  await expect(page.locator("#menu-clear-results")).toBeVisible();
  await expect(page.locator("#menu-clear-cache")).toHaveCount(0);
  await page.screenshot({
    path: playwrightArtifact(`folder-clear-results-${testInfo.project.name}.png`),
  });
  await page.locator("#menu-clear-results").click();
  await expect(page.locator("#file-menu")).toBeHidden();
  await expect.poll(() => results().length).toBe(1);
  expectSealed(results()[0], [kept, "CREATE"]);

  await reveal(page, `${folder}/one.dql`);
  await node(page, `${folder}/one.dql`).click();
  await expect(page.locator("#file-name")).toHaveText("one.dql");
  await expect(page.locator(".query-result")).toHaveCount(0);
  await reveal(page, "queries/edit.dql");
  await node(page, "queries/edit.dql").click();
  await expect(page.locator(".query-result")).toHaveCount(1);
});

test("keeps results with the query file and clears them", async ({ page, app }) => {
  const name = uniqueTable();
  app.trackTable(name);
  await expect(page.locator("#clear-results")).toBeVisible();
  await expect(page.locator("#clear-results")).toHaveAttribute("aria-label", "Clear results");
  await expect(page.locator("#result-count")).toHaveText("0 results");
  await expect(page.locator("#result-tab-result")).toHaveText("Result");
  await expect(page.locator("#result-tab-history")).toHaveText("History");
  await expect(page.locator("#result-tab-lint")).toHaveText("Lint");
  await expect(page.locator("#result-tab-result")).toHaveAttribute("aria-selected", "true");

  await replaceEditor(
    page,
    [
      `DROP TABLE IF EXISTS ${name};`,
      `CREATE TABLE ${name} (id STRING HASH KEY);`,
      `INSERT INTO ${name} (id, label) VALUES ('a', 'alpha');`,
      `SELECT * FROM ${name} WHERE id = 'a';`,
    ].join("\n"),
  );
  await pressMod(page, "A");
  await page.locator("#run").click();
  await expect(page.locator("#result-table")).toContainText("alpha");
  await expect(page.locator(".query-result")).toHaveCount(1);
  await expect(page.locator("#result-count")).toHaveText("1 result");
  await openResultPane(page, "history");
  await expect(page.locator(".query-result")).toHaveCount(4);
  await expect(page.locator("#result-count")).toHaveText("4 results");
  const aligned = await page.locator(".results-head").evaluate((node) => {
    const title = node.querySelector(".results-title").getBoundingClientRect();
    const chip = node.querySelector(".results-chip").getBoundingClientRect();
    const bar = node.getBoundingClientRect();
    const mid = (box) => box.top + box.height / 2;
    return {
      titleChip: Math.abs(mid(title) - mid(chip)),
      chipRight: bar.right - chip.right,
      chipAfterTitle: chip.left > title.right,
    };
  });
  expect(aligned.titleChip).toBeLessThan(2);
  expect(aligned.chipRight).toBeLessThan(16);
  expect(aligned.chipAfterTitle).toBe(true);

  await replaceEditor(page, `SELECT * FROM ${name}_missing WHERE id = 'a';`);
  await pressMod(page, "A");
  await page.locator("#run").click();
  await expect(page.locator("#result-tab-result")).toHaveAttribute("aria-selected", "true");
  await expect(page.locator(".query-result")).toHaveCount(1);
  await expect(page.locator(".query-result").locator('[data-testid="result-note"].error')).toBeVisible();
  await openResultPane(page, "history");
  await expect(page.locator(".query-result")).toHaveCount(5);
  await expect(page.locator("#result-count")).toHaveText("5 results");
  await expect(page.locator(".query-result").nth(3)).toContainText("alpha");
  await expect(page.locator(".query-result").nth(4).locator('[data-testid="result-note"].error')).toBeVisible();

  await node(page, "queries/read.dql").click();
  await expect(page.locator("#file-name")).toHaveText("read.dql");
  await expect(page.locator(".query-result")).toHaveCount(0);
  await expect(page.locator("#result-count")).toHaveText("0 results");
  await expect(page.locator("#result-body")).not.toContainText("alpha");

  await node(page, "queries/edit.dql").click();
  await expect(page.locator(".query-result")).toHaveCount(5);
  await page.reload();
  await expect(page.locator("#file-name")).toHaveText("edit.dql");
  await expect(page.locator(".query-result")).toHaveCount(1);
  await openResultPane(page, "history");
  await expect(page.locator(".query-result")).toHaveCount(5);
  await expect(page.locator(".query-result").nth(3)).toContainText("alpha");
  await expect(page.locator(".query-result").nth(3).locator("table")).toContainText("alpha");

  const cached = cachedResults(app.workspace);
  expect(cached).toHaveLength(5);
  for (const file of cached) {
    expectSealed(file, [name, "alpha", "INSERT", "DROP"]);
  }
  expect(fs.statSync(path.join(app.workspace, ".dqlrs-cache")).mode & 0o777).toBe(0o700);

  await page.locator("#clear-results").click();
  await expect(page.locator(".query-result")).toHaveCount(0);
  await expect(page.locator("#result-count")).toHaveText("0 results");
  expect(cachedResults(app.workspace)).toHaveLength(0);

  await replaceEditor(page, `SELECT * FROM ${name} WHERE id = 'a';`);
  await pressMod(page, "A");
  await page.locator("#run").click();
  await expect(page.locator(".query-result")).toHaveCount(1);
  await expect(page.locator("#result-count")).toHaveText("1 result");
  await reveal(page, "queries/edit.dql");
  await node(page, "queries/edit.dql").click({ button: "right" });
  await page.locator("#menu-clear-results").click();
  await expect(page.locator(".query-result")).toHaveCount(0);
  expect(cachedResults(app.workspace)).toHaveLength(0);
});

test("opens a hovered result row as highlighted JSON", async ({ page, app }) => {
  const name = uniqueTable();
  app.trackTable(name);
  await replaceEditor(
    page,
    [
      `DROP TABLE IF EXISTS ${name};`,
      `CREATE TABLE ${name} (id STRING HASH KEY, sk NUMBER RANGE KEY) GLOBAL INDEX ('by-n', n NUMBER, sk NUMBER);`,
      `INSERT INTO ${name} (id, sk, label, n) VALUES ('a', 2, 'alpha', 7);`,
      `SELECT * FROM ${name} WHERE n = 7 AND sk = 2 USING by-n;`,
    ].join("\n"),
  );
  await pressMod(page, "A");
  await page.locator("#run").click();
  const row = page.locator("#result-table tbody tr");
  const peek = row.locator("[data-testid='row-peek']");
  await expect(row).toContainText("alpha");
  await page.mouse.move(0, 0);
  await expect(peek).toHaveCSS("opacity", "0");
  await row.hover();
  await expect(peek).toHaveCSS("opacity", "1");
  await peek.click();
  const dialog = page.locator("#row-pop");
  await expect(dialog).toBeVisible();
  const rowBox = await dialog.evaluate((node) => {
    const box = node.getBoundingClientRect();
    return {
      left: box.left,
      top: box.top,
      width: box.width,
      height: box.height,
      viewWidth: window.innerWidth,
      viewHeight: window.innerHeight,
    };
  });
  expect(rowBox.left).toBeLessThanOrEqual(1);
  expect(rowBox.top).toBeLessThanOrEqual(1);
  expect(rowBox.width).toBeGreaterThanOrEqual(rowBox.viewWidth - 1);
  expect(rowBox.height).toBeGreaterThanOrEqual(rowBox.viewHeight - 1);
  await expect(dialog.locator("#row-pop-title")).toHaveText("id = a");
  const chips = dialog.locator("[data-testid='row-key-chip']");
  await expect(chips).toHaveCount(2);
  await expect(chips.nth(0)).toContainText("sk = 2");
  await expect(chips.nth(0).locator('[data-key="range"]')).toBeVisible();
  await expect(chips.nth(1)).toContainText("n = 7");
  await expect(chips.nth(1).locator('[data-key="hash"]')).toBeVisible();
  const titleBox = await dialog.locator("#row-pop-title").boundingBox();
  const chipBox = await chips.nth(0).boundingBox();
  expect(chipBox.y).toBeGreaterThan(titleBox.y + titleBox.height - 1);
  const json = dialog.locator("[data-testid='row-json']");
  await expect(json).toContainText('"label": "alpha"');
  await expect(json).toContainText('"n": 7');
  await expect(json.locator(".tok-key", { hasText: '"label"' })).toBeVisible();
  await expect(json.locator(".tok-string", { hasText: '"alpha"' })).toBeVisible();
  await expect(json.locator(".tok-number", { hasText: "7" })).toBeVisible();
  const keyColor = await json.locator(".tok-key").first().evaluate((el) => getComputedStyle(el).color);
  expect(keyColor).toBe(await themeColor(page, "--tok-keyword"));
  await page.locator("#row-pop-close").click();
  await expect(dialog).toBeHidden();
  await peek.click();
  await expect(dialog).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(dialog).toBeHidden();

  await page.locator("#mode-tables").click();
  await page.locator("#table-search").fill(name);
  const browserRow = page.locator("#rows-table tbody tr").first();
  await expect(browserRow).toContainText("alpha");
  await browserRow.hover();
  await browserRow.locator("[data-testid='row-peek']").click();
  await expect(dialog).toBeVisible();
  await expect(dialog.locator("#row-pop-title")).toHaveText("id = a");
  await expect(chips).toHaveCount(1);
  await expect(chips).toContainText("sk = 2");
  await expect(chips.locator('[data-key="range"]')).toBeVisible();
});

test("runs a selection and shows the result table", async ({ page, app }) => {
  const name = uniqueTable();
  app.trackTable(name);
  await replaceEditor(
    page,
    [
      `DROP TABLE IF EXISTS ${name};`,
      `CREATE TABLE ${name} (id STRING HASH KEY);`,
      `INSERT INTO ${name} (id, label) VALUES ('a', 'alpha');`,
      `SELECT * FROM ${name} WHERE id = 'a';`,
    ].join("\n"),
  );
  await pressMod(page, "A");
  await page.locator("#run").click();
  await expect(page.locator("#result-table")).toContainText("alpha");
  await expect(page.locator("#result-meta")).toBeEmpty();
  const card = page.locator(".result-card").last();
  const meta = card.locator(".result-card-meta");
  const schema = card.locator(".result-schema");
  await expect(meta).toHaveText("1 row");
  const nameBox = await card.locator(".result-card-name").boundingBox();
  const schemaBox = await schema.boundingBox();
  const metaBox = await meta.boundingBox();
  const headBox = await card.locator(".result-card-head").boundingBox();
  expect(schemaBox.x).toBeGreaterThan(nameBox.x + nameBox.width - 1);
  expect(metaBox.x).toBeGreaterThan(schemaBox.x + schemaBox.width - 1);
  expect(metaBox.x - (schemaBox.x + schemaBox.width)).toBeLessThan(16);
  expect(headBox.x + headBox.width - (metaBox.x + metaBox.width)).toBeGreaterThan(80);
  expect(Math.abs(metaBox.y + metaBox.height / 2 - (schemaBox.y + schemaBox.height / 2))).toBeLessThan(4);
  const capacity = card.locator("[data-testid='result-card-capacity']");
  const elapsed = card.locator("[data-testid='result-card-time']");
  await expect(capacity).toHaveText(/^\d+(\.\d+)? RCU$/);
  await expect(elapsed).toHaveText(/^\d+ ms$|^\d+(\.\d)? s$/);
  const capacityBox = await capacity.boundingBox();
  const timeBox = await elapsed.boundingBox();
  expect(capacityBox.x).toBeGreaterThan(metaBox.x + metaBox.width - 1);
  expect(capacityBox.x - (metaBox.x + metaBox.width)).toBeLessThan(16);
  expect(timeBox.x).toBeGreaterThan(capacityBox.x + capacityBox.width - 1);
  expect(timeBox.x - (capacityBox.x + capacityBox.width)).toBeLessThan(16);
  expect(headBox.x + headBox.width - (timeBox.x + timeBox.width)).toBeGreaterThan(40);
  expect(Math.abs(capacityBox.y + capacityBox.height / 2 - (metaBox.y + metaBox.height / 2))).toBeLessThan(4);
  await expect(page.locator('[data-testid="run-status-ok"]').first()).toBeVisible();
  await expect(page.locator('[data-testid="result-note"].error')).toHaveCount(0);
  await expect(page.locator("#run-progress")).toBeHidden();
});

test("analyze scan matches the scan card and shows consumed RCU", async ({ page, app }, testInfo) => {
  const name = uniqueTable();
  app.trackTable(name);
  await replaceEditor(
    page,
    [
      `DROP TABLE IF EXISTS ${name};`,
      `CREATE TABLE ${name} (pk STRING HASH KEY, sk STRING RANGE KEY);`,
      `INSERT INTO ${name} (pk, sk, kind, name) VALUES ('sun', 'self', 'star', 'Sol');`,
      `SCAN * FROM ${name};`,
      `ANALYZE SCAN * FROM ${name};`,
    ].join("\n"),
  );
  await pressMod(page, "A");
  await page.locator("#run").click();
  await openResultPane(page, "history");

  const cards = page.locator(`.result-card[data-table="${name}"]`);
  await expect(cards).toHaveCount(2);
  const scan = cards.nth(0);
  const analyzed = cards.nth(1);
  await expect(scan.locator(".result-card-name")).toHaveText(name);
  await expect(analyzed.locator(".result-card-name")).toHaveText(name);
  await expect(scan.locator("thead th:not(.row-peek)")).toHaveText(["pk", "sk", "kind", "name"]);
  await expect(analyzed.locator("thead th:not(.row-peek)")).toHaveText(["pk", "sk", "kind", "name"]);
  await expect(analyzed.locator("thead th:not(.row-peek)").nth(0)).toHaveClass(/col-table/);
  await expect(analyzed.locator("thead th:not(.row-peek)").nth(1)).toHaveClass(/col-table/);
  await expect(scan.locator("tbody td:not(.row-peek)")).toHaveText(["sun", "self", "star", "Sol"]);
  await expect(analyzed.locator("tbody td:not(.row-peek)")).toHaveText(["sun", "self", "star", "Sol"]);
  const labels = await page.locator("[data-testid='result-card-capacity']").allInnerTexts();
  expect(labels.length).toBeGreaterThan(0);
  for (const label of labels) expect(label).not.toMatch(/^0(?:\.0+)? RCU$/);

  const capacity = analyzed.locator("[data-testid='result-card-capacity']");
  await expect(capacity).toBeVisible();
  await expect(capacity).toHaveText(/^(?:[1-9]\d*|0\.\d*[1-9]\d*)(?:\.\d+)? RCU$/);
  await expect(scan.locator("[data-testid='result-card-capacity']")).toHaveText(await capacity.innerText());

  await scan.evaluate((card) => {
    const pane = card.closest("#result-body");
    const top = card.getBoundingClientRect().top - pane.getBoundingClientRect().top + pane.scrollTop;
    pane.scrollTop = Math.max(0, top - 8);
  });
  await page.locator("#result-body").screenshot({
    path: playwrightArtifact(`analyze-scan-rcu-${testInfo.project.name}.png`),
  });
});

test("hides a zero RCU chip and keeps a positive write cost", async ({ page, app }, testInfo) => {
  await page.goto(`${app.baseURL}/`);
  await expect(page.locator("#file-name")).toHaveText("edit.dql");
  await page.route("**/api/run", async (route) => {
    const lines = [
      { event: "statement", index: 0 },
      {
        event: "result",
        index: 0,
        result: {
          statement: "SCAN * FROM quiet;",
          ok: true,
          kind: "items",
          message: "",
          items: [{ id: "a", label: "alpha" }],
          columns: [
            { name: "id", table: "hash" },
            { name: "label" },
          ],
          elapsed_ms: 4,
          read_units: 0,
          write_units: 0,
          error: "",
        },
      },
      { event: "statement", index: 1 },
      {
        event: "result",
        index: 1,
        result: {
          statement: "SCAN * FROM billed;",
          ok: true,
          kind: "items",
          message: "",
          items: [{ id: "b" }],
          columns: [{ name: "id", table: "hash" }],
          elapsed_ms: 6,
          read_units: 0,
          write_units: 1.5,
          error: "",
        },
      },
    ];
    await route.fulfill({
      status: 200,
      headers: { "Content-Type": "application/x-ndjson" },
      body: lines.map((line) => JSON.stringify(line)).join("\n") + "\n",
    });
  });
  await replaceEditor(page, "SCAN * FROM quiet;\nSCAN * FROM billed;");
  await pressMod(page, "A");
  await page.locator("#run").click();
  await openResultPane(page, "history");

  const quiet = page.locator(".result-card[data-table='quiet']");
  const billed = page.locator(".result-card[data-table='billed']");
  await expect(quiet).toBeVisible();
  await expect(quiet.locator("[data-testid='result-card-capacity']")).toHaveCount(0);
  await expect(quiet.locator("[data-testid='result-card-time']")).toHaveText("4 ms");
  await expect(quiet).toContainText("alpha");
  await expect(billed.locator("[data-testid='result-card-capacity']")).toHaveText("1.5 WCU");
  await expect(billed.locator("[data-testid='result-card-capacity']")).not.toContainText("RCU");

  await quiet.evaluate((card) => {
    const pane = card.closest("#result-body");
    const top = card.getBoundingClientRect().top - pane.getBoundingClientRect().top + pane.scrollTop;
    pane.scrollTop = Math.max(0, top - 8);
  });
  await page.locator("#result-body").screenshot({
    path: playwrightArtifact(`result-card-zero-rcu-${testInfo.project.name}.png`),
  });
});

test("pins the latest result at the top of the results pane", async ({ page, app }) => {
  const name = uniqueTable();
  app.trackTable(name);
  const rows = Array.from({ length: 12 }, (_, index) => `('r${index}', 'v${index}')`).join(", ");
  await replaceEditor(
    page,
    [
      `DROP TABLE IF EXISTS ${name};`,
      `CREATE TABLE ${name} (id STRING HASH KEY);`,
      `INSERT INTO ${name} (id, label) VALUES ${rows};`,
      `SCAN * FROM ${name};`,
      `SELECT * FROM ${name} WHERE id = 'r0';`,
    ].join("\n"),
  );
  await pressMod(page, "A");
  await page.locator("#run").click();

  await openResultPane(page, "history");
  const body = page.locator("#result-body");
  const results = page.locator(".query-result");
  await expect(results).toHaveCount(5);
  await expect(results.last()).toContainText("v0");
  await expect(results.last().locator("tbody tr")).toHaveCount(1);

  const placed = await body.evaluate((node) => {
    const pane = node.getBoundingClientRect();
    const shells = [...node.querySelectorAll(".query-result .result-shell")];
    const latest = shells[shells.length - 1].getBoundingClientRect();
    const earlier = shells[0].getBoundingClientRect();
    return {
      gap: latest.top - pane.top,
      roomBelow: pane.bottom - latest.bottom,
      earlierAbove: pane.top - earlier.bottom,
      scrollTop: node.scrollTop,
      maxScroll: node.scrollHeight - node.clientHeight,
    };
  });
  expect(placed.gap).toBeGreaterThanOrEqual(6);
  expect(placed.gap).toBeLessThan(16);
  expect(placed.roomBelow).toBeGreaterThan(80);
  expect(placed.scrollTop).toBeGreaterThan(20);
  expect(Math.abs(placed.maxScroll - placed.scrollTop)).toBeLessThan(3);
  expect(placed.earlierAbove).toBeGreaterThan(0);

  await body.evaluate((node) => {
    node.scrollTop = 0;
  });
  const revealed = await body.evaluate((node) => {
    const pane = node.getBoundingClientRect();
    const first = node.querySelector(".query-result .result-shell").getBoundingClientRect();
    const latest = node.querySelector(".query-result:last-of-type .result-shell").getBoundingClientRect();
    return {
      firstGap: first.top - pane.top,
      latestBelow: latest.top > pane.bottom,
    };
  });
  expect(revealed.firstGap).toBeGreaterThanOrEqual(6);
  expect(revealed.firstGap).toBeLessThan(16);
  expect(revealed.latestBelow).toBe(true);
});

test("expands a result card query from the left dot", async ({ page, app }) => {
  const name = uniqueTable();
  app.trackTable(name);
  await replaceEditor(
    page,
    [
      `DROP TABLE IF EXISTS ${name};`,
      `CREATE TABLE ${name} (id STRING HASH KEY);`,
      `INSERT INTO ${name} (id, label) VALUES ('a', 'alpha');`,
      `SELECT * FROM ${name} WHERE id = 'a';`,
    ].join("\n"),
  );
  await pressMod(page, "A");
  await page.locator("#run").click();
  await openResultPane(page, "history");

  const shells = page.locator(".result-shell");
  await expect(shells).toHaveCount(4);
  await expect(page.locator(".result-shell [data-testid='result-query-toggle']")).toHaveCount(4);

  const ink = await themeColor(page, "--teal-ink");
  const dotColor = await themeColor(page, "--dot");
  const drop = shells.nth(0);
  const dropDot = drop.locator("[data-testid='result-query-toggle']");
  const dropQuery = drop.locator("[data-testid='result-card-query']");
  const noteText = await drop.locator(".note-text").boundingBox();
  const noteDot = await dropDot.boundingBox();
  expect(Math.abs((noteDot.y + noteDot.height / 2) - (noteText.y + noteText.height / 2))).toBeLessThan(3);
  await expect(dropQuery).toBeHidden();
  await expect(dropDot).toHaveCSS("opacity", "0.5");
  await drop.hover();
  await expect(dropDot).toHaveCSS("opacity", "0.75");
  await expect(dropDot).toHaveCSS("transform", "matrix(1.25, 0, 0, 1.25, -4, 0)");
  await dropDot.click();
  await expect(dropQuery).toBeVisible();
  await expect(dropQuery).toContainText("DROP TABLE");
  await expect(dropDot).toHaveCSS("background-color", ink);
  await page.mouse.move(0, 0);
  await expect(dropDot).toHaveCSS("opacity", "0.75");
  await expect(dropDot).toHaveCSS("transform", "matrix(1.25, 0, 0, 1.25, -4, 0)");
  await drop.hover();
  await dropDot.click();
  await expect(dropQuery).toBeHidden();
  await page.mouse.move(0, 0);
  await expect(dropDot).toHaveCSS("opacity", "0.5");
  await expect(dropDot).toHaveCSS("background-color", dotColor);

  const card = page.locator(".result-card");
  const query = card.locator("[data-testid='result-card-query']");
  const dot = card.locator("xpath=ancestor::*[contains(@class,'result-shell')]").locator("[data-testid='result-query-toggle']");
  await expect(query).toBeHidden();
  await expect(dot).toHaveCSS("background-color", dotColor);
  await expect(dot).toHaveCSS("opacity", "0.5");
  await expect(dot).toHaveCSS("transform", "matrix(1, 0, 0, 1, -4, 0)");

  const noteBox = await page.locator("#result-body [data-testid='result-note']").first().boundingBox();
  const resting = await chevronPlacement(card, dot);
  const center = resting.iconBox.x + resting.iconBox.width / 2;
  expect(Math.abs(resting.cardBox.x - noteBox.x)).toBeLessThan(2);
  expect(Math.abs(center - resting.cardBox.x)).toBeLessThan(2);
  expect(resting.iconBox.x).toBeLessThan(resting.cardBox.x - 1);
  expect(resting.iconBox.y - resting.cardBox.y).toBeGreaterThanOrEqual(8);
  expect(Math.abs(resting.icon - resting.head)).toBeLessThan(4);
  expect(resting.iconBox.width).toBeLessThanOrEqual(10);

  await card.hover();
  await expect(dot).toHaveCSS("opacity", "0.75");
  await expect(dot).toHaveCSS("transform", "matrix(1.25, 0, 0, 1.25, -4, 0)");
  const popped = await chevronPlacement(card, dot);
  expect(popped.iconBox.width).toBeGreaterThan(resting.iconBox.width * 1.15);
  expect(popped.iconBox.width).toBeLessThan(resting.iconBox.width * 1.4);
  expect(popped.iconBox.x).toBeLessThan(resting.iconBox.x);

  const before = await card.boundingBox();
  const beforeTop = popped.iconBox.y - popped.cardBox.y;
  await dot.click();
  await expect(query).toBeVisible();
  await expect(query).toContainText(`SELECT * FROM ${name}`);
  await expect(dot).toHaveAttribute("aria-expanded", "true");
  await expect(dot).toHaveCSS("background-color", ink);
  await expect(dot).toHaveCSS("opacity", "0.75");
  const opened = await card.boundingBox();
  const openedPlace = await chevronPlacement(card, dot);
  expect(opened.height).toBeGreaterThan(before.height + 8);
  expect(Math.abs(opened.x - before.x)).toBeLessThan(1);
  expect(Math.abs((openedPlace.iconBox.y - openedPlace.cardBox.y) - beforeTop)).toBeLessThan(1);
  await page.mouse.move(0, 0);
  await expect(dot).toHaveCSS("transform", "matrix(1.25, 0, 0, 1.25, -4, 0)");
  await expect(dot).toHaveCSS("opacity", "0.75");
  await expect(dot).toHaveCSS("background-color", ink);
  const openRest = await chevronPlacement(card, dot);
  expect(Math.abs((openRest.iconBox.y - openRest.cardBox.y) - (resting.iconBox.y - resting.cardBox.y))).toBeLessThan(3);

  await card.hover();
  await expect(dot).toHaveCSS("transform", "matrix(1.25, 0, 0, 1.25, -4, 0)");
  await dot.click();
  await expect(query).toBeHidden();
  await expect(dot).toHaveAttribute("aria-expanded", "false");
  await expect(dot).toHaveCSS("background-color", dotColor);
  await page.mouse.move(0, 0);
  await expect(dot).toHaveCSS("opacity", "0.5");
  await expect(dot).toHaveCSS("transform", "matrix(1, 0, 0, 1, -4, 0)");

  const rows = Array.from({ length: 12 }, (_, index) => `('r${index}', 'v${index}')`).join(", ");
  await replaceEditor(
    page,
    [
      `INSERT INTO ${name} (id, label) VALUES ${rows};`,
      `SCAN * FROM ${name};`,
    ].join("\n"),
  );
  await pressMod(page, "A");
  await page.locator("#run").click();
  const tallShell = page.locator(".result-shell").last();
  const tall = tallShell.locator(".result-card");
  await expect(tall.locator("tbody tr")).toHaveCount(13);
  const tallDot = tallShell.locator("[data-testid='result-query-toggle']");
  const large = await chevronPlacement(tall, tallDot);
  expect(Math.abs(large.icon - large.head)).toBeLessThan(4);
  expect(Math.abs(large.icon - large.card)).toBeGreaterThan(40);
});

async function chevronPlacement(card, chevron) {
  const cardBox = await card.boundingBox();
  const headBox = await card.locator(".result-card-head").boundingBox();
  const iconBox = await chevron.boundingBox();
  return {
    cardBox,
    iconBox,
    icon: iconBox.y + iconBox.height / 2,
    head: headBox.y + headBox.height / 2,
    card: cardBox.y + cardBox.height / 2,
  };
}

test("shows an explain plan as operations and conditions", async ({ page, app }, testInfo) => {
  const name = uniqueTable();
  app.trackTable(name);
  await replaceEditor(
    page,
    [
      `DROP TABLE IF EXISTS ${name};`,
      `CREATE TABLE ${name} (id STRING HASH KEY, n NUMBER RANGE KEY);`,
    ].join("\n"),
  );
  await pressMod(page, "A");
  await page.locator("#run").click();
  await expect(page.locator('[data-testid="result-note"].error')).toHaveCount(0);

  await replaceEditor(
    page,
    `EXPLAIN SELECT CONSISTENT name FROM ${name} WHERE id = 'a' AND n > 1 AND name = 'ada';`,
  );
  await pressMod(page, "A");
  await page.locator("#run").click();

  const plan = page.locator('[data-testid="explain-plan"]');
  await expect(plan).toBeVisible();
  await expect(plan.locator('[data-testid="explain-step"]')).toHaveCount(1);
  await expect(plan.locator('[data-testid="explain-op"]')).toHaveText("query");
  await expect(plan.locator('[data-testid="explain-target"]')).toHaveText(name);
  await expect(plan.locator('[data-testid="explain-index"]')).toHaveText("TABLE");
  const line = await plan.locator(".explain-op").evaluate((node) => {
    const style = getComputedStyle(node);
    const boxes = [...node.children].map((child) => child.getBoundingClientRect());
    const top = Math.min(...boxes.map((box) => box.top));
    const bottom = Math.max(...boxes.map((box) => box.bottom));
    return {
      display: style.display,
      direction: style.flexDirection,
      wrap: style.flexWrap,
      count: boxes.length,
      ordered: boxes.every((box, index) => index === 0 || box.left >= boxes[index - 1].left),
      oneLine: bottom - top < 28,
    };
  });
  expect(line).toEqual({ display: "flex", direction: "row", wrap: "nowrap", count: 3, ordered: true, oneLine: true });
  const fields = plan.locator(".explain-fields");
  const field = (label) =>
    fields.locator("dt", { hasText: new RegExp("^" + label + "$") }).locator("xpath=following-sibling::dd[1]");
  const detailLabels = [
    "projection expression",
    "key condition expression",
    "filter expression",
    "attribute names",
    "attribute values",
    "consistent",
    "operation",
  ];
  const labels = ["table name", "index", ...detailLabels];
  await expect(fields.locator("dt")).toHaveText(detailLabels);
  await expect(field("projection expression")).toContainText("#f");
  await expect(field("key condition expression")).toContainText("id = ");
  await expect(field("key condition expression")).toContainText("n > ");
  await expect(field("filter expression")).toContainText("#f");
  await expect(field("attribute names")).toContainText("name");
  await expect(field("attribute values")).toContainText('"a"');
  await expect(field("attribute values")).toContainText('"ada"');
  await expect(field("attribute values")).toContainText("1");
  await expect(field("consistent")).toHaveText("true");
  await expect(field("operation")).toHaveText("query");
  await page.locator("#result-body").screenshot({
    path: playwrightArtifact(`explain-attributes-${testInfo.project.name}.png`),
  });
  await expect(page.locator("#result-meta")).toBeEmpty();
  await expect(page.locator(".query-result").last().locator('[data-testid="result-note"]')).toHaveCount(0);
  await expect(page.locator('[data-testid="run-status-error"]')).toHaveCount(0);

  const toggle = plan.locator('[data-testid="explain-raw"]');
  const raw = plan.locator('[data-testid="explain-json"]');
  await expect(toggle).not.toBeChecked();
  await expect(raw).toBeHidden();
  await toggle.check();
  await expect(plan.locator('[data-testid="explain-step"]')).toBeHidden();
  await expect(raw).toBeVisible();
  const text = await raw.innerText();
  const parsed = JSON.parse(text);
  expect(parsed).toHaveLength(1);
  expect(Object.keys(parsed[0])).toEqual(labels);
  expect(parsed[0]["table name"]).toBe(name);
  expect(parsed[0].index).toBe("TABLE");
  expect(parsed[0]["projection expression"]).toContain("#f");
  expect(parsed[0]["key condition expression"]).toContain("id = ");
  expect(parsed[0]["key condition expression"]).toContain("n > ");
  expect(parsed[0]["filter expression"]).toContain("#f");
  expect(parsed[0]["attribute names"]).toContain("name");
  expect(parsed[0]["attribute values"]).toContain('"a"');
  expect(parsed[0]["attribute values"]).toContain('"ada"');
  expect(parsed[0].operation).toBe("query");
  await page.locator("#result-body").screenshot({
    path: playwrightArtifact(`explain-json-${testInfo.project.name}.png`),
  });
  await page.reload();
  await expect(page.locator("#file-name")).toHaveText("edit.dql");
  await replaceEditor(
    page,
    `EXPLAIN SELECT CONSISTENT name FROM ${name} WHERE id = 'a' AND n > 1 AND name = 'ada';`,
  );
  await pressMod(page, "A");
  await page.locator("#run").click();
  const again = page.locator(".query-result").last().locator('[data-testid="explain-plan"]');
  await expect(again.locator('[data-testid="explain-raw"]')).toBeChecked();
  await expect(again.locator('[data-testid="explain-json"]')).toBeVisible();
  await again.locator('[data-testid="explain-raw"]').uncheck();
  await expect(again.locator('[data-testid="explain-step"]')).toBeVisible();
  await expect(again.locator('[data-testid="explain-json"]')).toBeHidden();
});

test("stops a throttled insert from the stop button", async ({ page, app }) => {
  const name = uniqueTable();
  app.trackTable(name);
  const tuples = Array.from({ length: 80 }, (_, index) => `('r${index}', ${index})`).join(", ");
  await replaceEditor(
    page,
    [
      `DROP TABLE IF EXISTS ${name};`,
      `CREATE TABLE ${name} (id STRING HASH KEY);`,
      `INSERT INTO ${name} (id, n) VALUES ${tuples} THROTTLE 5 5;`,
    ].join("\n"),
  );
  await pressMod(page, "A");
  await page.locator("#run").click();
  await expect(page.locator("#stop")).toBeVisible();
  await expect(page.locator("#run")).toBeHidden();
  await expect(page.locator("#run-progress")).toBeVisible();
  await expect(page.locator('[data-testid="run-status-running"]')).toBeVisible();
  await page.locator("#stop").click();
  await expect(page.locator('[data-testid="result-note"].error')).toContainText("Query stopped");
  await expect(page.locator("#run")).toBeVisible();
  await expect(page.locator("#run")).toBeEnabled();
  await expect(page.locator("#stop")).toBeHidden();
  await expect(page.locator("#run-progress")).toBeHidden();
});

test("shows a progress bar and a running gutter mark for a throttled insert", async ({ page, app }) => {
  const name = uniqueTable();
  app.trackTable(name);
  const tuples = Array.from({ length: 30 }, (_, index) => `('r${index}', ${index})`).join(", ");
  await replaceEditor(
    page,
    [
      `DROP TABLE IF EXISTS ${name};`,
      `CREATE TABLE ${name} (id STRING HASH KEY);`,
      `INSERT INTO ${name} (id, n) VALUES ${tuples} THROTTLE 10 10;`,
    ].join("\n"),
  );
  await pressMod(page, "A");
  await page.locator("#run").click();
  await expect(page.locator("#stop")).toBeVisible();
  await expect(page.locator("#run")).toBeHidden();
  await expect(page.locator("#run-progress")).toBeVisible();
  await expect(page.locator('[data-testid="run-status-running"]')).toBeVisible();
  await expect(page.locator("#run-progress")).toBeHidden({ timeout: 30_000 });
  await expect(page.locator("#run")).toBeVisible();
  await expect(page.locator("#run")).toBeEnabled();
  await expect(page.locator("#stop")).toBeHidden();
  await expect(page.locator('[data-testid="result-note"]').filter({ hasText: "30 rows inserted" })).toBeVisible();
  await expect(page.locator('[data-testid="run-status-error"]')).toHaveCount(0);
});

test("places a play button on the left of the run box and runs that range", async ({ page, app }) => {
  await node(page, "queries/read.dql").click();
  await expect(page.locator(".run-float")).toHaveCount(0);

  await page.locator(".cm-line", { hasText: "SELECT * FROM pw_missing_table" }).click();
  const button = page.locator(".run-float");
  await expect(button).toBeVisible();
  await expect(button).toHaveAttribute("aria-label", "Run selection");
  const place = await page.evaluate(() => {
    const buttonBox = document.querySelector(".run-float").getBoundingClientRect();
    const fill = document.querySelector(".cm-run-fill").getBoundingClientRect();
    const radius = parseFloat(getComputedStyle(document.querySelector(".run-float")).borderRadius);
    return {
      buttonRight: buttonBox.right,
      fillLeft: fill.left,
      buttonMidY: buttonBox.top + buttonBox.height / 2,
      fillTop: fill.top,
      fillBottom: fill.bottom,
      width: buttonBox.width,
      height: buttonBox.height,
      radius,
    };
  });
  expect(place.buttonRight).toBeLessThanOrEqual(place.fillLeft + 1);
  expect(place.buttonMidY).toBeGreaterThan(place.fillTop - 2);
  expect(place.buttonMidY).toBeLessThan(place.fillBottom + 2);
  expect(Math.abs(place.width - place.height)).toBeLessThan(1);
  expect(place.radius).toBeGreaterThanOrEqual(place.width / 2 - 0.5);

  const name = uniqueTable();
  app.trackTable(name);
  await replaceEditor(
    page,
    [
      `DROP TABLE IF EXISTS ${name};`,
      `CREATE TABLE ${name} (id STRING HASH KEY);`,
      `INSERT INTO ${name} (id, label) VALUES ('a', 'alpha');`,
      `SELECT * FROM ${name} WHERE id = 'a';`,
      `SCAN * FROM pw_missing_table;`,
    ].join("\n"),
  );
  await page.locator(".cm-line", { hasText: "DROP TABLE" }).dragTo(page.locator(".cm-line", { hasText: "VALUES" }));
  await page.locator("#run").click();
  await expect(page.locator('[data-testid="result-note"]').filter({ hasText: "one row inserted" })).toBeVisible();

  await page.locator(".cm-line", { hasText: "INSERT INTO" }).dragTo(page.locator(".cm-line", { hasText: "SELECT * FROM" }));
  await page.locator(".run-float").click();
  await expect(page.locator("#result-table")).toContainText("alpha");
  await expect(page.locator('[data-testid="result-note"].error')).toHaveCount(0);
  await expect(page.locator("#run")).toBeEnabled();
});

test("show-tables-like and ls glob refresh=True reload a changed table", async ({ page, app }, testInfo) => {
  const name = uniqueTable();
  const other = uniqueTable();
  app.trackTable(name);
  app.trackTable(other);

  async function runEditor(text) {
    await replaceEditor(page, text);
    await expect(page.locator("#editor-content")).toContainText(text.split("\n")[0]);
    await pressMod(page, "A");
    await page.locator("#run").click();
  }

  await runEditor(
    [
      `CREATE TABLE ${name} (id STRING HASH KEY);`,
      `CREATE TABLE ${other} (id STRING HASH KEY);`,
      `ls ${name}`,
    ].join("\n"),
  );
  const cached = page.locator('[data-testid="result-note"]').filter({ hasText: "Hash Key" });
  await expect(cached).toContainText("N/A");
  await expect(cached).not.toContainText("THROUGHPUT");
  await expect(cached).toContainText(name);

  await runEditor(`ALTER TABLE ${name} SET THROUGHPUT (2, 3);`);
  await expect(page.locator('[data-testid="result-note"]').filter({ hasText: "Updated throughput" })).toBeVisible();
  await expect(page.locator('[data-testid="result-note"].error')).toHaveCount(0);

  await runEditor(`ls ${name}`);
  await expect(page.locator(".query-result").last().locator('[data-testid="result-note"]').filter({ hasText: "Hash Key" })).not.toContainText("THROUGHPUT (2, 3)");

  await runEditor("SHOW TABLES;");
  const shownRow = page.locator(".query-result").last().locator(".describe-tables tr", { hasText: name });
  await expect(shownRow.locator("td").nth(2)).toHaveText("2");
  await expect(shownRow.locator("td").nth(3)).toHaveText("3");
  // The create snapshot has no throughput, which the card prints as an em dash.
  // SHOW reloads that saved description, so the live read capacity is shown.
  await expect(page.locator(".query-result").last().locator(".describe-tables tr", { hasText: other }).locator("td").nth(2)).toHaveText("0");
  await shownRow.screenshot({ path: playwrightArtifact(`show-refresh-${testInfo.project.name}.png`) });

  await runEditor(`DESCRIBE ${name};`);
  const describedFresh = page.locator(".query-result").last().locator('[data-testid="result-note"]').filter({ hasText: "Hash Key" });
  await expect(describedFresh).toContainText("THROUGHPUT (2, 3)");
  await expect(describedFresh.locator(".describe-stats")).toContainText("2");
  await expect(describedFresh.locator(".describe-stats")).toContainText("3");
  await describedFresh.screenshot({ path: playwrightArtifact(`describe-refresh-${testInfo.project.name}.png`) });

  await runEditor(`ls ${name}* refresh=True`);
  const fresh = page.locator(".query-result").last().locator('[data-testid="result-note"]').filter({ hasText: "Hash Key" });
  await expect(fresh).toContainText("THROUGHPUT (2, 3)");
  await expect(fresh).toContainText(name);
  await expect(fresh.locator("[data-testid='cache-hint']")).toHaveAttribute("aria-label", /Refreshed the cached table list/);
  await expect(fresh).not.toContainText(other);

  await runEditor(`SHOW TABLES LIKE '${name}';`);
  await expect(page.locator("#result-table")).toContainText(name);
  await expect(page.locator("#result-table")).not.toContainText(other);
  await expect(page.locator("#result-meta")).toBeEmpty();
  await expect(page.locator(".result-card").last().locator(".result-card-meta")).toHaveText("1 row");
  await expect(page.locator(".query-result").last().locator("[data-testid='intelligent-match']")).toHaveCount(0);

  await runEditor(`SHOW TABLES LIKE '${name}%';`);
  await expect(page.locator("#result-table")).toContainText(name);
  await expect(page.locator("#result-meta")).toBeEmpty();
  await expect(page.locator(".result-card").last().locator(".result-card-meta")).toHaveText("1 row");
  await expect(page.locator(".query-result").last().locator("[data-testid='intelligent-match']")).toHaveCount(0);
});

test("show-tables-like-intelligent-match notes similar names and related keys", async ({ page, app }) => {
  const shop = `bookstore_${Date.now().toString(36).slice(-4)}`;
  const catalog = `${shop}_catalog`;
  const editions = `${shop}_editions`;
  const orders = `${shop}_orders`;
  const shipments = `${shop}_shipments`;
  const buyer = `zzqq${Math.random().toString(36).slice(2, 8)}`;
  for (const table of [catalog, editions, orders, shipments]) app.trackTable(table);

  async function runEditor(text) {
    await replaceEditor(page, text);
    await expect(page.locator("#editor-content")).toContainText(text.split("\n")[0]);
    await pressMod(page, "A");
    await page.locator("#run").click();
  }

  await runEditor(
    [
      `CREATE TABLE ${catalog} (isbn STRING HASH KEY, title STRING);`,
      `CREATE TABLE ${editions} (isbn STRING HASH KEY, edition NUMBER RANGE KEY);`,
      `INSERT INTO ${catalog} (isbn, title) VALUES ('9780131103627', 'The C Programming Language');`,
      `INSERT INTO ${editions} (isbn, edition) VALUES ('9780131103627', 2);`,
      `SHOW TABLES LIKE '${shop}';`,
    ].join("\n"),
  );
  const many = page.locator(".describe").filter({ hasText: "similar names" });
  await expect(many.locator("[data-testid='intelligent-match']")).toContainText(`No exact match for "${shop}"`);
  await expect(many.locator("[data-testid='intelligent-match']")).toContainText("showing similar names");
  await expect(many.locator(".describe-table-name", { hasText: catalog })).toHaveCount(1);
  await expect(many.locator(".describe-table-name", { hasText: editions })).toHaveCount(1);
  await expect(many.locator(".describe-status.is-active")).toHaveCount(2);
  await expect(many.locator("th", { hasText: "Items" })).toBeVisible();
  await expect(many.locator("#result-table")).toHaveCount(0);

  await runEditor(`SHOW TABLES LIKE '${catalog}';`);
  await expect(page.locator("#result-table")).toContainText(catalog);
  await expect(page.locator("#result-table")).not.toContainText(editions);
  await expect(page.locator(".query-result").last().locator("[data-testid='intelligent-match']")).toHaveCount(0);

  await runEditor(
    [
      `CREATE TABLE ${orders} (${buyer} STRING HASH KEY, title STRING);`,
      `CREATE TABLE ${shipments} (${buyer} STRING HASH KEY, shipment_id STRING RANGE KEY);`,
      `INSERT INTO ${orders} (${buyer}, title) VALUES ('ord-1001', 'The C Programming Language');`,
      `INSERT INTO ${shipments} (${buyer}, shipment_id) VALUES ('ord-1001', 'shp-9');`,
      `SHOW TABLES LIKE '${buyer}';`,
    ].join("\n"),
  );
  const related = page.locator(".describe").filter({ hasText: "related keys" });
  await expect(related.locator("[data-testid='intelligent-match']")).toContainText(`No exact match for "${buyer}"`);
  await expect(related.locator("[data-testid='intelligent-match']")).toContainText("showing related keys");
  await expect(related.locator(".describe-table-name", { hasText: orders })).toHaveCount(1);
  await expect(related.locator(".describe-table-name", { hasText: shipments })).toHaveCount(1);
  await expect(related.locator(".describe-status.is-active")).toHaveCount(2);
  await expect(related).not.toContainText("similar names");

  // qqqxxyyzz scores as a related key of the zzqq… hash above.
  await runEditor("SHOW TABLES LIKE 'mnvv77kk';");
  await expect(page.locator(".query-result").last().locator("[data-testid='intelligent-match']")).toHaveCount(0);
  await expect(page.locator("#result-meta")).toBeEmpty();
  await expect(page.locator(".result-card").last().locator(".result-card-meta")).toHaveText("0 rows");
  await expect(page.locator("#result-body")).toContainText("No rows");
});

test("describe-table matches ls when one table matches", async ({ page, app }, testInfo) => {
  const stem = uniqueTable();
  const name = `${stem}a`;
  const other = `${stem}b`;
  app.trackTable(name);
  app.trackTable(other);

  async function runEditor(text) {
    await replaceEditor(page, text);
    await expect(page.locator("#editor-content")).toContainText(text.split("\n")[0]);
    await pressMod(page, "A");
    await page.locator("#run").click();
  }

  await runEditor(
    [
      `CREATE TABLE ${name} (id STRING HASH KEY, n NUMBER RANGE KEY);`,
      `CREATE TABLE ${other} (id STRING HASH KEY);`,
      `DESCRIBE ${name};`,
    ].join("\n"),
  );
  const described = page.locator(".describe").filter({ hasText: "Hash Key" });
  await expectDescription(page, described, name);
  await expect(described).not.toContainText(other);
  await expect(described.locator("[data-testid='cache-hint']")).toHaveCount(0);

  await runEditor(`ls ${name}`);
  const listed = page.locator(".query-result").last().locator(".describe").filter({ hasText: "Hash Key" });
  await expectDescription(page, listed, name);
  await expect(listed).not.toContainText(other);
  await expectCacheHint(listed, testInfo, "detail");

  await runEditor(`ls ${name}*`);
  const globbed = page.locator(".query-result").last().locator(".describe").filter({ hasText: "Hash Key" });
  await expect(globbed.locator(".describe-name")).toHaveText(name);
  await expect(globbed).not.toContainText(other);

  await runEditor(`ls ${stem}*`);
  const summary = page.locator(".query-result").last().locator(".describe").filter({ hasText: stem });
  await expect(summary.locator(".describe-table-name", { hasText: name })).toHaveCount(1);
  await expect(summary.locator(".describe-table-name", { hasText: other })).toHaveCount(1);
  await expect(summary.locator("th", { hasText: "Items" })).toBeVisible();
  await expect(summary.locator(".describe-status.is-active")).toHaveCount(2);
  await expect(summary).not.toContainText("Hash Key");
  await expect(summary.locator("[data-testid='intelligent-match']")).toHaveCount(0);
  await expect(summary.locator("#result-table")).toHaveCount(0);
  await expectCacheHint(summary, testInfo, "summary");

  await runEditor("ls;");
  const all = page.locator(".query-result").last().locator(".describe").filter({ hasText: name });
  await expect(all.locator("th", { hasText: "Status" })).toBeVisible();
  await expect(all.locator(".describe-table-name", { hasText: name })).toHaveCount(1);
  await expect(all.locator(".describe-table-name", { hasText: other })).toHaveCount(1);
  await expect(all.locator("[data-testid='intelligent-match']")).toHaveCount(0);
  await expect(page.locator("#result-meta")).toBeEmpty();

  await runEditor("SHOW TABLES;");
  const shown = page.locator(".query-result").last().locator(".describe").filter({ hasText: name });
  await expect(shown.locator("th", { hasText: "Items" })).toBeVisible();
  await expect(shown.locator(".describe-table-name", { hasText: name })).toHaveCount(1);
  await expect(shown.locator(".describe-table-name", { hasText: other })).toHaveCount(1);
  await expect(shown.locator(".describe-status.is-active").first()).toBeVisible();
  await expect(shown.locator("[data-testid='intelligent-match']")).toHaveCount(0);
  await expect(shown.locator("#result-table")).toHaveCount(0);
  await expect(shown.locator("[data-testid='cache-hint']")).toHaveCount(0);
  await expect(page.locator("#result-meta")).toBeEmpty();
});

test("ls-intelligent-match notes partial names when nothing matches exactly", async ({ page, app }) => {
  const stem = uniqueTable();
  const name = `${stem}alpha`;
  const other = `${stem}beta`;
  app.trackTable(name);
  app.trackTable(other);

  async function runEditor(text) {
    await replaceEditor(page, text);
    await expect(page.locator("#editor-content")).toContainText(text.split("\n")[0]);
    await pressMod(page, "A");
    await page.locator("#run").click();
  }

  await runEditor(
    [`CREATE TABLE ${name} (id STRING HASH KEY);`, `CREATE TABLE ${other} (id STRING HASH KEY);`, `ls ${stem}`].join("\n"),
  );
  const many = page.locator(".describe").filter({ hasText: "similar names" });
  await expect(many.locator("[data-testid='intelligent-match']")).toContainText(`No exact match for "${stem}"`);
  await expect(many.locator("[data-testid='intelligent-match']")).toContainText("showing similar names");
  await expect(many.locator(".describe-match-pattern")).toContainText(`"${stem}"`);
  await expect(many.locator("[data-testid='cache-hint']")).toHaveCount(1);
  await expect(many.locator(".describe-table-name", { hasText: name })).toHaveCount(1);
  await expect(many.locator(".describe-table-name", { hasText: other })).toHaveCount(1);
  await expect(many.locator(".describe-status.is-active")).toHaveCount(2);
  await expect(many.locator(".describe-summary")).toHaveCount(0);
  await expect(many).not.toContainText("Hash Key");

  await runEditor(`ls ${stem}alp`);
  const one = page.locator(".describe").filter({ hasText: "Hash Key" });
  await expect(one.locator(".describe-name")).toHaveText(name);
  await expect(one.locator("[data-testid='intelligent-match']")).toContainText(`No exact match for "${stem}alp"`);
  await expect(one.locator("[data-testid='intelligent-match']")).toContainText("showing similar names");
  await expect(one).not.toContainText(other);
});

test("ls-related-keys lists tables whose keys match", async ({ page, app }) => {
  const orders = `red${uniqueTable()}`;
  const invoices = `blue${uniqueTable()}`;
  const key = `zzqq${Math.random().toString(36).slice(2, 8)}`;
  app.trackTable(orders);
  app.trackTable(invoices);

  async function runEditor(text) {
    await replaceEditor(page, text);
    await expect(page.locator("#editor-content")).toContainText(text.split("\n")[0]);
    await pressMod(page, "A");
    await page.locator("#run").click();
  }

  await runEditor(
    [
      `CREATE TABLE ${orders} (${key} STRING HASH KEY);`,
      `CREATE TABLE ${invoices} (${key} STRING HASH KEY);`,
      `ls ${key}`,
    ].join("\n"),
  );
  const card = page.locator(".describe").filter({ hasText: "related keys" });
  await expect(card.locator("[data-testid='intelligent-match']")).toContainText(`No exact match for "${key}"`);
  await expect(card.locator("[data-testid='intelligent-match']")).toContainText("showing related keys");
  await expect(card.locator(".describe-table-name", { hasText: orders })).toHaveCount(1);
  await expect(card.locator(".describe-table-name", { hasText: invoices })).toHaveCount(1);
  await expect(card).not.toContainText("similar names");
  await expect(card).not.toContainText("Hash Key");
});

async function expectCacheHint(card, testInfo, kind) {
  const hint = card.locator("[data-testid='cache-hint']");
  await expect(hint).toHaveCount(1);
  await expect(hint).toHaveAttribute("aria-label", /table list/);
  await hint.hover();
  const tip = hint.locator(".describe-cache-tip");
  await expect(tip).toBeVisible();
  await expect(tip).toHaveText(await hint.getAttribute("aria-label"));
  await card.screenshot({ path: playwrightArtifact(`ls-cache-${kind}-${testInfo.project.name}.png`) });
}

async function expectDescription(page, card, tableName) {
  await expect(card.locator(".describe-name")).toHaveText(tableName);
  await expect(card.locator(".describe-key[data-key='hash']")).toContainText("Hash Key");
  await expect(card.locator(".describe-key[data-key='range'] .describe-key-name")).toHaveText("n");
  await expect(card.locator(".describe-key[data-key='range'] .describe-key-type")).toHaveText("NUMBER");
  const create = card.locator(".describe-query .tok-keyword", { hasText: "CREATE" });
  await expect(create).toBeVisible();
  await expect(card.locator(".describe-query")).toContainText(`CREATE TABLE ${tableName}`);
  await expect(card.locator(".describe-query .tok-typeName", { hasText: "STRING" }).first()).toBeVisible();
  // A results refresh replaces these nodes. A one-shot getComputedStyle can
  // land on the detached span and read an empty color.
  await expect(create).toHaveCSS("color", await themeColor(page, "--tok-keyword"));
}

test("suggests catalog tables and keys in the editor", async ({ page, app }) => {
  const name = uniqueTable();
  app.trackTable(name);
  await replaceEditor(page, `CREATE TABLE ${name} (id STRING HASH KEY, sk NUMBER RANGE KEY);\n`);
  await page.locator("#run-file").click();
  await expect(page.locator('[data-testid="run-status-ok"]')).toBeVisible();

  await page.locator("#editor-content").click();
  await pressMod(page, "End");
  await page.keyboard.insertText(`SELECT * FROM ${name.slice(0, -1)}`);
  const options = page.locator("[data-testid='complete-option']");
  const tableOption = options.filter({ has: page.locator(".complete-name", { hasText: name }) });
  await expect(tableOption).toHaveCount(1);
  await expect(options).toHaveCount(1);
  await page.keyboard.press("Enter");
  await expect(page.locator("#editor-content")).toContainText(`SELECT * FROM ${name}`);
  await expect(options).toHaveCount(0);

  await page.keyboard.insertText(" WHERE ");
  await expect(options.locator(".complete-name")).toHaveText(["id", "sk"]);
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await expect(page.locator("#editor-content")).toContainText("WHERE sk");
  await expect(options).toHaveCount(0);

  await page.keyboard.insertText(" AND ");
  await options.filter({ has: page.locator(".complete-name", { hasText: /^id$/ }) }).click();
  await expect(page.locator("#editor-content")).toContainText("AND id");

  await page.keyboard.insertText(" OR ");
  await expect(options).toHaveCount(2);
  await page.keyboard.press("Escape");
  await expect(options).toHaveCount(0);
  await page.keyboard.insertText("i");
  await expect(options.locator(".complete-name")).toHaveText("id");
  await page.keyboard.press("Tab");
  await expect(page.locator("#editor-content")).toContainText("OR id");

  await page.keyboard.insertText(" AND ");
  await expect(options).toHaveCount(2);
  await pressMod(page, "Enter");
  await expect(page.locator('[data-testid="result-note"].error')).toBeVisible();
});

test("scrolls a failing statement into view", async ({ page }) => {
  const missing = `missing${uniqueTable()}`;
  const bad = `SELECT * FROM ${missing} WHERE id = 'a';`;
  const pad = Array.from({ length: 80 }, () => "-- keep the failing statement below the fold").join("\n");
  await replaceEditor(page, `${pad}\n${bad}`);
  await pressMod(page, "Home");
  // Document start scrolls on the next frame, so the old viewport is still current here.
  await expect.poll(() => statementInView(page, missing)).toBe(false);
  await page.locator("#run-file").click();
  await expect(page.locator('[data-testid="result-note"].error')).toContainText(missing);
  await expect.poll(() => statementInView(page, missing)).toBe(true);
});

function statementInView(page, text) {
  return page.locator("#editor .cm-scroller").evaluate((scroller, needle) => {
    const line = [...scroller.querySelectorAll(".cm-line")].find((node) => node.textContent.includes(needle));
    if (!line) return false;
    const view = scroller.getBoundingClientRect();
    const box = line.getBoundingClientRect();
    return box.bottom > view.top + 2 && box.top < view.bottom - 2;
  }, text);
}

function uniqueTable() {
  return `pw${Date.now().toString(36)}${Math.random().toString(36).slice(2, 8)}`;
}

async function writeWorkspaceFile(page, path, text) {
  const error = await page.evaluate(async ({ path, text }) => {
    const headers = { "Content-Type": "application/json" };
    const created = await fetch("/api/file", {
      method: "POST",
      headers,
      body: JSON.stringify({ path }),
    });
    if (!created.ok) return await created.text();
    const saved = await fetch("/api/file", {
      method: "PUT",
      headers,
      body: JSON.stringify({ path, text }),
    });
    return saved.ok ? "" : await saved.text();
  }, { path, text });
  if (error) throw new Error(error);
}

test("the endpoint chip shows DynamoDB Local's status and how to manage it", async ({ page }, testInfo) => {
  const chip = page.locator("#endpoint");
  // A server dqlrs started: runtime, data, and the commands for its port.
  await page.route("**/api/dynamo", (route) => route.fulfill({
    json: {
      local: true,
      host: "localhost",
      port: 8000,
      answering: true,
      server: {
        port: 8000,
        kind: "docker",
        status: "running",
        owner: "dqlrs",
        container: "dqlrs-dynamodb-local",
        data: "Docker volume (/work/demo/docker-compose.yml)",
        workspace: "/work/demo",
        started_at: 1,
        started: "2 hr ago",
      },
    },
  }));
  await page.reload();
  await expect(chip).toHaveAttribute("data-dynamo", "running");
  await chip.click();
  const facts = page.locator('[data-testid="dynamo-facts"]');
  await expect(facts).toContainText("RuntimeDocker (compose)");
  await expect(facts).toContainText("Started2 hr ago");
  await expect(facts).toContainText("Started bydqlrs dynamo");
  await expect(page.locator('[data-testid="dynamo-commands"] code')).toHaveText([
    "dqlrs dynamo stop 8000",
    "dqlrs dynamo logs 8000",
    "dqlrs dynamo clean 8000",
  ]);
  await page.screenshot({ path: playwrightArtifact(`endpoint-dynamo-running-${testInfo.project.name}.png`) });
  await page.keyboard.press("Escape");

  // Nothing answers: a red dot and how to start it.
  await page.unroute("**/api/dynamo");
  await page.route("**/api/dynamo", (route) => route.fulfill({
    json: { local: true, host: "localhost", port: 8000, answering: false, server: null },
  }));
  await page.reload();
  await expect(chip).toHaveAttribute("data-dynamo", "down");
  // No tooltip on the chip; the dot's meaning is in its accessible name.
  await expect(chip).not.toHaveAttribute("data-tip");
  await expect(chip).toHaveAttribute("aria-label", "localhost:8000, DynamoDB Local not answering");
  await chip.click();
  await expect(page.locator('[data-testid="dynamo-facts"]')).toHaveText("StatusNot answering");
  await expect(page.locator('[data-testid="dynamo-commands"] code')).toHaveText([
    "dqlrs dynamo start --port 8000",
    "dqlrs dynamo list",
  ]);
  await page.screenshot({ path: playwrightArtifact(`endpoint-dynamo-down-${testInfo.project.name}.png`) });
});

test("write results show their capacity, and a scan behind WHERE adds read units", async ({ page, app }, testInfo) => {
  const name = uniqueTable();
  app.trackTable(name);
  await replaceEditor(
    page,
    [
      `DROP TABLE IF EXISTS ${name};`,
      `CREATE TABLE ${name} (id STRING HASH KEY, score NUMBER);`,
      `INSERT INTO ${name} (id, score) VALUES ('a', 1), ('b', 2);`,
      `UPDATE ${name} SET score = 10 WHERE score = 1;`,
      `DELETE FROM ${name} KEYS IN 'b';`,
    ].join("\n"),
  );
  await pressMod(page, "A");
  await page.locator("#run").click();
  await expect(page.locator('[data-testid="result-note"].error')).toHaveCount(0);
  // A run of several statements lists each result in History.
  await openResultPane(page, "history");
  // DROP and CREATE use no units, so only the three writes have a pill. Each written row is
  // one write unit. The UPDATE also scans the table to find its row.
  const pills = page.locator('[data-testid="result-note-capacity"]');
  await expect(pills).toHaveText(["2 WCU", /^[\d.]+ RCU · 1 WCU$/, "1 WCU"]);
  await expect(pills.nth(1)).toHaveAttribute("data-tip", "Consumed capacity");
  // Each pill follows its line's text, which keeps its own label.
  const written = page
    .locator('[data-testid="result-note"]')
    .filter({ has: page.locator('[data-testid="result-note-capacity"]') });
  await expect(written.locator('[data-testid="result-note-label"]')).toHaveText([
    "2 rows inserted",
    "one row updated",
    "one row deleted",
  ]);
  // The pill sits on the same line as the text.
  const noteBox = await written.first().boundingBox();
  const pillBox = await pills.first().boundingBox();
  expect(pillBox.height).toBeLessThan(noteBox.height);
  expect(pillBox.y).toBeGreaterThanOrEqual(noteBox.y);
  expect(pillBox.y + pillBox.height).toBeLessThanOrEqual(noteBox.y + noteBox.height);
  // History pins the newest result at the top; scroll back so every write line shows.
  await page.locator("#result-body").evaluate((body) => body.scrollTo(0, 0));
  await expect(written.first()).toBeInViewport();
  await page.locator("#results").screenshot({
    path: playwrightArtifact(`write-result-capacity-${testInfo.project.name}.png`),
  });
});
