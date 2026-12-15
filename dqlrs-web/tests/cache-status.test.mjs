import assert from "node:assert/strict";
import { test } from "vitest";

import { cacheStatus, passwordFieldHelp } from "../static/cache-key.js";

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

test("a new password and its repeat share one autofill token, with the length shown first", () => {
  const help = passwordFieldHelp("new");
  assert.equal(help.password, "new-password");
  assert.equal(help.confirm, "new-password");
  assert.match(help.hint, /8 characters/);
  assert.match(help.hint, /1024 bytes/);
  assert.deepEqual(passwordFieldHelp("upgrade"), help);
});

test("unlocking an existing password does not ask for a second field", () => {
  assert.deepEqual(passwordFieldHelp("locked"), {
    password: "current-password",
    confirm: "off",
    hint: "",
  });
});
