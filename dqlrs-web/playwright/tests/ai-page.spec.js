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
  await expect(log.locator("[data-kind='ran']")).toContainText("Ran, 1 row");
  // The sender sits above each bubble, outside it, on the bubble's side: once per bubble.
  const youRow = log.locator(".ai-msg.is-you").first();
  await expect(youRow.getByTestId("ai-msg-from")).toHaveText("You");
  await expect(youRow.locator(".ai-msg-card [data-testid='ai-msg-from']")).toHaveCount(0);
  const fromBox = await youRow.getByTestId("ai-msg-from").boundingBox();
  const bubbleBox = await youRow.locator(".ai-msg-card").boundingBox();
  expect(fromBox.y + fromBox.height).toBeLessThanOrEqual(bubbleBox.y + 1);
  expect(Math.abs(fromBox.x + fromBox.width - (bubbleBox.x + bubbleBox.width))).toBeLessThan(8);
  await expect(log.locator(".ai-msg.is-agent").first().getByTestId("ai-msg-from")).toHaveText("M1");
  // Each chat event that belongs to a request starts with that request's id.
  await expect(log.locator("[data-kind='ran'] .ai-msg-part-head > *").first()).toHaveText("r1");
  await expect(log.locator("[data-kind='ran']")).toContainText("Recommend not granting");
  await decide.getByRole("button", { name: "Grant" }).click();
  const granted = await answer;
  expect(JSON.parse(granted.body.result.content[0].text).status).toBe("granted");
  await expect(decide).toBeHidden();
  await expect(page.locator("#mode-ai-count")).toBeHidden();
  await expect(log.locator("[data-kind='granted']")).toContainText("Granted as mcp_r1");
  // The result Run showed sits behind a small button on the grant, closed at first.
  const ranPart = log.locator("[data-kind='ran']");
  const resultButton = ranPart.getByTestId("ai-result-toggle");
  await expect(resultButton).toHaveAttribute("aria-expanded", "false");
  await expect(resultButton).toHaveText("1 row");
  await expect(ranPart.getByTestId("ai-tl-result")).toHaveCount(0);
  await resultButton.click();
  await expect(ranPart.getByTestId("ai-tl-result")).toContainText("ada@example.com");
  // The check sits below the rows, as plain colored text inside the bubble.
  const check = ranPart.getByTestId("note-card");
  const rowsBox = await ranPart.getByTestId("ai-tl-result").boundingBox();
  const checkBox = await check.boundingBox();
  expect(checkBox.y).toBeGreaterThan(rowsBox.y + rowsBox.height - 1);
  await expect(check).toHaveCSS("border-top-width", "0px");
  await expect(check).toHaveCSS("background-color", "rgba(0, 0, 0, 0)");
  await expect(resultButton).toHaveAttribute("aria-expanded", "true");
  await expect(resultButton).toHaveText("1 row");
  await page.screenshot({ path: playwrightArtifact(`ai-page-chat-result-${testInfo.project.name}.png`) });
  await resultButton.click();
  await expect(ranPart.getByTestId("ai-tl-result")).toHaveCount(0);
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
  await expect(log.locator("[data-kind='revoked']")).toContainText("Revoked mcp_r1");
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

  const kit = agentKit(page, await mcpToken(page, app));
  const connect = kit.connect;
  const ask = kit.ask;
  const status = kit.status;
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
  await expect(log.locator("[data-kind='denied']")).toContainText("Denied");
  await expect(decide).toBeHidden();
  await log.locator("[data-kind='ran']").last().getByTestId("ai-result-toggle").click();
  await expect(log.locator("[data-kind='ran']").last().getByTestId("grant-row-count")).toHaveText(
    "Result Count: 2 · not shared with the agent",
  );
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
  await expect(log.locator("[data-kind='revoked']")).toContainText("Revoked mcp_r1");
  await expect(events).toHaveCount(7);
  await expect(page.getByTestId("ai-grants-list")).not.toContainText("mcp_r1");
  await shot("6-cursor-history");

  // 7. Scrolled back through the history, the pane stays put across refreshes. Something new
  // waits while the pane is in use, then moves it to the latest once it's left alone for 2s.
  const scrollTop = () => log.evaluate((node) => node.scrollTop);
  const atFoot = () => log.evaluate((node) => node.scrollHeight - node.scrollTop - node.clientHeight < 4);
  await log.hover();
  await page.mouse.wheel(0, -5000);
  await expect.poll(scrollTop).toBe(0);
  await page.waitForTimeout(3500);
  expect(await scrollTop()).toBe(0);
  // Keep using the pane (a click every 300ms) while Cursor asks again.
  await log.evaluate((node) => {
    const touch = () => node.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
    touch();
    window.__aiBusy = setInterval(touch, 300);
  });
  const r5 = ask(cursor, `SCAN id FROM ${orders}`);
  await expect(events).toHaveCount(8);
  for (let i = 0; i < 4; i += 1) {
    await page.waitForTimeout(600);
    expect(await scrollTop()).toBe(0);
  }
  await page.evaluate(() => clearInterval(window.__aiBusy));
  const stopped = Date.now();
  await expect.poll(atFoot, { timeout: 6000 }).toBe(true);
  expect(Date.now() - stopped).toBeGreaterThan(1500);
  await shot("7-new-request-after-idle");
  await request("r5").getByRole("button", { name: "Deny" }).click();
  expect(await status(r5)).toBe("denied");
});

