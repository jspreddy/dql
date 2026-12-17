import assert from "node:assert/strict";
import { test } from "vitest";

import { QUERY_KINDS, queryKindCounts, queryKindSeverity } from "../static/dql-tokens.js";

const empty = Object.fromEntries(QUERY_KINDS.map((kind) => [kind, 0]));

test("query kinds are counted in title-bar order", () => {
  const text = [
    "CREATE TABLE posts (id STRING HASH);",
    "ALTER TABLE posts ADD COLUMN n NUMBER;",
    "DROP TABLE old;",
    "GRANT MCP READ ON TEMPTABLE posts;",
    "SELECT * FROM posts;",
    "SCAN * FROM posts;",
    "COUNT * FROM posts;",
    "INSERT INTO posts VALUE {'id': 'a'};",
    "UPDATE posts SET n = 1 WHERE id = 'a';",
    "DELETE FROM posts WHERE id = 'a';",
    "SCAN * FROM posts WHERE n > 1 SAVE 'posts.json';",
    "LOAD 'posts.json';",
    "SHOW TABLES;",
    "EXPLAIN SELECT * FROM posts;",
    "select 1;",
  ].join("\n");
  assert.deepEqual(queryKindCounts(text), {
    create: 1,
    alter: 1,
    drop: 1,
    grant: 1,
    select: 5,
    insert: 1,
    update: 1,
    delete: 1,
    save: 1,
    load: 1,
  });
  assert.deepEqual(QUERY_KINDS, [
    "create", "alter", "drop", "grant", "select", "insert", "update", "delete", "save", "load",
  ]);
  assert.equal(queryKindSeverity("drop"), "high");
  assert.equal(queryKindSeverity("grant"), "high");
  assert.equal(queryKindSeverity("insert"), "mid");
  assert.equal(queryKindSeverity("save"), "mid");
  assert.equal(queryKindSeverity("select"), "low");
});

test("a word inside a string does not add a category", () => {
  assert.deepEqual(
    queryKindCounts("INSERT INTO posts VALUE {'q': 'SELECT 1'};"),
    { ...empty, insert: 1 },
  );
  assert.deepEqual(queryKindCounts(""), empty);
  assert.deepEqual(queryKindCounts("-- only a comment\n"), empty);
});

test("a read with a SAVE clause counts as a save", () => {
  const counts = (text) => queryKindCounts(text);
  assert.equal(counts("SCAN * FROM posts SAVE 'out.json';").save, 1);
  assert.equal(counts('SELECT * FROM posts WHERE id = 1 SAVE "out.csv";').save, 1);
  assert.equal(counts("EXPLAIN SCAN * FROM posts SAVE 'out.json';").save, 1);
  assert.equal(counts("SCAN * FROM posts SAVE 'out.json';").select, 0);
  // A column named save, or SAVE inside a string or comment, is still a read.
  assert.equal(counts("SELECT save FROM posts;").select, 1);
  assert.equal(counts("SCAN * FROM posts WHERE note = 'SAVE \\'x\\'';").select, 1);
  assert.equal(counts("SCAN * FROM posts; -- SAVE 'x'\nSELECT * FROM t;").save, 0);
  // The flag doesn't leak into the next query.
  assert.deepEqual(
    [counts("SCAN * FROM a SAVE 'a.json'; SCAN * FROM b;").save, counts("SCAN * FROM a SAVE 'a.json'; SCAN * FROM b;").select],
    [1, 1],
  );
});
