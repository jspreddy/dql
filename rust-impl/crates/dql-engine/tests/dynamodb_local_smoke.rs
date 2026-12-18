//! Smoke test against DynamoDB Local.
//!
//! Requires Local on localhost:8000. Fails if Local is not running.

#[path = "support/mod.rs"]
mod support;

use support::{skip_if_no_local, LocalHarness};

#[test]
fn create_insert_select_drop_against_local() {
    if skip_if_no_local() {
        return;
    }
    let Some(mut harness) = LocalHarness::try_new() else {
        return;
    };
    let table = LocalHarness::unique_table_name("dql_smoke");
    harness
        .query(&format!(
            "CREATE TABLE {table} (id STRING HASH KEY, score NUMBER);
             INSERT INTO {table} (id, score) VALUES ('a', 1), ('b', 2);
             SELECT * FROM {table} WHERE id = 'b';
             DROP TABLE {table};"
        ))
        .expect("script should succeed");
    let names = harness
        .engine
        .table_names()
        .expect("list tables should succeed");
    assert!(
        !names.iter().any(|name| name == &table),
        "table {table} should be dropped"
    );
}

#[test]
fn drop_if_exists_missing_then_create_against_local() {
    if skip_if_no_local() {
        return;
    }
    let Some(mut harness) = LocalHarness::try_new() else {
        return;
    };
    let table = LocalHarness::unique_table_name("dql_drop_if");
    harness
        .query(&format!(
            "DROP TABLE IF EXISTS {table};
             CREATE TABLE {table} (id STRING HASH KEY);
             DROP TABLE IF EXISTS {table};"
        ))
        .expect("DROP IF EXISTS of a missing table should not fail");
    let names = harness
        .engine
        .table_names()
        .expect("list tables should succeed");
    assert!(
        !names.iter().any(|name| name == &table),
        "table {table} should be dropped"
    );
}

#[test]
fn scan_single_page_skips_read_progress() {
    if skip_if_no_local() {
        return;
    }
    let Some(mut harness) = LocalHarness::try_new() else {
        return;
    };
    let table = LocalHarness::unique_table_name("dql_scan_one_page");
    harness
        .query(&format!(
            "CREATE TABLE {table} (id STRING HASH KEY);
             INSERT INTO {table} (id) VALUES ('a'), ('b');"
        ))
        .expect("setup should succeed");
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen_cb = std::sync::Arc::clone(&seen);
    harness.engine.progress().set(Some(Box::new(move |event| {
        seen_cb.lock().unwrap().push(event);
    })));
    harness
        .query(&format!("SCAN * FROM {table}"))
        .expect("scan should succeed");
    harness.engine.progress().clear();
    let events = seen.lock().unwrap().clone();
    assert!(
        events.iter().all(|event| event.phase != "read"),
        "single-page SCAN should not emit read progress: {events:?}"
    );
}

#[test]
fn scan_multi_page_completes_read_progress() {
    if skip_if_no_local() {
        return;
    }
    let Some(mut harness) = LocalHarness::try_new() else {
        return;
    };
    let table = LocalHarness::unique_table_name("dql_scan_pages");
    harness
        .query(&format!("CREATE TABLE {table} (id STRING HASH KEY);"))
        .expect("create should succeed");
    let mut values = Vec::new();
    for i in 0..120 {
        values.push(format!("('{i}')"));
    }
    harness
        .query(&format!(
            "INSERT INTO {table} (id) VALUES {}",
            values.join(", ")
        ))
        .expect("insert should succeed");
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen_cb = std::sync::Arc::clone(&seen);
    harness.engine.progress().set(Some(Box::new(move |event| {
        seen_cb.lock().unwrap().push(event);
    })));
    harness
        .query(&format!("SCAN * FROM {table}"))
        .expect("scan should succeed");
    harness.engine.progress().clear();
    let reads: Vec<_> = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|event| event.phase == "read")
        .cloned()
        .collect();
    assert!(
        reads.len() >= 2,
        "paged SCAN should emit more than one read event: {reads:?}"
    );
    let last = reads.last().unwrap();
    assert_eq!(
        last.total,
        Some(last.done),
        "last read event should complete: {reads:?}"
    );
}

/// Read and write units of the statement that just ran.
fn units(harness: &LocalHarness) -> (f64, f64) {
    harness
        .engine
        .statement_capacity()
        .iter()
        .fold((0.0, 0.0), |(read, write), record| {
            (read + record.read_units, write + record.write_units)
        })
}

