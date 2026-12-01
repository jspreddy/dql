# 08 — Fix in `dqlrs`: freeze a temp table while it is granted

Addresses [`../attacks/08-granted-table-changes-after-grant.md`](../attacks/08-granted-table-changes-after-grant.md).

## Goal

What the person granted is exactly what the agent can read. No `INSERT`, `LOAD … INTO`, `UPDATE`,
or `DELETE` may change a granted temp table without the grant ending.

## Proposed change

### 1. Refuse writes to a table with a live grant (`dql-engine/src/virtual_tables.rs`)

Every write to a virtual table goes through a small set of methods: `batch_write` (`:554`, used by
`INSERT` and by `LOAD … INTO` via `engine.rs:540` `write_items` and `:1563` `load`),
`delete_by_keys` (`:563`), `delete_matching` (`:573`), `update_by_keys` (`:584`), and
`update_matching` (`:597`). Add one guard at the top of each:

```rust
fn ensure_writable(&self, name: &str) -> Result<(), EngineError> {
    if self.grant_live(name) {
        return Err(EngineError::Runtime(format!(
            "Temp table '{name}' is granted to MCP. REVOKE MCP READ ON TEMPTABLE {name} first."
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

### 3. `ALTER` and recreate

`CREATE TEMPTABLE` over an existing name already gets a new generation, which ends the grant.
Keep that, and apply the same guard to any future `ALTER TEMPTABLE`.

## Tests

- Engine test: grant `t`, then `INSERT`, `LOAD … INTO t`, `UPDATE`, `DELETE` each fail with the
  message above; `read_granted_table` returns only the original rows.
- Server test: the attack's `SAVE` + `LOAD 'stage.msgpack' INTO mcp_r1` run returns an error
  result and `read_granted_table` on `mcp_r1` still returns one row.

## Feasibility and residual limits

Five call sites and one helper. It closes `08`. The person can still revoke, change the table, and
grant again, which is a deliberate act in the grant panel (`06-fix`).
