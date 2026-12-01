# 09 — Fix in `dqlrs`: grant only what was classified and shown

Addresses [`../attacks/09-grant-preview-and-classifier-gaps.md`](../attacks/09-grant-preview-and-classifier-gaps.md).

## Goal

The rows the classifier scanned, the rows the person can see, and the rows the agent can read are
the same set, and nothing in that set skips classification.

## Proposed change

### 1. Cap the request, classify all of it (`web/server.rs:1436` `run_access`, `web/classify.rs`)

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