// Two named agents and their requests, as the over-time tests drive them.
function agentKit(page, token) {
  let id = 100;
  return {
    async connect(name, version) {
      const init = await mcpCall(page, token, null, {
        jsonrpc: "2.0",
        id: 1,
        method: "initialize",
        params: { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name, version } },
      });
      return init.session;
    },
    ask(session, query) {
      id += 1;
      return mcpCall(page, token, session, {
        jsonrpc: "2.0",
        id,
        method: "tools/call",
        params: { name: "request_access", arguments: { query } },
      });
    },
    async status(answer) {
      return JSON.parse((await answer).body.result.content[0].text).status;
    },
  };
}

test("the AI page's timeline and grants views: request cards to decide in place, grants to inspect", async ({ page, app }, testInfo) => {
  test.slow();
  const shot = (name) =>
    page.screenshot({ path: playwrightArtifact(`ai-page-timeline-${name}-${testInfo.project.name}.png`) });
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

  const kit = agentKit(page, await mcpToken(page, app));
  const agent = (name) => page.getByTestId("ai-chat-item").filter({ hasText: name });
  const card = (rid) => page.locator(`[data-testid='ai-tl-card'][data-request='${rid}']`);
  const toggle = page.getByTestId("ai-view-toggle");

  // Chat is the default. The switch sits in the center pane's title bar.
  const cursor = await kit.connect("cursor", "2.1");
  await expect(agent("cursor 2.1")).toBeVisible();
  await expect(toggle.getByRole("radio", { name: "Chat" })).toHaveAttribute("aria-checked", "true");
  await toggle.getByRole("radio", { name: "Timeline" }).click();
  await expect(toggle.getByRole("radio", { name: "Timeline" })).toHaveAttribute("aria-checked", "true");
  await expect(page.getByTestId("ai-chat-log")).toHaveClass(/is-timeline/);

  // 1. A request arrives as a full-width card, waiting, with Run and Deny inside it.
  const r1 = kit.ask(cursor, `SCAN * FROM ${orders}`);
  await expect(card("r1")).toHaveAttribute("data-status", "waiting");
  await expect(card("r1")).toContainText("Waiting for you");
  await expect(page.locator("#ai-chat-decide")).toBeHidden();
  const log = await page.getByTestId("ai-chat-log").boundingBox();
  const box = await card("r1").locator(".ai-tl-card").boundingBox();
  expect(box.width).toBeGreaterThan(log.width * 0.85);
  await shot("1-waiting");

  // 2. Run inside the card shows the rows and the check, then Grant.
  await card("r1").getByRole("button", { name: "Run" }).click();
  await expect(card("r1")).toContainText("No sensitive");
  await expect(card("r1").locator(".grant-request")).toContainText("shipped");
  await shot("2-ran");
  // Watch every frame from the click on: the rows must never leave the card.
  await page.evaluate(() => {
    window.__rowsGone = 0;
    const check = () => {
      const card = document.querySelector("[data-testid='ai-tl-card'][data-request='r1']");
      if (!card || !card.textContent.includes("shipped")) window.__rowsGone += 1;
      if (!window.__rowsStop) requestAnimationFrame(check);
    };
    requestAnimationFrame(check);
  });
  await card("r1").getByRole("button", { name: "Grant" }).click();
  expect(await kit.status(r1)).toBe("granted");
  await expect(card("r1")).toHaveAttribute("data-status", "granted");
  await expect(card("r1").locator(".ai-tl-step")).toHaveCount(2);
  await page.waitForTimeout(1000);
  expect(await page.evaluate(() => { window.__rowsStop = true; return window.__rowsGone; })).toBe(0);
  // The result stays in the card after the decision, with a short trail of what happened.
  await expect(card("r1").getByTestId("ai-tl-result")).toContainText("shipped");
  await expect(card("r1")).toContainText("No sensitive");
  await expect(card("r1").locator(".ai-tl-step")).toHaveCount(2);
  await expect(card("r1").locator(".ai-tl-trail")).toContainText("Ran, 3 rows");
  await expect(card("r1").locator(".ai-tl-trail")).toContainText("Granted as mcp_r1");
  await expect(card("r1")).not.toContainText("You ");
  // The request id sits in the card's dot on the timeline, and the dot holds it.
  const tlDot = card("r1").locator(".ai-tl-dot");
  await expect(tlDot).toHaveText("r1");
  await expect(card("r1").locator(".ai-tl-who").getByTestId("ai-request-id")).toHaveCount(0);
  const dotBox = await tlDot.boundingBox();
  expect(dotBox.height).toBeGreaterThanOrEqual(28);
  expect(await tlDot.evaluate((node) => node.scrollWidth <= node.clientWidth)).toBe(true);
  // In a card the check is plain colored text below the rows, not a box of its own.
  const tlCheck = card("r1").getByTestId("note-card");
  const tlRows = await card("r1").getByTestId("ai-tl-result").boundingBox();
  expect((await tlCheck.boundingBox()).y).toBeGreaterThan(tlRows.y + tlRows.height - 1);
  await expect(tlCheck).toHaveCSS("border-top-width", "0px");

  // 3. A second request with emails is flagged and denied; it sits above the first.
  const r2 = kit.ask(cursor, `SCAN * FROM ${people}`);
  await expect(card("r2")).toHaveAttribute("data-status", "waiting");
  await card("r2").getByRole("button", { name: "Run" }).click();
  await expect(card("r2")).toContainText("Recommend not granting");
  await card("r2").getByRole("button", { name: "Deny" }).click();
  expect(await kit.status(r2)).toBe("denied");
  await expect(card("r2")).toHaveAttribute("data-status", "denied");
  await expect(card("r2").getByTestId("ai-tl-result")).toContainText("ada@example.com");
  await expect(card("r2").getByTestId("grant-row-count")).toHaveText("Result Count: 2 · not shared with the agent");
  await expect(card("r2")).toContainText("Recommend not granting");
  await expect(page.getByTestId("ai-tl-card").first()).toHaveAttribute("data-request", "r2");

  // 4. Revoke the first grant from a .dql run: its card turns red and lists the revoke.
  await page.locator("#mode-query").click();
  await replaceEditor(page, "REVOKE MCP READ ON TEMPTABLE mcp_r1;");
  await page.locator("#run").click();
  await expect(page.locator("[data-testid='result-note']", { hasText: "Revoked MCP read" })).toBeVisible();
  await page.locator("#mode-ai").click();
  await agent("cursor 2.1").click();
  await expect(card("r1")).toHaveAttribute("data-status", "revoked");
  await expect(card("r1").locator(".ai-tl-step[data-kind='revoked']")).toContainText("Revoked");
  await expect(card("r1").getByTestId("ai-tl-result")).toContainText("shipped");
  await shot("3-cursor-history");

  // 5. Claude Code asks for two things at once: both cards wait at the top of its timeline.
  const claude = await kit.connect("claude-code", "1.0");
  const r3 = kit.ask(claude, `SCAN id, status FROM ${orders}`);
  await expect(agent("claude-code 1.0")).toHaveAttribute("aria-label", /waiting for you/);
  const r4 = kit.ask(claude, `SCAN email FROM ${people}`);
  await agent("claude-code 1.0").click();
  await expect(card("r3")).toHaveAttribute("data-status", "waiting");
  await expect(card("r4")).toHaveAttribute("data-status", "waiting");
  await card("r4").getByRole("button", { name: "Run" }).click();
  await expect(card("r4")).toContainText("Recommend not granting");
  await shot("4-two-waiting");
  await card("r4").getByRole("button", { name: "Deny" }).click();
  expect(await kit.status(r4)).toBe("denied");
  await card("r3").getByRole("button", { name: "Run" }).click();
  await card("r3").getByRole("button", { name: "Grant" }).click();
  expect(await kit.status(r3)).toBe("granted");
  await expect(page.locator("#mode-ai-count")).toBeHidden();
  await shot("5-claude-decided");

  // 6. Grants: Claude Code's live grant, with its query and columns; Inspect data reads its rows.
  await toggle.getByRole("radio", { name: "Grants" }).click();
  const grant = page.locator("[data-testid='ai-grant-card'][data-table='mcp_r3']");
  await expect(grant).toBeVisible();
  await expect(page.getByTestId("ai-grant-card")).toHaveCount(1);
  await expect(grant).toContainText("3 rows");
  await expect(grant).toContainText(`SCAN id, status FROM ${orders}`);
  await expect(grant).toContainText("status");
  await shot("6-grants");
  await grant.getByRole("button", { name: "Inspect data" }).click();
  const data = grant.getByTestId("ai-grant-data");
  await expect(data).toContainText("shipped");
  await expect(data.locator("tbody tr")).toHaveCount(3);
  await expect(data.getByTestId("grant-row-count")).toHaveText("Result Count: 3");
  await expect(grant.getByRole("button", { name: "Hide data" })).toHaveAttribute("aria-expanded", "true");
  await shot("7-grant-data");
  // Cursor's only grant was revoked, so it has none left.
  await agent("cursor 2.1").click();
  await expect(page.getByTestId("ai-grant-card")).toHaveCount(0);
  await expect(page.getByTestId("ai-chat-log")).toContainText("This agent has no live grants");

  // The view is kept for the next visit; Chat brings the chat back.
  await page.reload();
  await page.locator("#mode-ai").click();
  await expect(page.getByTestId("ai-view-toggle").getByRole("radio", { name: "Grants" })).toHaveAttribute(
    "aria-checked",
    "true",
  );
  // After a reload the page has nothing in memory: each decided card reads its saved result.
  await page.getByTestId("ai-view-toggle").getByRole("radio", { name: "Timeline" }).click();
  await agent("cursor 2.1").click();
  await expect(card("r2").getByTestId("ai-tl-result")).toContainText("grace@example.com");
  await expect(card("r1").getByTestId("ai-tl-result")).toContainText("shipped");
  await expect(card("r1")).toHaveAttribute("data-status", "revoked");
  await page.getByTestId("ai-view-toggle").getByRole("radio", { name: "Chat" }).click();
  await expect(page.getByTestId("ai-chat-log")).not.toHaveClass(/is-timeline/);
  await expect(page.getByTestId("ai-chat-log").locator("[data-testid='ai-chat-event']").first()).toBeVisible();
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

test("a restart puts a bar in the chat and timeline, and earlier grants end", async ({ page, app }, testInfo) => {
  test.slow();
  const shot = (name) => page.screenshot({ path: playwrightArtifact(`ai-page-restart-${name}-${testInfo.project.name}.png`) });
  await openApp(page, app);
  const orders = uniqueName();
  app.trackTable(orders);
  await replaceEditor(
    page,
    [
      `DROP TABLE IF EXISTS ${orders};`,
      `CREATE TABLE ${orders} (id STRING HASH KEY, status STRING);`,
      `INSERT INTO ${orders} (id, status) VALUES ('1', 'open'), ('2', 'shipped');`,
    ].join("\n"),
  );
  await pressMod(page, "A");
  await page.locator("#run").click();
  await expect(page.locator("[data-testid='result-note']", { hasText: "rows inserted" }).last()).toBeVisible();
  await page.locator("#mode-ai").click();

  // Before the restart: Cursor asks, and the request is run and granted.
  // The token is shown only when dqlrs makes it; after the restart the same one still works.
  const token = await mcpToken(page, app);
  const kit = agentKit(page, token);
  const cursor = await kit.connect("cursor", "2.1");
  const r1 = kit.ask(cursor, `SCAN * FROM ${orders}`);
  const decide = page.locator("#ai-chat-decide");
  await decide.getByRole("button", { name: "Run" }).click();
  await expect(decide).toContainText("No sensitive");
  await decide.getByRole("button", { name: "Grant" }).click();
  expect(await kit.status(r1)).toBe("granted");
  const log = page.getByTestId("ai-chat-log");
  await expect(log.locator("[data-kind='granted']")).toContainText("Granted as mcp_r1");
  await expect(log.getByTestId("ai-restart")).toHaveCount(0);

  // Restart dqlrs web; the timeline comes back from the encrypted cache.
  await app.restart();
  await page.goto(app.baseURL);
  await page.locator("#mode-ai").click();
  await page.getByTestId("ai-chat-item").filter({ hasText: "cursor 2.1" }).click();

  // Chat: a bar after the grant says dqlrs restarted and earlier grants are gone.
  const bar = log.getByTestId("ai-restart");
  await expect(bar).toHaveCount(1);
  await expect(bar).toContainText("dqlrs restarted");
  await expect(bar).toContainText("grants made before this no longer exist");
  const grantedBox = await log.locator("[data-kind='granted']").boundingBox();
  expect((await bar.boundingBox()).y).toBeGreaterThan(grantedBox.y);
  await expect(page.locator("#ai-grants-body")).toContainText("No grants.");
  await shot("1-chat");

  // Timeline: the same bar above the request, which now reads ended, not granted.
  await page.getByTestId("ai-view-toggle").getByRole("radio", { name: "Timeline" }).click();
  const card = page.locator("[data-testid='ai-tl-card'][data-request='r1']");
  await expect(card).toHaveAttribute("data-status", "ended");
  await expect(card.locator(".ai-pill")).toHaveText("Ended by restart");
  const tlBar = log.getByTestId("ai-restart");
  await expect(tlBar).toHaveCount(1);
  expect((await tlBar.boundingBox()).y).toBeLessThan((await card.boundingBox()).y);
  await shot("2-timeline");

  // The bar is stored with the agent's next event, once, and stays in place.
  await page.getByTestId("ai-view-toggle").getByRole("radio", { name: "Chat" }).click();
  const again = agentKit(page, token);
  const cursorAgain = await again.connect("cursor", "2.1");
  again.ask(cursorAgain, `SCAN id FROM ${orders}`);
  await expect(log.locator("[data-kind='request']")).toHaveCount(2);
  await expect(log.getByTestId("ai-restart")).toHaveCount(1);
  const barY = (await log.getByTestId("ai-restart").boundingBox()).y;
  expect(barY).toBeLessThan((await log.locator("[data-kind='request']").last().boundingBox()).y);
  await decide.getByRole("button", { name: "Deny" }).click();
});
