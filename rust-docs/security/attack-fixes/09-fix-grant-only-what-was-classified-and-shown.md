# 09 — Fix in `dqlrs`: grant only what was classified and shown

Addresses [`../attacks/09-grant-preview-and-classifier-gaps.md`](../attacks/09-grant-preview-and-classifier-gaps.md).

## Status: implemented (sections 1 and 3, part of 2)

`web/server.rs` (`run_access`, `REQUEST_ROW_CAP`), `web/access.rs` (`refuse`),
`web/classify.rs`, and the grant panel in `dqlrs-web/static/app.js`, with tests in
`web/server.rs`, `web/classify.rs`, and `playwright/tests/mcp-grants.spec.js`. What shipped:

- **A cap.** A result over 1,000 rows is refused: the temp table is dropped, the panel shows the
  reason, and the agent's `request_access` answer is `denied` with `reason` ("Ask for a narrower
  query"). Nothing past the cap can be granted.
- **Every row classified and shown.** The classifier scans the whole table, and the panel gets
  every row in a scrolling box with "All N rows the grant covers".
- **A trailing comment.** `CREATE TEMPTABLE … AS (<query>\n)` keeps a `--` comment from hiding
  the `)`.
- **Binary and encoded values.** Binary values are checked as UTF-8 text and, when the text is
  base64, as the decoded text. Strings that are base64 are decoded and checked too. Binary
  attributes and long key-like strings are listed as "Check by eye", and the panel shows the note
  as a warning.
- **Not done.** Grant is not disabled until the person scrolls to the end (section 2), and the
  query is still passed as text rather than built from the parsed statement. `07-fix` already
  checks that it is one `SELECT` or `SCAN`.



The rows the classifier scanned, the rows the person can see, and the rows the agent can read are
the same set, and nothing in that set skips classification.

## Proposed change

### 1. Parse AST directly, cap the request, and classify all of it (`web/access.rs:64`, `web/server.rs:1436`, `web/classify.rs`)

- In `Store::check_query` (`web/access.rs:64`), parse directly with `dql_parser::parse_statement`
  (removing the pre-pass to `split_statements`, see `07-fix`), and in `run_access`
  (`web/server.rs:1472`), build and execute `Statement::CreateTempTable` from the parsed
  `Statement` AST instead of string-interpolating `format!("CREATE TEMPTABLE {table} AS ({query})")`
  (where a trailing `--` comment swallows `)`). If the `SELECT`/`SCAN` or any `JOIN` targets an
  ungranted `TableKind::Temp` or `TableKind::Local` table (`11-fix`), surface an explicit banner in
  the grant panel naming that workspace table.
- Introduce `REQUEST_ROW_CAP` (default 1,000, equal to `SCAN_CAP` at `classify.rs:11`). After
  `CREATE TEMPTABLE mcp_rN AS (…)`, if the table holds more rows than the cap, drop it and answer
  the request with `"result has N rows; the limit for one request is 1,000. Ask for a narrower
  query."` The agent narrows; nothing beyond the cap is ever granted.
- Run `classify::classify` over every row in the table (now at most the cap), not
  `temp_table_page(…, 0, 1000)` of a larger table.

### 2. Let the person see every row before Grant

- The grant panel pages through the whole temp table (`GET /api/mcp-access/rows?request=rN&offset=`,
  browser-session only), with the classifier's findings highlighted per cell.
- **Grant** stays disabled until the person has paged to the end, or ticks "I accept rows I have
  not looked at" for results above 200 rows. That choice is recorded with the grant.

### 3. Classify the values it skips today (`classify.rs:164` `walk_value`)

- `Value::Binary`: run the value checks on the bytes as UTF-8 (lossy), and on their base64
  decoding when the bytes look like base64. Report "binary attribute `blob` (n bytes), not fully
  classifiable" in the panel whenever binary values are present.
- Strings that are long or high-entropy (keys, tokens) get an "opaque value" note, so a generic
  attribute name such as `payload` or `notes` still draws the person's eye.

### 4. Freeze what was granted

Pair with `08-fix`: the granted table cannot grow after the person saw it.

## Tests

- Server test: a request returning 1,005 rows is refused with the cap message and leaves no
  `mcp_rN`.
- Classifier test: a binary attribute holding `{"email":"x@example.com"}` produces an email finding.

## Feasibility and residual limits

Local to `run_access`, the classifier, and one panel endpoint. It closes `09`. Classification
stays heuristic: an agent can still ask for data that looks harmless and is not, which is why the
person sees every row.