#[test]
fn writes_report_write_units_not_read_units_against_local() {
    if skip_if_no_local() {
        return;
    }
    let Some(mut harness) = LocalHarness::try_new() else {
        return;
    };
    let table = LocalHarness::unique_table_name("dql_units");
    harness
        .query(&format!(
            "CREATE TABLE {table} (id STRING HASH KEY, score NUMBER);"
        ))
        .expect("create");
    let statements = [
        format!("INSERT INTO {table} (id, score) VALUES ('a', 1), ('b', 2);"),
        format!("UPDATE {table} SET score = 3 KEYS IN 'a';"),
        format!("UPDATE {table} SET score = 4 WHERE id = 'b';"),
        format!("DELETE FROM {table} KEYS IN 'a';"),
        format!("DELETE FROM {table} WHERE id = 'b';"),
    ];
    for statement in &statements {
        harness.query(statement).expect(statement);
        let (read, write) = units(&harness);
        assert!(
            write > 0.0,
            "{statement}: write units {write}, read units {read}"
        );
        // WHERE also scans to find the rows; that read is checked in the test below.
        if !statement.contains(" WHERE ") {
            assert_eq!(read, 0.0, "{statement}: a write call reported read units");
        }
    }
    harness
        .query(&format!("INSERT INTO {table} (id, score) VALUES ('c', 5);"))
        .expect("insert");
    harness
        .query(&format!("SELECT * FROM {table} WHERE id = 'c';"))
        .expect("select");
    let (read, write) = units(&harness);
    assert!(read > 0.0, "a read reports read units, got {read}");
    assert_eq!(write, 0.0, "a read reported write units");
    harness
        .query(&format!("DROP TABLE {table};"))
        .expect("drop");
}

#[test]
fn update_and_delete_with_where_count_their_scan_as_read_units_against_local() {
    if skip_if_no_local() {
        return;
    }
    let Some(mut harness) = LocalHarness::try_new() else {
        return;
    };
    let table = LocalHarness::unique_table_name("dql_scan_units");
    harness
        .query(&format!(
            "CREATE TABLE {table} (id STRING HASH KEY, score NUMBER);
             INSERT INTO {table} (id, score) VALUES ('a', 1), ('b', 2), ('c', 3);"
        ))
        .expect("seed");
    // WHERE on a non-key attribute scans the table to find the rows, then writes each one.
    for statement in [
        format!("UPDATE {table} SET score = 10 WHERE score = 1;"),
        format!("DELETE FROM {table} WHERE score = 2;"),
    ] {
        harness.query(&statement).expect(&statement);
        let (read, write) = units(&harness);
        assert!(read > 0.0, "{statement}: the scan reported no read units");
        assert!(write > 0.0, "{statement}: write units {write}");
    }
    // KEYS IN writes by key and reads nothing.
    harness
        .query(&format!("DELETE FROM {table} KEYS IN 'c';"))
        .expect("delete by key");
    assert_eq!(
        units(&harness).0,
        0.0,
        "a delete by key reported read units"
    );
    harness
        .query(&format!("DROP TABLE {table};"))
        .expect("drop");
}

#[test]
fn item_estimate_reads_the_table_or_one_index_against_local() {
    if skip_if_no_local() {
        return;
    }
    let Some(mut harness) = LocalHarness::try_new() else {
        return;
    };
    let table = LocalHarness::unique_table_name("dql_item_estimate");
    // A sparse index: only items with a status are in by-status.
    harness
        .query(&format!(
            "CREATE TABLE {table} (id STRING HASH KEY, status STRING)
               GLOBAL INDEX ('by-status', status);
             INSERT INTO {table} (id, status) VALUES ('a', 'open');
             INSERT INTO {table} (id) VALUES ('b'), ('c'), ('d');"
        ))
        .expect("setup should succeed");
    let whole = harness.engine.table_item_estimate(&table, None);
    let index = harness
        .engine
        .table_item_estimate(&table, Some("by-status"));
    let missing = harness
        .engine
        .table_item_estimate(&table, Some("no-such-index"));
    harness
        .query(&format!("DROP TABLE {table};"))
        .expect("drop should succeed");
    assert_eq!(whole, Some(4), "the table's ItemCount");
    assert_eq!(index, Some(1), "the sparse index's ItemCount");
    assert_eq!(missing, None, "an index DescribeTable doesn't list");
}
