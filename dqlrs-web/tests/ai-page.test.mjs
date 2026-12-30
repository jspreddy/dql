import { describe, expect, it } from "vitest";
import {
  agentGrants,
  agentItems,
  chatGroups,
  ranResults,
  scrollPlan,
  agentRows,
  chatKey,
  describeEvent,
  eventTime,
  relativeTime,
  requestThreads,
  stepLabel,
  threadStatus,
  waitingLabels,
} from "../static/ai-page.js";

describe("relativeTime", () => {
  const now = Date.UTC(2026, 11, 29, 12, 0, 0);
  it("says how long ago, coarsely", () => {
    expect(relativeTime(now - 2_000, now)).toBe("just now");
    expect(relativeTime(now - 40_000, now)).toBe("40 s ago");
    expect(relativeTime(now - 5 * 60_000, now)).toBe("5 min ago");
    expect(relativeTime(now - 3 * 3_600_000, now)).toBe("3 h ago");
  });
  it("is empty without a time", () => {
    expect(relativeTime(0, now)).toBe("");
    expect(relativeTime(undefined, now)).toBe("");
  });
});

describe("agentRows", () => {
  it("keeps MCP agents only, oldest connection first", () => {
    const rows = agentRows([
      { kind: "mcp", label: "M2", connected_at: 20 },
      { kind: "web", label: "W1", connected_at: 5 },
      { kind: "mcp", label: "M1", connected_at: 10 },
    ]);
    expect(rows.map((row) => row.label)).toEqual(["M1", "M2"]);
    expect(agentRows(null)).toEqual([]);
  });
});

describe("waitingLabels", () => {
  it("names agents with a request that isn't done", () => {
    const waiting = waitingLabels([
      { label: "M1", status: "open" },
      { label: "M2", status: "done" },
      { status: "ran" },
    ]);
    expect([...waiting].sort()).toEqual(["M", "M1"]);
  });
});

describe("describeEvent", () => {
  it("puts the agent's ask on its side and the person's decisions on theirs", () => {
    expect(describeEvent({ kind: "request" })).toMatchObject({ side: "agent", title: "Asked for read access" });
    expect(describeEvent({ kind: "ran", rows: 1 }).title).toBe("Ran, 1 row");
    expect(describeEvent({ kind: "ran", rows: 3 }).title).toBe("Ran, 3 rows");
    expect(describeEvent({ kind: "granted", request: "r1", table: "mcp_r1" })).toMatchObject({
      side: "you",
      tone: "ok",
      title: "Granted as mcp_r1",
    });
    expect(describeEvent({ kind: "granted", table: "people" }).title).toBe("Granted as people in a .dql run");
    expect(describeEvent({ kind: "revoked", table: "mcp_r1" }).title).toBe("Revoked mcp_r1");
    expect(describeEvent({ kind: "denied" })).toMatchObject({ side: "you", tone: "no" });
    expect(describeEvent({ kind: "refused" }).side).toBe("system");
  });
});

describe("eventTime", () => {
  it("shows a date only for events before today", () => {
    const now = new Date(2026, 11, 29, 15, 0).getTime();
    const today = eventTime(new Date(2026, 11, 29, 9, 5).getTime(), now);
    const earlier = eventTime(new Date(2026, 11, 20, 9, 5).getTime(), now);
    expect(today).not.toMatch(/Dec/);
    expect(earlier).toMatch(/Dec/);
    expect(eventTime(0, now)).toBe("");
  });
});

describe("agentItems", () => {
  it("adds connected agents without a chat, joins them to their chat, newest activity first", () => {
    const chats = [
      { key: "agent:cursor 1", name: "cursor 1", last_at: 100, events: [{ kind: "request" }] },
      { key: "grants", name: "Grants from .dql runs", shared: true, last_at: 50, events: [] },
    ];
    const clients = [
      { kind: "mcp", id: "a", label: "M1", agent: "cursor 1", connected_at: 10, last_seen: 120 },
      { kind: "mcp", id: "b", label: "M2", connected_at: 200, last_seen: 300 },
      { kind: "web", id: "w", label: "W1" },
    ];
    const items = agentItems(chats, clients);
    expect(items.map((item) => item.key)).toEqual(["session:b", "agent:cursor 1", "grants"]);
    expect(items[0].name).toBe("Unnamed agent (M2)");
    expect(items[1].online.map((client) => client.label)).toEqual(["M1"]);
    expect(items[2].online).toEqual([]);
    expect(chatKey({ id: "x" })).toBe("session:x");
  });
});

describe("requestThreads", () => {
  const events = [
    { kind: "request", request: "r1", query: "SCAN * FROM a", label: "M1", at: 1 },
    { kind: "ran", request: "r1", rows: 3, at: 2 },
    { kind: "granted", request: "r1", table: "mcp_r1", at: 3 },
    { kind: "request", request: "r2", query: "SCAN * FROM b", label: "M1", at: 4 },
    { kind: "granted", table: "people", at: 5 },
    { kind: "revoked", request: "r1", table: "mcp_r1", at: 6 },
  ];
  it("groups each request's events under it, newest request first", () => {
    const entries = requestThreads(events);
    expect(entries.map((entry) => entry.request || entry.event.kind)).toEqual(["granted", "r2", "r1"]);
    const r1 = entries.find((entry) => entry.request === "r1");
    expect(r1.query).toBe("SCAN * FROM a");
    expect(r1.label).toBe("M1");
    expect(r1.at).toBe(1);
    expect(r1.events.map((event) => event.kind)).toEqual(["ran", "granted", "revoked"]);
  });
  it("is empty without events", () => {
    expect(requestThreads(undefined)).toEqual([]);
  });
  it("keeps a request from a later run apart when its id comes round again", () => {
    const entries = requestThreads([
      { kind: "request", request: "r1", query: "SCAN * FROM a", at: 1 },
      { kind: "denied", request: "r1", at: 2 },
      { kind: "request", request: "r1", query: "SCAN * FROM b", at: 10 },
      { kind: "granted", request: "r1", table: "mcp_r1", at: 11 },
    ]);
    expect(entries.map((entry) => [entry.query, entry.events.map((event) => event.kind)])).toEqual([
      ["SCAN * FROM b", ["granted"]],
      ["SCAN * FROM a", ["denied"]],
    ]);
  });
});

