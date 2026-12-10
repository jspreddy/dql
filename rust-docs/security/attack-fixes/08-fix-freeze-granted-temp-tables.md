# 08 — Fix in `dqlrs`: freeze a temp table while it is granted

Addresses [`../attacks/08-granted-table-changes-after-grant.md`](../attacks/08-granted-table-changes-after-grant.md).

## Status: implemented

`dql-engine/src/virtual_tables.rs` and `dql-engine/src/memory.rs`, with a test in
`dql-engine/src/engine.rs`. What shipped:

- **Writes are refused.** `ensure_mutable` refuses every write to a temp table with a live grant,
  with "Temp table '<name>' is granted to MCP and cannot change. REVOKE MCP READ ON TEMPTABLE
  <name> first." This covers `INSERT`, `LOAD … INTO`, `UPDATE`, and `DELETE`.
- **What was granted is recorded.** A grant stores the row count and a fingerprint of the rows,
  in order. A grant is live only while the fingerprint matches, so a write path that skips the
  check ends the grant instead of leaking rows. The fingerprint is a process-local hash, not a
  cryptographic digest: it guards against bugs in dqlrs, not against code that edits memory.
- **The row count shown is the one granted.** `SHOW MCP GRANTS` and `list_granted_tables` report
  it; since the table cannot change, it is also the current count.



What the person granted is exactly what the agent can read. No `INSERT`, `LOAD … INTO`, `UPDATE`,
or `DELETE` may change a granted temp table without the grant ending.

## Proposed change

### 1. Refuse writes to a table with a live grant (`dql-engine/src/virtual_tables.rs:609`)

Every write to a virtual table (`batch_write` at `:554` — used by `INSERT` and by `LOAD … INTO`
via `engine.rs:540` `write_items` and `:1563` `load` — plus `delete_by_keys` at `:563`,
`delete_matching` at `:573`, `update_by_keys` at `:584`, and `update_matching` at `:597`) already
calls `self.ensure_mutable(table)?` at the top. Extend `ensure_mutable` (`:609`) in one place:

```rust
fn ensure_mutable(&self, table: &str) -> Result<(), EngineError> {
    if self.kind(table) == Some(TableKind::Local) {
        return Err(EngineError::Runtime(format!(
            "local table '{table}' is read from its file"
        )));
    }
    if self.grant_live(table) {
        return Err(EngineError::Runtime(format!(
            "Temp table '{table}' is granted to MCP. REVOKE MCP READ ON TEMPTABLE {table} first."
        )));
    }
    Ok(())
}
```

Refusing is better than silently ending the grant: the person learns that something tried to
change a granted table, which is itself a sign of `06` or `07`.

### 2. Record what was granted

- Store `rows` and a content digest (SHA-256 over the canonical JSON of the rows, in order) in the
  `Grant` at `grant()` (`:364`). `read_granted` (`:439`) re-checks the digest and refuses if it
  differs. This catches any write path added later that forgets the guard.
- Show the grant-time row count in the grant panel and in `list_granted_tables`, next to the
  current count, so a mismatch is visible.

### 3. Recreate, `DROP`, and `ALTER`

`CREATE TEMPTABLE` over an existing name already errors with `"Table '<name>' already exists"`
(`:248`), and `DROP TEMPTABLE` removes the grant (`self.grants.remove(name)` at `:320`) so any new
table created under the same name gets a fresh generation with no live grant. Keep both invariants,
and apply `ensure_mutable` to any future `ALTER TEMPTABLE`.

## Tests

- Engine test: grant `t`, then `INSERT`, `LOAD … INTO t`, `UPDATE`, `DELETE` each fail with the
  message above; `read_granted_table` returns only the original rows.
- Server test: the attack's `SAVE` + `LOAD 'stage.msgpack' INTO mcp_r1` run returns an error
  result and `read_granted_table` on `mcp_r1` still returns one row.

## Feasibility and residual limits

One guard inside `ensure_mutable` plus the grant-time digest check. It closes `08`. The person can
still revoke, change the table, and grant again, which is a deliberate act in the grant panel
(`06-fix`).
