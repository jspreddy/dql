import assert from "node:assert/strict";
import { test } from "vitest";
import { queryFolds } from "../static/query-fold.js";

test("a single-line query does not fold", () => {
  assert.deepEqual(queryFolds("SELECT 1;\n"), []);
  assert.deepEqual(queryFolds("-- just a comment\n"), []);
});

test("a multiline query folds from the end of its first line through its last line", () => {
  const text = "SELECT *\nFROM posts\nWHERE id = 'a';\n";
  const folds = queryFolds(text);
  assert.equal(folds.length, 1);
  assert.equal(folds[0].lineFrom, 1);
  assert.equal(folds[0].lineTo, 3);
  assert.equal(text.slice(folds[0].from, folds[0].to), "\nFROM posts\nWHERE id = 'a';");
});

test("the blank line after a query stays outside the fold", () => {
  const text = "SELECT *\nFROM posts;\n\nSELECT 1;\n";
  const folds = queryFolds(text);
  assert.equal(folds.length, 1);
  assert.equal(folds[0].lineFrom, 1);
  assert.equal(folds[0].lineTo, 2);
  assert.equal(text.slice(folds[0].from, folds[0].to), "\nFROM posts;");
});

test("each multiline query folds on its own", () => {
  const text = "SELECT *\nFROM a;\nSELECT *\nFROM b;\n";
  const folds = queryFolds(text);
  assert.deepEqual(
    folds.map((fold) => [fold.lineFrom, fold.lineTo]),
    [
      [1, 2],
      [3, 4],
    ],
  );
});

test("a comment that opens the statement is the start of the fold", () => {
  const text = "-- recent\nSELECT *\nFROM posts;\n";
  const folds = queryFolds(text);
  assert.equal(folds.length, 1);
  assert.equal(folds[0].lineFrom, 1);
  assert.equal(folds[0].lineTo, 3);
});

test("a semicolon inside a string does not split the query", () => {
  const text = "INSERT INTO t (note) VALUES ('a;\nb');\n";
  const folds = queryFolds(text);
  assert.equal(folds.length, 1);
  assert.equal(folds[0].lineFrom, 1);
  assert.equal(folds[0].lineTo, 2);
});

test("line numbers stay right deep into a long file, with or without a trailing newline", () => {
  const queries = Array.from({ length: 400 }, (_, i) => `SELECT *\nFROM t${i};`);
  for (const text of [queries.join("\n\n"), queries.join("\n\n") + "\n"]) {
    const folds = queryFolds(text);
    assert.equal(folds.length, 400);
    const last = folds[399];
    assert.equal(last.lineFrom, 399 * 3 + 1);
    assert.equal(last.lineTo, 399 * 3 + 2);
    assert.equal(text.slice(last.from, last.to), "\nFROM t399;");
  }
});
