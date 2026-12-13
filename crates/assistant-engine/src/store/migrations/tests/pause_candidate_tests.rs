//! SQLite candidate only: these helpers are not the engine's admission or claim paths.

use super::*;
use rusqlite::{Transaction, TransactionBehavior, types::Value};

const BASE: Migration = Migration {
    version: 18,
    sql: "",
};
const CANDIDATE: Migration = Migration {
    version: 19,
    sql: include_str!("../fixtures/workflow-pause-candidate.sql"),
};
const FAIL: Migration = Migration {
    version: 20,
    sql: "CREATE TABLE partial_candidate (id INTEGER); INSERT INTO missing_table VALUES (1);",
};

fn base(path: &Path) -> Connection {
    let mut db = open_writer(path).unwrap();
    // The candidate replays its own v19 on a home left at the last version before it.
    let before_pause = MIGRATIONS.iter().position(|m| m.version == 19).unwrap();
    assert_eq!(MIGRATIONS[before_pause - 1].version, 18);
    apply(&mut db, path, &MIGRATIONS[..before_pause]).unwrap();
    db.execute_batch(
        "INSERT INTO definition_version VALUES ('workflow', 'w', 1, 'hash', '{}');
         INSERT INTO workflow (id, mode, state, active_version) VALUES ('w', 'queued', 'enabled', 1);
         INSERT INTO source (id, kind) VALUES ('s', 'webhook');
         INSERT INTO event (source_id,event_id,kind,kind_version,trust,occurred,received,admission_sequence,content_hash,payload,evidence)
           VALUES ('s','old','webhook',1,'external','old',42,1,'hash-old','old payload','old evidence');
         INSERT INTO run (id,event_admission_id,workflow_id,state,admission_sequence,next_node,wait_reason)
           VALUES ('legacy',1,'w','held',1,'legacy node','legacy reason');",
    ).unwrap();
    db
}

fn held(db: &Connection) -> Vec<Vec<Value>> {
    let mut stmt = db
        .prepare("SELECT * FROM run WHERE state='held' ORDER BY id")
        .unwrap();
    let columns = stmt.column_count();
    stmt.query_map([], |row| (0..columns).map(|i| row.get(i)).collect())
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn legacy_rows(db: &Connection) -> Vec<Vec<Value>> {
    [
        "SELECT * FROM workflow WHERE id='w'",
        "SELECT * FROM event WHERE source_id='s' AND event_id='old'",
        "SELECT * FROM run WHERE id='legacy'",
    ]
    .into_iter()
    .map(|sql| {
        let mut stmt = db.prepare(sql).unwrap();
        let columns = stmt.column_count();
        stmt.query_row([], |row| (0..columns).map(|i| row.get(i)).collect())
            .unwrap()
    })
    .collect()
}

fn install(db: &mut Connection, path: &Path) {
    apply(db, path, &[BASE, CANDIDATE]).unwrap();
    db.execute(
        "INSERT INTO workflow_pause_control (workflow_id) VALUES ('w')",
        [],
    )
    .unwrap();
}

fn control(db: &Connection) -> (i64, i64, i64) {
    db.query_row("SELECT paused,revision,admission_watermark FROM workflow_pause_control WHERE workflow_id='w'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap()
}

// Only this candidate CAS increments the revision; the schema does not enforce monotonicity
// against arbitrary SQL writers. The bound prevents SQLite integer promotion on overflow.
fn cas(db: &Connection, expected: i64, paused: bool) -> rusqlite::Result<usize> {
    db.execute("UPDATE workflow_pause_control SET paused=?1, revision=revision+1 WHERE workflow_id='w' AND revision=?2 AND revision < 9223372036854775807", (paused, expected))
}

// Synthetic admission, not a call to the engine admission implementation. Duplicates are
// counted only when the event insert succeeds; the caller must commit or roll back the whole tx.
fn candidate_admit(
    tx: &Transaction<'_>,
    event_id: &str,
    run_id: &str,
    sequence: i64,
) -> rusqlite::Result<bool> {
    let inserted = tx.execute("INSERT INTO event (source_id,event_id,kind,kind_version,trust,occurred,received,admission_sequence,content_hash) VALUES ('s',?1,'webhook',1,'external','new',43,?2,'hash-new') ON CONFLICT(source_id,event_id) DO NOTHING", (event_id, sequence))?;
    if inserted == 0 {
        return Ok(false);
    }
    tx.execute("INSERT INTO run (id,event_admission_id,workflow_id,definition_version,state,admission_sequence,remaining_allowance_ms) VALUES (?1,last_insert_rowid(),'w',1,'queued',?2,1000)", (run_id, sequence))?;
    let updated = tx.execute("UPDATE workflow_pause_control SET admission_watermark=admission_watermark+1 WHERE workflow_id='w' AND admission_watermark < 9223372036854775807", [])?;
    if updated != 1 {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(true)
}

#[test]
fn candidate_upgrade_reopens_idempotently_preserving_legacy_held() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = base(&path);
    let before = held(&db);
    let original_rows = legacy_rows(&db);
    assert_eq!(before.len(), 1);
    install(&mut db, &path);
    assert_eq!(held(&db), before);
    assert_eq!(legacy_rows(&db), original_rows);
    assert!(
        db.execute(
            "INSERT INTO workflow_pause_control(workflow_id) VALUES ('absent')",
            []
        )
        .is_err()
    );
    assert!(
        db.execute("UPDATE workflow_pause_control SET paused=2", [])
            .is_err()
    );
    assert!(
        db.execute("UPDATE workflow_pause_control SET revision=-1", [])
            .is_err()
    );
    assert!(
        db.execute(
            "UPDATE workflow_pause_control SET admission_watermark=-1",
            []
        )
        .is_err()
    );
    drop(db);
    let mut db = open_writer(&path).unwrap();
    apply(&mut db, &path, &[BASE, CANDIDATE]).unwrap();
    assert_eq!(version(&db), 19);
    assert_eq!(control(&db), (0, 0, 0));
    assert_eq!(held(&db), before);
    assert_eq!(legacy_rows(&db), original_rows);
    assert_eq!(
        db.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r
            .get::<_, i64>(
            0
        ))
        .unwrap(),
        0
    );
}

#[test]
fn candidate_cas_rejects_aba_and_overflow_without_changing_legacy_rows() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = base(&path);
    let before = held(&db);
    let original_rows = legacy_rows(&db);
    install(&mut db, &path);
    let reader_a = open_writer(&path).unwrap();
    let reader_b = open_writer(&path).unwrap();
    let a = control(&reader_a).1;
    let b = control(&reader_b).1;
    assert_eq!((a, b), (0, 0));
    assert_eq!(cas(&reader_a, a, true).unwrap(), 1);
    assert_eq!(cas(&reader_b, b, true).unwrap(), 0);
    assert_eq!(cas(&reader_a, 1, false).unwrap(), 1);
    assert_eq!(cas(&reader_b, b, true).unwrap(), 0);
    assert_eq!(control(&db), (0, 2, 0));
    db.execute("UPDATE workflow_pause_control SET revision=?1", [i64::MAX])
        .unwrap();
    let at_max = control(&db);
    assert_eq!(cas(&reader_b, i64::MAX, true).unwrap(), 0);
    assert_eq!(control(&db), at_max);
    assert_eq!(held(&db), before);
    assert_eq!(legacy_rows(&db), original_rows);
}

