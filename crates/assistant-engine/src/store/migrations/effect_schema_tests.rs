#![allow(clippy::disallowed_macros)] // SQL bindings are confined to store tests.

use super::*;
use crate::store::open_writer;
use rusqlite::{Connection, params};

const PARENTS: &str = r#"
CREATE TABLE workflow (id TEXT PRIMARY KEY NOT NULL) STRICT;
CREATE TABLE definition_version (
    target_kind TEXT NOT NULL, target_id TEXT NOT NULL, version INTEGER NOT NULL,
    PRIMARY KEY (target_kind, target_id, version)
) STRICT;
"#;

fn database() -> (tempfile::TempDir, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = open_writer(&path).unwrap();
    let fixtures = [
        Migration {
            version: 1,
            sql: include_str!("event_workflow_run.sql"),
        },
        Migration {
            version: 2,
            sql: include_str!("node_effect_output.sql"),
        },
        Migration {
            version: 3,
            sql: PARENTS,
        },
    ];
    apply(&mut db, &path, &fixtures).unwrap();
    db.execute_batch(r#"
        INSERT INTO workflow VALUES ('wf1'), ('wf2');
        INSERT INTO definition_version VALUES ('workflow', 'wf1', 1), ('workflow', 'wf2', 1);
        INSERT INTO run (id, workflow_id, definition_version, state, admission_sequence, remaining_allowance_ms)
        VALUES ('run1', 'wf1', 1, 'queued', 1, 180000), ('run2', 'wf2', 1, 'queued', 2, 180000),
               ('run3', 'wf1', 1, 'queued', 3, 180000), ('run4', 'wf1', 1, 'queued', 4, 180000);
    "#).unwrap();
    (dir, db)
}

#[test]
fn node_results_are_unique_and_require_a_run() {
    let (_dir, db) = database();
    let sql =
        "INSERT INTO node_result (run_id, node_id, iteration, result) VALUES (?1, ?2, ?3, ?4)";
    db.execute(sql, params!["run1", "extract", 0, "{}"])
        .unwrap();
    assert!(
        db.execute(sql, params!["run1", "extract", 0, "{}"])
            .is_err()
    );
    db.execute(sql, params!["run1", "extract", 1, "{}"])
        .unwrap();
    db.execute(sql, params!["run2", "extract", 0, "{}"])
        .unwrap();
    db.execute(sql, params!["run1", "other", 0, "{}"]).unwrap();
    assert!(
        db.execute(sql, params!["missing", "extract", 0, "{}"])
            .is_err()
    );
    assert!(
        db.execute(sql, params!["run1", "extract", -1, "{}"])
            .is_err()
    );
    db.execute(
        "UPDATE node_result SET result=NULL, masked_input=NULL WHERE run_id='run1'",
        [],
    )
    .unwrap();
}

#[test]
fn effect_schema_constraints_hold() {
    let (_dir, db) = database();
    let run_sql = "INSERT INTO effect (id, run_id, node_id, iteration, attempt, effect_class, state) VALUES (?1, ?2, 'send', ?3, ?4, 'verifiable', 'dispatching')";
    db.execute(run_sql, params!["e1", "run1", 0, 0]).unwrap();
    assert!(
        db.execute(run_sql, params!["duplicate", "run1", 0, 0])
            .is_err()
    );
    db.execute(run_sql, params!["next-iteration", "run1", 1, 0])
        .unwrap();
    db.execute(run_sql, params!["next-attempt", "run1", 0, 1])
        .unwrap();
    db.execute(run_sql, params!["other-run", "run2", 0, 0])
        .unwrap();
    db.execute("INSERT INTO effect (id, run_id, node_id, iteration, attempt, effect_class, state) VALUES ('other-node', 'run1', 'other', 0, 0, 'read', 'intent')", []).unwrap();
    assert!(
        db.execute(run_sql, params!["missing-run", "missing", 0, 0])
            .is_err()
    );
    let task_sql = "INSERT INTO effect (id, task_id, session_id, call_id, effect_class, state) VALUES (?1, 'task', 'session', ?2, 'non_idempotent', 'intent')";
    db.execute(task_sql, params!["t1", "call"]).unwrap();
    assert!(db.execute(task_sql, params!["t2", "call"]).is_err());
    db.execute(task_sql, params!["t3", "other"]).unwrap();
    db.execute("INSERT INTO effect (id, task_id, session_id, call_id, effect_class, state) VALUES ('other-task', 'task2', 'session', 'call', 'read', 'intent')", []).unwrap();
    db.execute("INSERT INTO effect (id, task_id, session_id, call_id, effect_class, state) VALUES ('other-session', 'task', 'session2', 'call', 'read', 'intent')", []).unwrap();
    assert!(
        db.execute(
            "INSERT INTO effect (id, effect_class, state) VALUES ('orphan', 'read', 'intent')",
            []
        )
        .is_err()
    );
    assert!(db.execute("INSERT INTO effect (id, task_id, session_id, effect_class, state) VALUES ('partial', 't', 's', 'read', 'intent')", []).is_err());
    assert!(
        db.execute(
            "UPDATE effect SET task_id='t', session_id='s', call_id='c' WHERE id='e1'",
            []
        )
        .is_err()
    );
    assert!(
        db.execute("UPDATE effect SET effect_class='other' WHERE id='e1'", [])
            .is_err()
    );
    assert!(
        db.execute("UPDATE effect SET state='other' WHERE id='e1'", [])
            .is_err()
    );
    db.execute(
        "UPDATE effect SET incident_task_id='incident' WHERE id='e1'",
        [],
    )
    .unwrap();
    assert!(
        db.execute(
            "UPDATE effect SET incident_task_id='incident' WHERE id='t1'",
            []
        )
        .is_err()
    );
    db.execute(
        "UPDATE effect SET arguments=NULL, outcome=NULL WHERE id='e1'",
        [],
    )
    .unwrap();
}

#[test]
fn output_history_orders_by_trigger_then_admission() {
    let (_dir, db) = database();
    let sql = "INSERT INTO output (id, run_id, workflow_id, name, triggering_time, admission_sequence, schema_version, value) VALUES (?1, ?2, ?3, 'temperature', ?4, ?5, 1, ?6)";
    db.execute(sql, params![1, "run3", "wf1", 2000, 3, "latest"])
        .unwrap();
    db.execute(sql, params![2, "run1", "wf1", 2000, 1, "earlier"])
        .unwrap();
    db.execute(sql, params![3, "run4", "wf1", 1000, 4, "old"])
        .unwrap();
    assert!(
        db.execute(sql, params![4, "missing", "wf1", 2000, 6, "x"])
            .is_err()
    );
    assert!(
        db.execute(sql, params![4, "run1", "missing", 2000, 6, "x"])
            .is_err()
    );
    let query = "SELECT value FROM output WHERE workflow_id='wf1' AND name='temperature' ORDER BY triggering_time DESC, admission_sequence DESC LIMIT 1";
    assert_eq!(
        db.query_row(query, [], |r| r.get::<_, String>(0)).unwrap(),
        "latest"
    );
    let plan = db
        .prepare(&format!("EXPLAIN QUERY PLAN {query}"))
        .unwrap()
        .query_map([], |r| r.get::<_, String>(3))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert!(plan.iter().any(|s| s.contains("output_latest")), "{plan:?}");
}
