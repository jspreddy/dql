import { test, expect } from "../support/app.js";
import { playwrightArtifact } from "../support/artifacts.js";
import { mcpToken, openApp, pressMod, replaceEditor } from "../support/helpers.js";

test.use({ mcp: true });

function uniqueName() {
  return `pw${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;
}

// The page sends MCP calls as a named agent would, keeping its session id.
async function mcpCall(page, token, session, message) {
  return page.evaluate(
    async ({ token, session, message }) => {
      const headers = { Authorization: `Bearer ${token}`, "Content-Type": "application/json" };
      if (session) headers["Mcp-Session-Id"] = session;
      const response = await fetch("/mcp", { method: "POST", headers, body: JSON.stringify(message) });
      return { session: response.headers.get("Mcp-Session-Id"), body: await response.json() };
    },
    { token, session, message },
  );
}

test("the AI page shows the MCP server, agents, requests, grants and each agent's timeline", async ({ page, app }, testInfo) => {
  await openApp(page, app);
  const source = uniqueName();
  app.trackTable(source);
  await replaceEditor(
    page,
    [
      `DROP TABLE IF EXISTS ${source};`,
      `CREATE TABLE ${source} (id STRING HASH KEY, email STRING);`,
      `INSERT INTO ${source} (id, email) VALUES ('1', 'ada@example.com');`,
    ].join("\n"),
  );
  await pressMod(page, "A");
  await page.locator("#run").click();
  await expect(page.locator("[data-testid='result-note']", { hasText: "one row inserted" })).toBeVisible();

  // The tab sits beside Query and Tables. Query stays as it was.
  const tabs = page.locator(".modes [role='tab']");
  await expect(tabs).toHaveText(["Query", "Tables", "AI"]);
  await page.locator("#mode-ai").click();
  await expect(page.locator("#mode-ai")).toHaveAttribute("aria-selected", "true");
  await expect(page.locator("#ai-view")).toBeVisible();
  await expect(page.locator("#side")).toBeHidden();
  await expect(page.locator("#ai-mcp-state")).toHaveText("On");
  await expect(page.locator("#ai-mcp-switch")).toBeChecked();
  await expect(page.locator("#ai-mcp-url")).toContainText("/mcp");
  await expect(page.locator("#ai-connections-body")).toContainText("No agents connected.");
  await expect(page.locator("#ai-chat-list")).toContainText("No agent has asked for access yet.");

  const token = await mcpToken(page, app);
  const init = await mcpCall(page, token, null, {
    jsonrpc: "2.0",
    id: 1,
    method: "initialize",
    params: {
      protocolVersion: "2025-06-18",
      capabilities: {},
      clientInfo: { name: "playwright-agent", version: "1.0" },
    },
  });
  expect(init.session).toBeTruthy();

  // A named agent shows up under Connections.
  const connections = page.getByTestId("ai-connections-table");
  await expect(connections).toContainText("playwright-agent 1.0");
  await expect(connections).toContainText("Connected");

  const query = `SCAN * FROM ${source}`;
  const answer = mcpCall(page, token, init.session, {
    jsonrpc: "2.0",
    id: 2,
    method: "tools/call",
    params: { name: "request_access", arguments: { query } },
  });

  // The request: a count on the tab, the agent marked, the request card, and the timeline.
  await expect(page.locator("#mode-ai-count")).toHaveText("1");
  await expect(page.locator("#mode-ai")).toHaveAttribute("aria-label", "AI, 1 access request");
  await expect(connections).toContainText("Access requested");
  await expect(page.locator("#ai-requests-body")).toContainText(query);
  const chatItem = page.getByTestId("ai-chat-item");
  await expect(chatItem).toHaveCount(1);
  await expect(chatItem).toContainText("playwright-agent 1.0");
  await expect(chatItem).toContainText("Waiting for you");
  const log = page.getByTestId("ai-chat-log");
  await expect(log.locator("[data-kind='request']")).toContainText("Asked for read access");
  await expect(log.locator("[data-kind='request']")).toContainText(query);
  await page.screenshot({ path: playwrightArtifact(`ai-page-request-${testInfo.project.name}.png`), fullPage: true });

  // Run and grant from the AI page.
  const requests = page.locator("#ai-requests-body");
  await requests.getByRole("button", { name: "Run" }).click();
  await expect(requests).toContainText("Recommend not granting");
  await expect(log.locator("[data-kind='ran']")).toContainText("You ran it: 1 row");
  await expect(log.locator("[data-kind='ran']")).toContainText("Recommend not granting");
  await requests.getByRole("button", { name: "Grant" }).click();
  const granted = await answer;
  expect(JSON.parse(granted.body.result.content[0].text).status).toBe("granted");
  await expect(requests).toContainText("No pending requests.");
  await expect(page.locator("#mode-ai-count")).toBeHidden();
  await expect(log.locator("[data-kind='granted']")).toContainText("You granted it");
  await expect(log.locator("[data-kind='granted']")).toContainText("mcp_r1");
  await expect(page.getByTestId("ai-grants-table")).toContainText("mcp_r1");
  await expect(chatItem).not.toContainText("Waiting for you");
  await page.locator("#ai-chats-title").locator("xpath=ancestor::section[1]").screenshot({
    path: playwrightArtifact(`ai-page-timeline-${testInfo.project.name}.png`),
  });

  // A revoke in a .dql run lands on the same agent's timeline.
  await page.locator("#mode-query").click();
  await expect(page.locator("#side")).toBeVisible();
  await replaceEditor(page, "REVOKE MCP READ ON TEMPTABLE mcp_r1;");
  await page.locator("#run").click();
  await expect(page.locator("[data-testid='result-note']", { hasText: "Revoked MCP read" })).toBeVisible();
  await page.locator("#mode-ai").click();
  await expect(log.locator("[data-kind='revoked']")).toContainText("Read access revoked");
  await expect(page.locator("#ai-grants-body")).toContainText("No grants yet.");
  await expect(log.locator("[data-testid='ai-chat-event']")).toHaveCount(4);
  await page.screenshot({ path: playwrightArtifact(`ai-page-${testInfo.project.name}.png`), fullPage: true });
});

test("the AI page's switch turns MCP off and on, and agent setup opens the MCP menu", async ({ page, app }) => {
  await openApp(page, app);
  await page.locator("#mode-ai").click();
  await expect(page.locator("#ai-mcp-state")).toHaveText("On");
  await page.locator("#ai-view .ai-switch").click();
  await expect(page.locator("#ai-mcp-state")).toHaveText("Off");
  await expect(page.locator("#mcp-toggle")).toHaveText("MCP off");
  await page.locator("#ai-view .ai-switch").click();
  await expect(page.locator("#ai-mcp-state")).toHaveText("On");
  await expect(page.locator("#mcp-toggle")).toHaveText("MCP on");
  await page.locator("#ai-mcp-setup").click();
  await expect(page.locator("#mcp-pop")).toBeVisible();
  await expect(page.locator("#mcp-pop-title")).toHaveText("MCP server");
});