#[test]
fn candidate_admission_transaction_rolls_back_and_deduplicates() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = base(&path);
    let before = held(&db);
    let original_rows = legacy_rows(&db);
    install(&mut db, &path);
    {
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        assert!(candidate_admit(&tx, "new", "new-run", 2).unwrap());
        assert_eq!(control(&tx), (0, 0, 1));
        tx.rollback().unwrap();
    }
    assert_eq!(control(&db), (0, 0, 0));
    assert_eq!(
        db.query_row("SELECT count(*) FROM event WHERE event_id='new'", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM run WHERE id='new-run'", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    {
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        assert!(candidate_admit(&tx, "new", "new-run", 2).unwrap());
        tx.commit().unwrap();
    }
    {
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        assert!(!candidate_admit(&tx, "new", "duplicate-run", 3).unwrap());
        tx.commit().unwrap();
    }
    assert_eq!(control(&db), (0, 0, 1));
    assert_eq!(db.query_row("SELECT count(*) FROM run WHERE id='new-run' AND state='queued' AND definition_version=1", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM run WHERE id='duplicate-run'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    db.execute(
        "UPDATE workflow_pause_control SET admission_watermark=?1",
        [i64::MAX],
    )
    .unwrap();
    {
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        assert!(candidate_admit(&tx, "overflow", "overflow-run", 3).is_err());
        tx.rollback().unwrap();
    }
    assert_eq!(control(&db), (0, 0, i64::MAX));
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM event WHERE event_id='overflow'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM run WHERE id='overflow-run'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    assert_eq!(held(&db), before);
    assert_eq!(legacy_rows(&db), original_rows);
}

#[test]
fn candidate_migration_failure_uses_real_backup_and_recovery_protocol() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = base(&path);
    let before = held(&db);
    let original_rows = legacy_rows(&db);
    assert!(apply(&mut db, &path, &[BASE, CANDIDATE, FAIL]).is_err());
    assert_eq!(version(&db), 18);
    for table in ["workflow_pause_control", "partial_candidate"] {
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1",
                [table],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
    }
    assert_eq!(held(&db), before);
    assert_eq!(legacy_rows(&db), original_rows);
    let backup_path = sidecar(&path, ".pre-migration-18-to-20.db");
    let backup =
        Connection::open_with_flags(&backup_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    assert_eq!(version(&backup), 18);
    assert_eq!(held(&backup), before);
    assert_eq!(legacy_rows(&backup), original_rows);
    assert!(sidecar(&path, ".migration-in-progress").exists());
    drop(db);
    let mut reopened = open_writer(&path).unwrap();
    assert!(matches!(
        apply(&mut reopened, &path, &[BASE, CANDIDATE, FAIL]),
        Err(MigrationError::Recovery { .. })
    ));
    assert_eq!(held(&reopened), before);
    assert_eq!(legacy_rows(&reopened), original_rows);
}
