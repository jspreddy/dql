import { test, expect } from "../support/app.js";
import { playwrightArtifact } from "../support/artifacts.js";
import { openApp } from "../support/helpers.js";

// Attack 03 (rust-docs/security/attacks/03-token-and-cache-key-in-user-stores.md): dqlrs keeps
// only the MCP token's hash. A server started after the token was made checks it but cannot show
// it. "New config" in the MCP menu makes a new token and retires the old one.

const OLD_TOKEN = "a1".repeat(32);

const INITIALIZE = {
  jsonrpc: "2.0",
  id: 1,
  method: "initialize",
  params: { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "pw", version: "0" } },
};

async function mcpAnswers(app, request, token) {
  const response = await request.post(`${app.baseURL}/mcp`, {
    headers: { Authorization: `Bearer ${token}`, Accept: "application/json, text/event-stream" },
    data: INITIALIZE,
  });
  return response.status();
}

test.describe("a server that has only the token's hash", () => {
  test.use({ mcp: true, storedMcpToken: OLD_TOKEN });

  test("shows no config, keeps old agents working, and New config replaces the token", async ({ page, app, browser }, testInfo) => {
    await openApp(page, app);
    const agent = await browser.newContext();
    expect(await mcpAnswers(app, agent.request, OLD_TOKEN)).toBe(200);

    // The menu says why there is no config and offers a new one.
    await page.locator("#mcp-toggle").click();
    const menu = page.locator("#mcp-pop");
    await expect(menu).toBeVisible();
    await expect(page.locator("#mcp-pop-hidden")).toBeVisible();
    await expect(page.locator("#mcp-pop-hidden")).toContainText("only a hash");
    await expect(page.locator("#mcp-pop-config")).toBeHidden();
    await expect(page.locator("#mcp-copy")).toBeHidden();
    expect(await menu.textContent()).not.toContain(OLD_TOKEN);
    await menu.screenshot({ path: playwrightArtifact(`mcp-token-hidden-${testInfo.project.name}.png`) });

    // The agent's token cannot make a new config: /api/* takes only the browser session.
    const refused = await agent.request.post(`${app.baseURL}/api/mcp/token`, {
      headers: { Authorization: `Bearer ${OLD_TOKEN}`, "Content-Type": "application/json" },
      data: {},
    });
    expect(refused.status()).toBe(401);

    // New config asks first; Cancel keeps the old token.
    await page.locator("#mcp-new-token").click();
    const dialog = page.locator("dialog[open]");
    await expect(dialog).toContainText("lose access");
    await dialog.getByRole("button", { name: "Cancel" }).click();
    expect(await mcpAnswers(app, agent.request, OLD_TOKEN)).toBe(200);

    await page.locator("#mcp-toggle").click();
    await expect(menu).toBeVisible();
    await page.locator("#mcp-new-token").click();
    await page.locator("dialog[open]").getByRole("button", { name: "Make new config" }).click();
    await expect(page.locator("#mcp-pop-config")).toBeVisible();
    await expect(page.locator("#mcp-pop-hidden")).toBeHidden();
    const config = JSON.parse(await page.locator("#mcp-pop-config").textContent());
    const token = config.mcpServers.dqlrs.headers.Authorization.replace(/^Bearer /, "");
    expect(token).toMatch(/^[0-9a-f]{64}$/);
    expect(token).not.toBe(OLD_TOKEN);
    expect(await mcpAnswers(app, agent.request, OLD_TOKEN)).toBe(401);
    expect(await mcpAnswers(app, agent.request, token)).toBe(200);
    await menu.screenshot({ path: playwrightArtifact(`mcp-token-new-${testInfo.project.name}.png`) });
    await agent.close();
  });
});

test("a server that made its token shows the config", async ({ page, app }) => {
  await openApp(page, app);
  const info = await (await page.request.get(`${app.baseURL}/api/mcp`)).json();
  expect(info.config.cursor).toContain("Bearer ");
  await page.locator("#mcp-toggle").click();
  await expect(page.locator("#mcp-pop-config")).toBeVisible();
  await expect(page.locator("#mcp-pop-hidden")).toBeHidden();
  await expect(page.locator("#mcp-copy")).toBeVisible();
});
