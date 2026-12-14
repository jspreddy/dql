import assert from "node:assert/strict";
import { test } from "vitest";

import { cacheSubmitError } from "../static/cache-key.js";

test("a rejected unlock with no explanation keeps the unlock sentence", () => {
  assert.equal(
    cacheSubmitError({ message: "", status: 400 }, "locked"),
    "That password didn't unlock the cache.",
  );
  assert.equal(
    cacheSubmitError({ message: "Request failed", status: 400 }, "locked"),
    "That password didn't unlock the cache.",
  );
});

test("saving a new or upgrade password does not say the cache stayed locked", () => {
  assert.equal(
    cacheSubmitError({ message: "", status: 400 }, "new"),
    "That password could not be saved.",
  );
  assert.equal(
    cacheSubmitError({ message: "Request failed", status: 500 }, "upgrade"),
    "That password could not be saved.",
  );
});

test("a request that never got a reply is not a wrong password", () => {
  assert.equal(
    cacheSubmitError({ message: "Failed to fetch" }, "locked"),
    "The cache password could not be checked. Try again.",
  );
  assert.equal(
    cacheSubmitError({ message: "", status: 400, serverAway: true }, "new"),
    "The cache password could not be checked. Try again.",
  );
});

test("a reason from the server is shown as a sentence", () => {
  assert.equal(
    cacheSubmitError(
      { message: "the cache key password was not accepted", status: 400 },
      "locked",
    ),
    "The cache key password was not accepted.",
  );
  assert.equal(
    cacheSubmitError(
      {
        message: "another dqlrs process set the cache key password first; enter that password",
        status: 409,
      },
      "new",
    ),
    "Another dqlrs process set the cache key password first; enter that password.",
  );
});
