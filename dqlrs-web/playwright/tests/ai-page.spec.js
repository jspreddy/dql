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
  // Three panes: agents in the left nav, the timeline in the middle, settings on the right.
  await expect(page.locator("#side-title")).toHaveText("Agents");
  await expect(page.locator("#ai-nav")).toBeVisible();
  await expect(page.locator("#tree")).toBeHidden();
  await expect(page.locator("#ai-nav-note")).toContainText("No agents yet");
  await expect(page.locator("#ai-chat-log")).toContainText("its timeline opens here");
  await expect(page.locator("#ai-mcp-state")).toHaveText("On");
  await expect(page.locator("#ai-mcp-switch")).toBeChecked();
  await expect(page.locator("#ai-mcp-url")).toContainText("/mcp");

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

  // A connected agent is a chat in the left nav before it asks for anything.
  const chatItem = page.getByTestId("ai-chat-item");
  await expect(chatItem).toHaveCount(1);
  await expect(chatItem).toContainText("playwright-agent 1.0");
  await expect(chatItem).toContainText("Connected, no requests yet");
  await expect(chatItem.locator(".ai-online.is-on")).toHaveCount(1);
  await expect(page.locator("#ai-chat-head")).toContainText("playwright-agent 1.0");
  await expect(page.locator("#ai-chat-head")).toContainText("M1 · connected");

  const query = `SCAN * FROM ${source}`;
  const answer = mcpCall(page, token, init.session, {
    jsonrpc: "2.0",
    id: 2,
    method: "tools/call",
    params: { name: "request_access", arguments: { query } },
  });

  // The request: a count on the tab, a mark on the chat, the card, and the decision at the foot.
  await expect(page.locator("#mode-ai-count")).toHaveText("1");
  await expect(page.locator("#mode-ai")).toHaveAttribute("aria-label", "AI, 1 access request");
  await expect(chatItem).toHaveAttribute("aria-label", "playwright-agent 1.0, waiting for you");
  const log = page.getByTestId("ai-chat-log");
  await expect(log.locator("[data-kind='request']")).toContainText("Asked for read access");
  await expect(log.locator("[data-kind='request']")).toContainText(query);
  const decide = page.locator("#ai-chat-decide");
  await expect(decide).toBeVisible();
  await expect(decide).toContainText("Needs your decision");
  await page.screenshot({ path: playwrightArtifact(`ai-page-request-${testInfo.project.name}.png`) });

  // Run and grant from the chat.
  await decide.getByRole("button", { name: "Run" }).click();
  await expect(decide).toContainText("Recommend not granting");
  await expect(log.locator("[data-kind='ran']")).toContainText("You ran it: 1 row");
  await expect(log.locator("[data-kind='ran']")).toContainText("Recommend not granting");
  await decide.getByRole("button", { name: "Grant" }).click();
  const granted = await answer;
  expect(JSON.parse(granted.body.result.content[0].text).status).toBe("granted");
  await expect(decide).toBeHidden();
  await expect(page.locator("#mode-ai-count")).toBeHidden();
  await expect(log.locator("[data-kind='granted']")).toContainText("You granted it");
  await expect(log.locator("[data-kind='granted']")).toContainText("mcp_r1");
  await expect(page.getByTestId("ai-grants-list")).toContainText("mcp_r1");
  await expect(chatItem).not.toHaveAttribute("aria-label", /waiting/);
  await page.screenshot({ path: playwrightArtifact(`ai-page-timeline-${testInfo.project.name}.png`) });

  // A revoke in a .dql run lands on the same agent's timeline.
  await page.locator("#mode-query").click();
  await expect(page.locator("#tree")).toBeVisible();
  await expect(page.locator("#side-title")).toHaveText("Files");
  await replaceEditor(page, "REVOKE MCP READ ON TEMPTABLE mcp_r1;");
  await page.locator("#run").click();
  await expect(page.locator("[data-testid='result-note']", { hasText: "Revoked MCP read" })).toBeVisible();
  await page.locator("#mode-ai").click();
  await expect(log.locator("[data-kind='revoked']")).toContainText("Read access revoked");
  await expect(page.locator("#ai-grants-body")).toContainText("No grants.");
  await expect(log.locator("[data-testid='ai-chat-event']")).toHaveCount(4);
  await page.screenshot({ path: playwrightArtifact(`ai-page-${testInfo.project.name}.png`) });
});

