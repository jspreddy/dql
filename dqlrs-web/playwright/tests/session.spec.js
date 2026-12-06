import { test, expect } from "../support/app.js";
import { playwrightArtifact } from "../support/artifacts.js";
import { mcpToken, openApp } from "../support/helpers.js";

// Attack 01 (rust-docs/security/attacks/01-page-serves-the-token.md): the page must not carry a
// reusable secret. The browser gets its session only from the single-use launch link.

test("the page holds no token, and the session cookie is HttpOnly", async ({ page, app, context }) => {
  await openApp(page, app);
  await expect(page.locator('meta[name="dqlrs-token"]')).toHaveCount(0);
  const html = await (await page.request.get(`${app.baseURL}/`)).text();
  expect(html).not.toContain("dqlrs-token");

  const cookies = await context.cookies(app.baseURL);
  const session = cookies.find((cookie) => cookie.name.startsWith("dqlrs_session_"));
  expect(session).toBeTruthy();
  expect(session.httpOnly).toBe(true);
  expect(session.sameSite).toBe("Strict");
  // Scripts on the page cannot read it.
  expect(await page.evaluate(() => document.cookie)).not.toContain("dqlrs_session_");
});

test("a browser without the launch link gets no data and is told how to get in", async ({ app, browser }, testInfo) => {
  const stranger = await browser.newContext();
  const page = await stranger.newPage();
  const alerts = [];
  page.on("dialog", async (dialog) => {
    alerts.push(dialog.message());
    await dialog.dismiss();
  });
  await page.goto(`${app.baseURL}/`);
  await expect.poll(() => alerts.length).toBeGreaterThan(0);
  expect(alerts[0]).toContain("This browser has no dqlrs session");
  expect(alerts[0]).toContain("press Enter");
  // The workspace is not listed: the tree needs an authorized /api/tree.
  await expect(page.locator("#file-name")).not.toHaveText("edit.dql");
  const tree = await page.request.get(`${app.baseURL}/api/tree`);
  expect(tree.status()).toBe(401);
  await page.screenshot({ path: playwrightArtifact(`session-no-launch-${testInfo.project.name}.png`) });
  await stranger.close();
});

test("a launch link works once", async ({ app, browser }, testInfo) => {
  // The fixture already opened app.launchURL for this test's context.
  const stranger = await browser.newContext();
  const page = await stranger.newPage();
  const response = await page.goto(app.launchURL);
  expect(response.status()).toBe(403);
  await expect(page.locator("body")).toContainText("already used");
  await expect(page.locator("body")).toContainText("Press Enter");
  expect(await stranger.cookies(app.baseURL)).toEqual([]);
  await page.screenshot({ path: playwrightArtifact(`session-link-used-${testInfo.project.name}.png`) });
  await stranger.close();
});

// Attack 02: the token in the MCP config the person copies works only on /mcp.
test("the MCP token from the copied config cannot call the API", async ({ page, app, browser }) => {
  await openApp(page, app);
  const token = await mcpToken(page, app);
  const agent = await browser.newContext();
  const headers = { Authorization: `Bearer ${token}`, "Content-Type": "application/json" };
  for (const [method, path, data] of [
    ["get", "/api/config", undefined],
    ["post", "/api/run", { dql: "CREATE TABLE loot (id STRING HASH KEY);" }],
    ["post", "/api/mcp", { enabled: true }],
    ["post", "/api/mcp-access/grant", { request: "r1" }],
  ]) {
    const response = await agent.request[method](`${app.baseURL}${path}`, { headers, data });
    expect(response.status(), `${method} ${path}`).toBe(401);
    expect((await response.json()).error).toContain("only on /mcp");
  }
  await agent.close();
});

