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

// Attack 04: an agent can use the person's AWS credentials without dqlrs. Against live AWS the
// server lists the ones it finds; the menu shows them where MCP is turned on. The test server
// uses DynamoDB Local, so the reply is given here.
test("the MCP menu names AWS credentials agents can use without dqlrs", async ({ page, app }, testInfo) => {
  await openApp(page, app);
  const real = await (await page.request.get(`${app.baseURL}/api/mcp`)).json();
  expect(real.exposure).toEqual([]);
  await page.locator("#mcp-toggle").click();
  await expect(page.locator("#mcp-pop-exposure")).toBeHidden();
  await page.keyboard.press("Escape");

  const hint = "Agents and other programs you run can use these AWS credentials directly, without dqlrs, its grants, or the MCP switch. Keep the keys in aws-vault and start dqlrs with `aws-vault exec`; see Credentials in the README.";
  await page.route("**/api/mcp", async (route) => {
    if (route.request().method() !== "GET") return route.continue();
    const response = await route.fetch();
    const body = await response.json();
    body.exposure = [
      { kind: "credentials_file", detail: "~/.aws/credentials holds AWS access keys." },
      { kind: "sso_cache", detail: "AWS SSO sessions are cached in ~/.aws/sso/cache." },
    ];
    body.exposure_hint = hint;
    await route.fulfill({ response, json: body });
  });
  await page.locator("#mcp-toggle").click();
  const box = page.locator("#mcp-pop-exposure");
  await expect(box).toBeVisible();
  await expect(box.locator("li")).toHaveText([
    "~/.aws/credentials holds AWS access keys.",
    "AWS SSO sessions are cached in ~/.aws/sso/cache.",
  ]);
  await expect(box).toContainText("without dqlrs");
  await page.locator("#mcp-pop").screenshot({ path: playwrightArtifact(`mcp-aws-exposure-${testInfo.project.name}.png`) });
});
