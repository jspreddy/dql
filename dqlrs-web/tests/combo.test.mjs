import assert from "node:assert/strict";
import { test } from "vitest";
import { filterItems, placeList } from "../static/combo.js";
import { attributeItems } from "../static/table-query.js";

const ops = [
  { value: "eq", label: "=" },
  { value: "begins_with", label: "begins with" },
  { value: "between", label: "between" },
  { value: "contains", label: "contains" },
];

test("typing filters by label or value, case-insensitive", () => {
  assert.deepEqual(filterItems(ops, "").map((item) => item.value), ["eq", "begins_with", "between", "contains"]);
  assert.deepEqual(filterItems(ops, "BE").map((item) => item.value), ["begins_with", "between"]);
  assert.deepEqual(filterItems(ops, "begins_").map((item) => item.value), ["begins_with"]);
  assert.deepEqual(filterItems(ops, "=").map((item) => item.value), ["eq"]);
  assert.deepEqual(filterItems(ops, "zzz"), []);
});

test("a hint matches too", () => {
  const items = [{ value: "id", label: "id", hint: "hash" }, { value: "note", label: "note", hint: "" }];
  assert.deepEqual(filterItems(items, "hash").map((item) => item.value), ["id"]);
});

test("the list opens under the box, left edges lined up, at least as wide as the box", () => {
  const box = { left: 120, top: 100, bottom: 124, width: 140 };
  assert.deepEqual(placeList(box, 200, 800), { left: 120, top: 126, minWidth: 140, maxHeight: 674 });
});

test("near the bottom of the window the list opens above the box, still left-aligned", () => {
  const box = { left: 40, top: 700, bottom: 724, width: 88 };
  const spot = placeList(box, 300, 760);
  assert.equal(spot.left, 40);
  assert.equal(spot.top, 398);
  assert.equal(spot.minWidth, 88);
});

test("attribute suggestions list each name once, with the key role as a hint", () => {
  assert.deepEqual(
    attributeItems([{ name: "id", role: "hash" }, { name: "sk", role: "range" }, { name: "id" }, { name: "note" }]),
    [
      { value: "id", label: "id", hint: "hash" },
      { value: "sk", label: "sk", hint: "range" },
      { value: "note", label: "note", hint: "" },
    ],
  );
});