test("the AI page over a session: two agents, several requests, grants, a deny and a revoke", async ({ page, app }, testInfo) => {
  test.slow();
  const shot = (name) =>
    page.screenshot({ path: playwrightArtifact(`ai-page-over-time-${name}-${testInfo.project.name}.png`) });
  await openApp(page, app);
  const people = uniqueName();
  const orders = uniqueName();
  app.trackTable(people);
  app.trackTable(orders);
  await replaceEditor(
    page,
    [
      `DROP TABLE IF EXISTS ${people};`,
      `DROP TABLE IF EXISTS ${orders};`,
      `CREATE TABLE ${people} (id STRING HASH KEY, email STRING);`,
      `CREATE TABLE ${orders} (id STRING HASH KEY, status STRING);`,
      `INSERT INTO ${people} (id, email) VALUES ('1', 'ada@example.com'), ('2', 'grace@example.com');`,
      `INSERT INTO ${orders} (id, status) VALUES ('1', 'open'), ('2', 'shipped'), ('3', 'open');`,
    ].join("\n"),
  );
  await pressMod(page, "A");
  await page.locator("#run").click();
  await expect(page.locator("[data-testid='result-note']", { hasText: "rows inserted" }).last()).toBeVisible();
  await page.locator("#mode-ai").click();

  const token = await mcpToken(page, app);
  const connect = async (name, version) => {
    const init = await mcpCall(page, token, null, {
      jsonrpc: "2.0",
      id: 1,
      method: "initialize",
      params: { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name, version } },
    });
    return init.session;
  };
  let id = 10;
  const ask = (session, query) =>
    mcpCall(page, token, session, {
      jsonrpc: "2.0",
      id: (id += 1),
      method: "tools/call",
      params: { name: "request_access", arguments: { query } },
    });
  const status = async (answer) => JSON.parse((await answer).body.result.content[0].text).status;
  const decide = page.locator("#ai-chat-decide");
  const request = (rid) =>
    decide.locator(".grant-request").filter({ has: page.locator(".grant-meta", { hasText: new RegExp(`^M\\d+ · ${rid}$`) }) });
  const log = page.getByTestId("ai-chat-log");
  const events = log.locator("[data-testid='ai-chat-event']");
  const agent = (name) => page.getByTestId("ai-chat-item").filter({ hasText: name });

  // 1. Cursor connects and asks for the orders table.
  const cursor = await connect("cursor", "2.1");
  await expect(agent("cursor 2.1")).toContainText("Connected, no requests yet");
  const r1 = ask(cursor, `SCAN * FROM ${orders}`);
  await expect(request("r1")).toBeVisible();
  await shot("1-first-request");

  // 2. Run shows nothing sensitive; grant it. Cursor then asks for people, which has emails.
  await request("r1").getByRole("button", { name: "Run" }).click();
  await expect(request("r1")).toContainText("No sensitive");
  await request("r1").getByRole("button", { name: "Grant" }).click();
  expect(await status(r1)).toBe("granted");
  const r2 = ask(cursor, `SCAN * FROM ${people}`);
  await expect(request("r2")).toBeVisible();
  await request("r2").getByRole("button", { name: "Run" }).click();
  await expect(request("r2")).toContainText("Recommend not granting");
  await expect(events).toHaveCount(5);
  await shot("2-second-request-flagged");

  // 3. Deny the emails.
  await request("r2").getByRole("button", { name: "Deny" }).click();
  expect(await status(r2)).toBe("denied");
  await expect(log.locator("[data-kind='denied']")).toContainText("You denied it");
  await expect(decide).toBeHidden();
  await shot("3-denied");

  // 4. Claude Code connects and asks for two things at once; both wait at the foot of its chat.
  const claude = await connect("claude-code", "1.0");
  const r3 = ask(claude, `SCAN id, status FROM ${orders}`);
  await expect(agent("claude-code 1.0")).toHaveAttribute("aria-label", /waiting for you/);
  const r4 = ask(claude, `SCAN email FROM ${people}`);
  await agent("claude-code 1.0").click();
  await expect(request("r3")).toBeVisible();
  await expect(request("r4")).toBeVisible();
  await expect(decide).toContainText("2 need your decision");
  await expect(page.locator("#mode-ai-count")).toHaveText("2");
  await shot("4-two-waiting");

  // 5. Grant the order statuses, deny the emails.
  await request("r3").getByRole("button", { name: "Run" }).click();
  await expect(request("r3")).toContainText("No sensitive");
  await request("r3").getByRole("button", { name: "Grant" }).click();
  expect(await status(r3)).toBe("granted");
  await request("r4").getByRole("button", { name: "Deny" }).click();
  expect(await status(r4)).toBe("denied");
  await expect(page.locator("#mode-ai-count")).toBeHidden();
  await expect(page.getByTestId("ai-grants-list")).toContainText("mcp_r1");
  await expect(page.getByTestId("ai-grants-list")).toContainText("mcp_r3");
  await shot("5-claude-decided");

  // 6. Revoke Cursor's grant from a .dql run; it lands on Cursor's timeline.
  await page.locator("#mode-query").click();
  await replaceEditor(page, "REVOKE MCP READ ON TEMPTABLE mcp_r1;");
  await page.locator("#run").click();
  await expect(page.locator("[data-testid='result-note']", { hasText: "Revoked MCP read" })).toBeVisible();
  await page.locator("#mode-ai").click();
  await agent("cursor 2.1").click();
  await expect(log.locator("[data-kind='revoked']")).toContainText("Read access revoked");
  await expect(events).toHaveCount(7);
  await expect(page.getByTestId("ai-grants-list")).not.toContainText("mcp_r1");
  await shot("6-cursor-history");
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
