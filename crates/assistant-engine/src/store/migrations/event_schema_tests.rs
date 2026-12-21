#![allow(clippy::disallowed_macros)] // SQL bindings are confined to store tests.

use super::*;
use crate::store::open_writer;
use rusqlite::{Connection, params};

// The definitions slice owns these parent tables. This fixture supplies only
// their identity keys so this schema's foreign keys can be exercised.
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
            sql: PARENTS,
        },
    ];
    apply(&mut db, &path, &fixtures).unwrap();
    db.execute_batch(r#"
        INSERT INTO workflow VALUES ('wf1'), ('wf2');
        INSERT INTO definition_version VALUES ('workflow', 'wf1', 1), ('workflow', 'wf2', 1), ('event_kind', 'parcel.delivered', 1);
        INSERT INTO source (id, kind) VALUES ('source1', 'webhook'), ('source2', 'webhook');
        INSERT INTO event (admission_id, source_id, event_id, kind, kind_version, trust, occurred, received, admission_sequence, content_hash, payload, evidence)
        VALUES (1, 'source1', 'id1', 'parcel.delivered', 1, 'external', 'occurred', 1000, 1, 'digest-a', '{"x":1}', 'reference');
    "#).unwrap();
    (dir, db)
}

fn insert_run(
    db: &Connection,
    id: &str,
    event: Option<i64>,
    workflow: &str,
    version: Option<i64>,
    state: &str,
) -> rusqlite::Result<usize> {
    db.execute("INSERT INTO run (id, event_admission_id, workflow_id, definition_version, state, admission_sequence, remaining_allowance_ms) VALUES (?1, ?2, ?3, ?4, ?5, 1, 180000)", params![id, event, workflow, version, state])
}

#[test]
fn event_workflow_run_constraint() {
    let (_dir, db) = database();
    insert_run(&db, "r1", Some(1), "wf1", Some(1), "queued").unwrap();
    assert!(insert_run(&db, "duplicate", Some(1), "wf1", Some(1), "queued").is_err());
    insert_run(&db, "r2", Some(1), "wf2", None, "held").unwrap();
    assert!(insert_run(&db, "missing-event", Some(99), "wf1", Some(1), "queued").is_err());
    assert!(
        insert_run(
            &db,
            "missing-workflow",
            Some(1),
            "missing",
            Some(1),
            "queued"
        )
        .is_err()
    );
    assert!(insert_run(&db, "missing-definition", None, "wf1", Some(99), "queued").is_err());
    assert!(insert_run(&db, "held-missing-workflow", None, "missing", None, "held").is_err());
    assert!(insert_run(&db, "held-pinned", None, "wf1", Some(1), "held").is_err());
    assert!(insert_run(&db, "queued-unpinned", None, "wf1", None, "queued").is_err());
    assert!(insert_run(&db, "running-unpinned", None, "wf1", None, "running").is_err());
    insert_run(&db, "restored-held", None, "wf1", None, "held").unwrap();
    db.execute(
        "UPDATE run SET state='stopped' WHERE id='restored-held'",
        [],
    )
    .unwrap();
    insert_run(&db, "call1", None, "wf1", Some(1), "queued").unwrap();
    insert_run(&db, "call2", None, "wf1", Some(1), "queued").unwrap();
    db.execute("INSERT INTO run (id, workflow_id, state, admission_sequence) VALUES ('held-no-allowance', 'wf1', 'held', 1)", []).unwrap();
    assert!(
        db.execute(
            "UPDATE run SET state='queued', definition_version=1 WHERE id='held-no-allowance'",
            []
        )
        .is_err()
    );
    db.execute(
        "UPDATE run SET state='queued', definition_version=1 WHERE id='r2'",
        [],
    )
    .unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM run", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        6
    );
}

#[test]
fn event_identity_conflict_and_retained_digest() {
    let (_dir, db) = database();
    let insert = "INSERT INTO event (admission_id, source_id, event_id, kind, kind_version, trust, occurred, received, admission_sequence, content_hash) VALUES (?1, ?2, ?3, 'parcel.delivered', 1, 'external', 'o', 1000, ?4, 'digest')";
    assert!(db.execute(insert, params![2, "source1", "id1", 2]).is_err());
    assert!(
        db.execute(insert, params![2, "source1", "different", 1])
            .is_err()
    );
    assert!(db.execute(insert, params![2, "missing", "id1", 2]).is_err());
    db.execute(insert, params![2, "source2", "id1", 2]).unwrap();
    db.execute("INSERT INTO event_conflict (id, admission_id, original_hash, conflicting_hash, original_content, conflicting_content, received) VALUES (1, 1, 'digest-a', 'digest-b', 'a', 'b', 2000)", []).unwrap();
    assert!(db.execute("INSERT INTO event_conflict (id, admission_id, original_hash, conflicting_hash, received) VALUES (2, 99, 'a', 'b', 2000)", []).is_err());
    db.execute("UPDATE event SET payload=NULL WHERE admission_id=1", [])
        .unwrap();
    assert!(
        db.execute(
            "UPDATE event SET content_hash=NULL WHERE admission_id=1",
            []
        )
        .is_err()
    );
    assert_eq!(
        db.query_row("SELECT evidence FROM event WHERE admission_id=1", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "reference"
    );
    db.execute(
        "UPDATE event_conflict SET original_content=NULL, conflicting_content=NULL WHERE id=1",
        [],
    )
    .unwrap();
    assert_eq!(
        db.query_row(
            "SELECT content_hash FROM event WHERE admission_id=1",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "digest-a"
    );
    assert_eq!(
        db.query_row(
            "SELECT conflicting_hash FROM event_conflict WHERE id=1",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "digest-b"
    );
}

#[test]
fn subscription_binds_exact_kind_and_workflow() {
    let (_dir, db) = database();
    let sql = "INSERT INTO subscription (kind, kind_version, workflow_id) VALUES (?1, ?2, ?3)";
    db.execute(sql, params!["parcel.delivered", 1, "wf1"])
        .unwrap();
    assert!(
        db.execute(sql, params!["parcel.delivered", 1, "wf1"])
            .is_err()
    );
    assert!(
        db.execute(sql, params!["parcel.delivered", 2, "wf1"])
            .is_err()
    );
    assert!(
        db.execute(sql, params!["parcel.delivered", 1, "missing"])
            .is_err()
    );
    db.execute(sql, params!["parcel.delivered", 1, "wf2"])
        .unwrap();
}

#[test]
fn run_claim_and_admission_indexes_exist() {
    let (_dir, db) = database();
    let plans = [
        (
            "EXPLAIN QUERY PLAN SELECT id FROM run WHERE state='queued' ORDER BY admission_sequence",
            "run_by_state_admission",
        ),
        (
            "EXPLAIN QUERY PLAN SELECT id FROM run WHERE claim_expiry IS NOT NULL AND claim_expiry < 1000",
            "run_by_claim_expiry",
        ),
    ];
    for (sql, index) in plans {
        let plan = db
            .prepare(sql)
            .unwrap()
            .query_map([], |r| r.get::<_, String>(3))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert!(
            plan.iter().any(|row| row.contains(index)),
            "{index}: {plan:?}"
        );
    }
}
