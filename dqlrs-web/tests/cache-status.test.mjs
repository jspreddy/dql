import assert from "node:assert/strict";
import { test } from "vitest";

import { cacheStatus } from "../static/cache-key.js";

test("a locked cache says it is locked and that caches stay off", () => {
  assert.deepEqual(cacheStatus("locked"), {
    label: "Cache locked, caches off",
    detail: "Workspace caches stay off until you unlock.",
    tone: "locked",
  });
});

test("choosing a first password is setup, not a lock", () => {
  const status = cacheStatus("new");
  assert.equal(status.label, "Set a password, caches off");
  assert.equal(status.detail, "Workspace caches stay off until you set a password.");
  assert.equal(status.tone, "setup");
});

test("wrapping an older key is setup, not a lock", () => {
  const status = cacheStatus("upgrade");
  assert.equal(status.label, "Protect the cache, caches off");
  assert.equal(status.detail, "Workspace caches stay off until you protect them.");
  assert.equal(status.tone, "setup");
});

test("an open cache has no header status", () => {
  assert.equal(cacheStatus("unlocked"), null);
  assert.equal(cacheStatus("off"), null);
});