describe("threadStatus", () => {
  const thread = (...kinds) => ({ request: "r1", events: kinds.map((kind) => ({ kind })) });
  it("is waiting while the request is pending, else its last decision", () => {
    expect(threadStatus(thread("ran"), new Set(["r1"])).key).toBe("waiting");
    expect(threadStatus(thread("ran", "granted"), new Set()).key).toBe("granted");
    expect(threadStatus(thread("ran", "granted", "revoked"), new Set()).key).toBe("revoked");
    expect(threadStatus(thread("denied"), new Set()).text).toBe("Denied");
    expect(threadStatus(thread("refused"), new Set()).key).toBe("refused");
    expect(threadStatus(thread(), new Set()).text).toBe("No decision");
  });
});

describe("agentGrants", () => {
  it("keeps live grants that this agent's timeline granted, newest first", () => {
    const events = [
      { kind: "granted", request: "r1", table: "mcp_r1" },
      { kind: "revoked", request: "r1", table: "mcp_r1" },
      { kind: "granted", request: "r3", table: "mcp_r3" },
      { kind: "denied", request: "r2" },
    ];
    const grants = [
      { table: "mcp_r1", granted: "2026-12-30T01:00:00Z" },
      { table: "mcp_r3", granted: "2026-12-30T02:00:00Z" },
      { table: "mcp_r9", granted: "2026-12-30T03:00:00Z" },
    ];
    expect(agentGrants(events, grants).map((grant) => grant.table)).toEqual(["mcp_r3", "mcp_r1"]);
    expect(agentGrants([], grants)).toEqual([]);
    expect(agentGrants(events, undefined)).toEqual([]);
  });
});

describe("stepLabel", () => {
  it("names each step briefly", () => {
    expect(stepLabel({ kind: "ran", rows: 3 })).toBe("Ran, 3 rows");
    expect(stepLabel({ kind: "ran", rows: 1 })).toBe("Ran, 1 row");
    expect(stepLabel({ kind: "granted", request: "r1", table: "mcp_r1" })).toBe("Granted as mcp_r1");
    expect(stepLabel({ kind: "denied" })).toBe("Denied");
    expect(stepLabel({ kind: "revoked", table: "mcp_r1" })).toBe("Revoked mcp_r1");
    expect(stepLabel({ kind: "refused" })).toBe("Refused by dqlrs");
  });
});

describe("chatGroups", () => {
  it("puts consecutive events from the same sender in one bubble", () => {
    const groups = chatGroups([
      { kind: "request", request: "r1", label: "M1" },
      { kind: "request", request: "r2", label: "M1" },
      { kind: "ran", request: "r1" },
      { kind: "granted", request: "r1", table: "mcp_r1" },
      { kind: "refused", request: "r3" },
      { kind: "request", request: "r4", label: "M2" },
      { kind: "request", request: "r5", label: "M1" },
    ]);
    expect(groups.map((group) => [group.who, group.events.length])).toEqual([
      ["M1", 2],
      ["You", 2],
      ["dqlrs", 1],
      ["M2", 1],
      ["M1", 1],
    ]);
  });
});

describe("ranResults", () => {
  it("matches each Ran with the saved result of the decision that followed it", () => {
    const ran1 = { kind: "ran", request: "r1" };
    const ran2 = { kind: "ran", request: "r2" };
    const ranLater = { kind: "ran", request: "r1" };
    const found = ranResults([
      { kind: "request", request: "r1" },
      ran1,
      { kind: "request", request: "r2" },
      ran2,
      { kind: "granted", request: "r1", result: "100" },
      { kind: "request", request: "r1" },
      ranLater,
    ]);
    expect(found.get(ran1)).toEqual({ result: "100", kind: "granted" });
    expect(found.has(ran2)).toBe(false);
    expect(found.has(ranLater)).toBe(false);
  });
});

describe("scrollPlan", () => {
  it("only moves the pane for a new view, or for something new once it has been left alone", () => {
    expect(scrollPlan({ sameView: false, changed: false, idleMs: 0 })).toBe("latest");
    expect(scrollPlan({ sameView: true, changed: false, idleMs: 60000 })).toBe("keep");
    expect(scrollPlan({ sameView: true, changed: true, idleMs: 500 })).toBe("later");
    expect(scrollPlan({ sameView: true, changed: true, idleMs: 2000 })).toBe("latest");
  });
});

describe("restarts", () => {
  it("ends a grant made before a later restart", () => {
    const thread = { request: "r1", events: [{ kind: "granted", at: 100 }] };
    expect(threadStatus(thread, new Set(), [])).toMatchObject({ key: "granted" });
    expect(threadStatus(thread, new Set(), [50])).toMatchObject({ key: "granted" });
    expect(threadStatus(thread, new Set(), [200])).toMatchObject({ key: "ended", text: "Ended by restart" });
  });
  it("gives a restart its own place in the chat", () => {
    const groups = chatGroups([
      { kind: "refused", request: "r1" },
      { kind: "restart", at: 5 },
      { kind: "refused", request: "r2" },
    ]);
    expect(groups.map((group) => group.side)).toEqual(["system", "restart", "system"]);
  });
});
