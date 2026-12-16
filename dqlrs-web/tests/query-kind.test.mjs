import assert from "node:assert/strict";
import { test } from "vitest";

import { QUERY_KINDS, queryKindCounts } from "../static/dql-tokens.js";

const empty = Object.fromEntries(QUERY_KINDS.map((kind) => [kind, 0]));

test("query kinds are counted in title-bar order", () => {
  const text = [
    "CREATE TABLE posts (id STRING HASH);",
    "ALTER TABLE posts ADD COLUMN n NUMBER;",
    "DROP TABLE old;",
    "SELECT * FROM posts;",
    "SCAN * FROM posts;",
    "INSERT INTO posts VALUE {'id': 'a'};",
    "UPDATE posts SET n = 1 WHERE id = 'a';",
    "DELETE FROM posts WHERE id = 'a';",
    "SAVE 'posts.json';",
    "LOAD 'posts.json';",
    "SHOW TABLES;",
    "EXPLAIN SELECT * FROM posts;",
    "select 1;",
  ].join("\n");
  assert.deepEqual(queryKindCounts(text), {
    create: 1,
    alter: 1,
    drop: 1,
    select: 4,
    insert: 1,
    update: 1,
    delete: 1,
    save: 1,
    load: 1,
  });
  assert.deepEqual(QUERY_KINDS, [
    "create", "alter", "drop", "select", "insert", "update", "delete", "save", "load",
  ]);
});

test("a word inside a string does not add a category", () => {
  assert.deepEqual(
    queryKindCounts("INSERT INTO posts VALUE {'q': 'SELECT 1'};"),
    { ...empty, insert: 1 },
  );
  assert.deepEqual(queryKindCounts(""), empty);
  assert.deepEqual(queryKindCounts("-- only a comment\n"), empty);
});
