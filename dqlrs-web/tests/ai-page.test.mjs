import { describe, expect, it } from "vitest";
import { agentRows, describeEvent, eventTime, relativeTime, waitingLabels } from "../static/ai-page.js";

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
    expect(describeEvent({ kind: "ran", rows: 1 }).title).toBe("You ran it: 1 row");
    expect(describeEvent({ kind: "ran", rows: 3 }).title).toBe("You ran it: 3 rows");
    expect(describeEvent({ kind: "granted", request: "r1" })).toMatchObject({ side: "you", tone: "ok" });
    expect(describeEvent({ kind: "granted" }).title).toBe("Granted in a .dql run");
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
