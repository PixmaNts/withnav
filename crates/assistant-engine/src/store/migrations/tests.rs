use super::*;
use crate::store::{Store, StoreError, open_writer};

mod pause_candidate_tests;
mod workflow_call;

const V1: Migration = Migration {
    version: 1,
    sql: include_str!("fixtures/001-example.sql"),
};
const V2: Migration = Migration {
    version: 2,
    sql: include_str!("fixtures/002-note.sql"),
};
const BAD: Migration = Migration {
    version: 2,
    sql: include_str!("fixtures/002-failing.sql"),
};

fn version(connection: &Connection) -> i64 {
    connection
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap()
}

#[test]
fn migration_copy_and_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = open_writer(&path).unwrap();
    apply(&mut db, &path, &[V1]).unwrap();
    db.execute("INSERT INTO example VALUES ('before upgrade')", [])
        .unwrap();
    assert!(apply(&mut db, &path, &[V1, BAD]).is_err());
    assert_eq!(version(&db), 1);
    assert!(db.prepare("SELECT partial FROM example").is_err());
    let backup_path = sidecar(&path, ".pre-migration-1-to-2.db");
    let backup =
        Connection::open_with_flags(&backup_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    assert_eq!(version(&backup), 1);
    assert_eq!(
        backup
            .query_row("SELECT value FROM example", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "before upgrade"
    );
    drop(db);
    let mut reopened = open_writer(&path).unwrap();
    assert!(matches!(
        apply(&mut reopened, &path, &[V1, V2]),
        Err(MigrationError::Recovery { .. })
    ));
    assert_eq!(version(&reopened), 1);
    assert!(matches!(
        Store::open(&path),
        Err(StoreError::Migration(MigrationError::Recovery { .. }))
    ));
}

#[test]
fn successful_upgrade_is_forward_only_and_reopen_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = open_writer(&path).unwrap();
    apply(&mut db, &path, &[V1, V2]).unwrap();
    assert_eq!(version(&db), 2);
    assert!(!sidecar(&path, ".migration-in-progress").exists());
    drop(db);
    let mut db = open_writer(&path).unwrap();
    apply(&mut db, &path, &[V1, V2]).unwrap();
    assert_eq!(version(&db), 2);
    assert!(matches!(
        apply(&mut db, &path, &[V1]),
        Err(MigrationError::Newer {
            found: 2,
            supported: 1
        })
    ));
}

#[test]
fn newer_database_refused_by_store_without_backup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let db = open_writer(&path).unwrap();
    db.pragma_update(None, "user_version", 99).unwrap();
    drop(db);
    assert!(matches!(
        Store::open(&path),
        Err(StoreError::Migration(MigrationError::Newer {
            found: 99,
            supported
        })) if supported == MIGRATIONS.last().unwrap().version
    ));
    assert!(!sidecar(&path, ".migration-in-progress").exists());
    assert!(!sidecar(&path, ".pre-migration-99-to-9.db").exists());
}

#[test]
fn existing_backup_is_never_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let backup = sidecar(&path, ".pre-migration-0-to-1.db");
    fs::write(&backup, b"keep").unwrap();
    let mut db = open_writer(&path).unwrap();
    assert!(matches!(
        apply(&mut db, &path, &[V1]),
        Err(MigrationError::File { .. })
    ));
    assert_eq!(fs::read(backup).unwrap(), b"keep");
    assert_eq!(version(&db), 0);
    assert!(!sidecar(&path, ".migration-in-progress").exists());
}

#[test]
fn killed_upgrade_keeps_backup_and_refuses_restart() {
    use std::{
        process::{Command, Stdio},
        thread,
        time::{Duration, Instant},
    };
    const CHILD: &str = "BOSCO_MIGRATION_KILL_CHILD";
    if let Some(path) = std::env::var_os(CHILD) {
        let path = PathBuf::from(path);
        let mut db = open_writer(&path).unwrap();
        apply_with_before_commit(&mut db, &path, &[V1, V2], || {
            fs::write(sidecar(&path, ".kill-ready"), b"ready").unwrap();
            let mut input = String::new();
            std::io::stdin().read_line(&mut input).unwrap();
        })
        .unwrap();
        return;
    }
    struct ChildGuard(std::process::Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = open_writer(&path).unwrap();
    apply(&mut db, &path, &[V1]).unwrap();
    db.execute("INSERT INTO example VALUES ('survives')", [])
        .unwrap();
    drop(db);
    let child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "store::migrations::tests::killed_upgrade_keeps_backup_and_refuses_restart",
            "--nocapture",
        ])
        .env(CHILD, &path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut child = ChildGuard(child);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !sidecar(&path, ".kill-ready").exists() {
        assert!(
            child.0.try_wait().unwrap().is_none(),
            "upgrade exited before kill point"
        );
        assert!(
            Instant::now() < deadline,
            "upgrade did not reach kill point"
        );
        thread::sleep(Duration::from_millis(10));
    }
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    let mut db = open_writer(&path).unwrap();
    assert_eq!(version(&db), 1);
    assert!(db.prepare("SELECT note FROM example").is_err());
    assert!(matches!(
        apply(&mut db, &path, &[V1, V2]),
        Err(MigrationError::Recovery { .. })
    ));
    let backup = Connection::open_with_flags(
        sidecar(&path, ".pre-migration-1-to-2.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    assert_eq!(
        backup
            .query_row("SELECT value FROM example", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "survives"
    );
    assert_eq!(version(&backup), 1);
    drop(backup);
    fs::remove_file(sidecar(&path, ".migration-in-progress")).unwrap();
    fs::rename(
        sidecar(&path, ".pre-migration-1-to-2.db"),
        dir.path().join("retained.db"),
    )
    .unwrap();
    apply(&mut db, &path, &[V1, V2]).unwrap();
    assert_eq!(version(&db), 2);
    assert_eq!(
        db.query_row("SELECT value FROM example", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "survives"
    );
}

#[test]
fn multiple_migrations_roll_back_as_one_transaction() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = open_writer(&path).unwrap();
    assert!(apply(&mut db, &path, &[V1, BAD]).is_err());
    assert_eq!(version(&db), 0);
    assert!(db.prepare("SELECT * FROM example").is_err());
}

#[test]
fn migration_cannot_end_or_replace_transaction() {
    for sql in [
        "COMMIT; CREATE TABLE escaped (id INTEGER);",
        "ROLLBACK;",
        "SAVEPOINT nested;",
        "PRAGMA user_version=99;",
        "PRAGMA foreign_keys=OFF;",
        "ATTACH 'a' || '.db' AS other;",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("engine.db");
        let mut db = open_writer(&path).unwrap();
        assert!(apply(&mut db, &path, &[Migration { version: 1, sql }]).is_err());
        assert_eq!(version(&db), 0);
        assert!(db.prepare("SELECT * FROM escaped").is_err());
    }
}

#[test]
fn pre_migration_backup_includes_uncheckpointed_wal() {
    use std::{
        process::{Command, Stdio},
        thread,
        time::{Duration, Instant},
    };
    const CHILD: &str = "BOSCO_MIGRATION_WAL_CHILD";
    if let Some(path) = std::env::var_os(CHILD) {
        let path = PathBuf::from(path);
        let db = open_writer(&path).unwrap();
        db.execute_batch("PRAGMA wal_autocheckpoint=0; CREATE TABLE example (value TEXT NOT NULL); PRAGMA user_version=1; PRAGMA wal_checkpoint(TRUNCATE);").unwrap();
        db.execute("INSERT INTO example VALUES ('only in wal')", [])
            .unwrap();
        fs::write(sidecar(&path, ".ready"), b"ready").unwrap();
        let mut input = String::new();
        std::io::stdin().read_line(&mut input).unwrap();
        return;
    }
    struct Fixture(std::process::Child);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "store::migrations::tests::pre_migration_backup_includes_uncheckpointed_wal",
            "--nocapture",
        ])
        .env(CHILD, &path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut child = Fixture(child);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !sidecar(&path, ".ready").exists() {
        assert!(
            child.0.try_wait().unwrap().is_none(),
            "fixture exited before creating WAL"
        );
        assert!(Instant::now() < deadline, "fixture did not start");
        thread::sleep(Duration::from_millis(10));
    }
    assert!(fs::metadata(sidecar(&path, "-wal")).unwrap().len() > 32);
    let raw = dir.path().join("raw-main.db");
    fs::copy(&path, &raw).unwrap();
    let raw_db = Connection::open(&raw).unwrap();
    assert_eq!(
        raw_db
            .query_row("SELECT count(*) FROM example", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    drop(raw_db);
    let mut db = open_writer(&path).unwrap();
    apply(&mut db, &path, &[V1, V2]).unwrap();
    let copy = Connection::open_with_flags(
        sidecar(&path, ".pre-migration-1-to-2.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    assert_eq!(version(&copy), 1);
    assert_eq!(
        copy.query_row("SELECT value FROM example", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "only in wal"
    );
}

/// The engine schema an empty file reaches through `Store::open`, the only production entry.
#[test]
fn store_opens_a_fresh_file_at_the_latest_registered_schema() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let latest = MIGRATIONS.last().map(|m| m.version).unwrap();
    assert_eq!(latest, 40);
    assert_eq!(latest, MIGRATIONS.len() as i64);
    let store = Store::open(&path).unwrap();
    let tables = [
        "definition_version",
        "workflow",
        "workflow_call",
        "nested_call",
        "workflow_call_output_contract",
        "setting",
        "event",
        "run",
        "task",
        "node_result",
        "effect",
        "effect_checkpoint",
        "card",
        "dispatcher_reservation",
        "waiting_task_key",
        "task_auto_start",
        "task_result_request",
        "task_dependency",
        "seen_key",
        "change_log",
        "run_erasure",
        "run_end_seen",
        "retention_pass",
    ];
    let (found, missing, finished_index, violations) = store
        .read(|tx| {
            let found: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
            let mut missing = Vec::new();
            for table in tables {
                let present: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1)",
                    [table],
                    |r| r.get(0),
                )?;
                if !present {
                    missing.push(table);
                }
            }
            let finished_index: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='index' AND name='run_by_finished_sequence')",
                [],
                |r| r.get(0),
            )?;
            let violations: i64 =
                tx.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
                    r.get(0)
                })?;
            Ok((found, missing, finished_index, violations))
        })
        .unwrap();
    assert_eq!(found, latest);
    assert!(missing.is_empty(), "missing tables: {missing:?}");
    assert!(finished_index, "missing run_by_finished_sequence index");
    assert_eq!(violations, 0);
    assert!(!sidecar(&path, ".migration-in-progress").exists());
    store.close();
    // A second start finds the latest version and changes nothing.
    let store = Store::open(&path).unwrap();
    let again: i64 = store
        .read(|tx| tx.pragma_query_value(None, "user_version", |r| r.get(0)))
        .unwrap();
    assert_eq!(again, latest);
    assert!(!sidecar(&path, &format!(".pre-migration-{latest}-to-{latest}.db")).exists());
}

// Given a database at version 10 holding the old demonstration change (no proposed version)
//   with its pending card, and a run with a pending and a withdrawn step card
// When it is upgraded to the latest version
// Then the change and its card are gone, the step cards are kept, the withdrawn one gives no
//   reason (none was recorded before version 12), and no foreign key is broken
#[test]
fn the_old_demonstration_change_is_dropped_on_upgrade() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = open_writer(&path).unwrap();
    let ten = MIGRATIONS
        .iter()
        .position(|m| m.version == 10)
        .expect("migration 10 is registered");
    apply(&mut db, &path, &MIGRATIONS[..=ten]).unwrap();
    let binding = "0".repeat(64);
    db.execute_batch(&format!(
        r#"
        INSERT INTO definition_version VALUES ('workflow', 'wf', 1, 'fixture', '{{}}');
        INSERT INTO workflow (id, mode, state, active_version) VALUES ('wf', 'parallel', 'enabled', 1);
        INSERT INTO run (id, workflow_id, definition_version, state, admission_sequence, remaining_allowance_ms)
          VALUES ('run', 'wf', 1, 'waiting', 1, 180000);
        INSERT INTO definition_change (id, target_kind, target_id, base_version, proposed_hash, proposed_definition)
          VALUES ('demo-change-edf', 'workflow', 'demo-factures-edf', NULL, 'hash', '{{"demo":true}}');
        INSERT INTO card (id, request_id, change_id, binding, request, options, urgent, state, created_at, expires_at)
          VALUES ('demo-card-edf', 'demo-request-edf', 'demo-change-edf', '{binding}', '{{}}', '["Activer"]', 0, 'pending', 1, 2);
        INSERT INTO card (id, request_id, run_id, node_id, iteration, binding, request, options, urgent, state, created_at, expires_at)
          VALUES ('step', 'step-request', 'run', 'confirm', 0, '{binding}', '{{}}', '["pay"]', 0, 'pending', 1, 2),
                 ('gone', 'gone-request', 'run', 'confirm', 1, '{binding}', '{{}}', '["pay"]', 0, 'withdrawn', 1, 2);
        "#
    ))
    .unwrap();
    apply(&mut db, &path, MIGRATIONS).unwrap();
    assert_eq!(version(&db), MIGRATIONS.last().unwrap().version);
    let count = |sql: &str| -> i64 { db.query_row(sql, [], |r| r.get(0)).unwrap() };
    assert_eq!(count("SELECT COUNT(*) FROM definition_change"), 0);
    assert_eq!(
        count("SELECT COUNT(*) FROM card WHERE change_id IS NOT NULL"),
        0
    );
    assert_eq!(count("SELECT COUNT(*) FROM card"), 2);
    assert_eq!(
        count("SELECT COUNT(*) FROM card_withdrawal WHERE card_id='gone'"),
        0
    );
    let violations: Vec<String> = db
        .prepare("PRAGMA foreign_key_check")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(violations.is_empty(), "{violations:?}");
}

// Given a database at version 11 holding change cards withdrawn before version 12: one replaced by
//   a newer proposal, one withdrawn because its workflow appeared (stale base), one because its
//   stored version no longer validated, and a withdrawn step card
// When it is upgraded to version 12
// Then only the replaced card gets a reason, `replaced`; the others keep none, since version 11
//   did not record why, and no foreign key is broken
#[test]
fn version_12_records_only_the_withdrawal_reason_it_can_know() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = open_writer(&path).unwrap();
    let eleven = MIGRATIONS
        .iter()
        .position(|m| m.version == 11)
        .expect("migration 11 is registered");
    apply(&mut db, &path, &MIGRATIONS[..=eleven]).unwrap();
    let binding = "0".repeat(64);
    let hash = "a".repeat(64);
    let mut sql = String::from(
        "INSERT INTO definition_version VALUES ('workflow', 'wf', 1, 'fixture', '{}');
         INSERT INTO workflow (id, mode, state, active_version) VALUES ('wf', 'parallel', 'enabled', 1);
         INSERT INTO run (id, workflow_id, definition_version, state, admission_sequence, remaining_allowance_ms)
           VALUES ('run', 'wf', 1, 'waiting', 1, 180000);",
    );
    for (n, target) in ["new", "old", "stale", "invalid"].iter().enumerate() {
        sql.push_str(&format!(
            "INSERT INTO definition_version VALUES ('workflow', '{target}', 1, '{hash}', '{{}}');
             INSERT INTO definition_change (id, target_kind, target_id, base_version, proposed_version, proposed_hash)
               VALUES ('change-{target}', 'workflow', '{target}', NULL, 1, '{hash}');
             INSERT INTO card (id, request_id, change_id, binding, request, options, urgent, state, created_at, expires_at)
               VALUES ('card-{target}', 'request-{n}', 'change-{target}', '{binding}', '{{}}', '[\"approve\"]', 0, '{state}', 1, 2);",
            state = if *target == "new" { "pending" } else { "withdrawn" },
        ));
    }
    sql.push_str(&format!(
        "UPDATE card SET replaced_by='card-new' WHERE id='card-old';
         INSERT INTO card (id, request_id, run_id, node_id, iteration, binding, request, options, urgent, state, created_at, expires_at)
           VALUES ('step', 'step-request', 'run', 'confirm', 0, '{binding}', '{{}}', '[\"pay\"]', 0, 'withdrawn', 1, 2);"
    ));
    db.execute_batch(&sql).unwrap();
    let twelve = MIGRATIONS
        .iter()
        .position(|m| m.version == 12)
        .expect("migration 12 is registered");
    apply(&mut db, &path, &MIGRATIONS[..=twelve]).unwrap();
    let reasons: Vec<(String, String)> = db
        .prepare("SELECT card_id, reason FROM card_withdrawal ORDER BY card_id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(reasons, [("card-old".to_owned(), "replaced".to_owned())]);
    let violations: Vec<String> = db
        .prepare("PRAGMA foreign_key_check")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(violations.is_empty(), "{violations:?}");
}

fn rows(db: &Connection, sql: &str) -> Vec<Vec<rusqlite::types::Value>> {
    let mut statement = db.prepare(sql).unwrap();
    let columns = statement.column_count();
    statement
        .query_map([], |row| (0..columns).map(|i| row.get(i)).collect())
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn legacy_pause_rows(db: &Connection) -> Vec<Vec<Vec<rusqlite::types::Value>>> {
    [
        "SELECT * FROM workflow ORDER BY id",
        "SELECT * FROM source ORDER BY id",
        "SELECT * FROM event ORDER BY admission_id",
        "SELECT * FROM run ORDER BY id",
    ]
    .into_iter()
    .map(|sql| rows(db, sql))
    .collect()
}

// Given a home at version 18 holding a webhook event, a legacy held run without a version and a
//   queued run
// When the registered upgrade runs, then runs again after a reopen
// Then version 19 adds only the empty pause table, every earlier row is byte-identical, the
//   pre-upgrade backup still reads as version 18 with the same rows, the second run changes
//   nothing, and no foreign key is broken
#[test]
fn version_19_adds_an_empty_pause_table_and_keeps_every_earlier_row() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = open_writer(&path).unwrap();
    let eighteen = MIGRATIONS
        .iter()
        .position(|m| m.version == 18)
        .expect("migration 18 is registered");
    let nineteen = MIGRATIONS
        .iter()
        .position(|m| m.version == 19)
        .expect("migration 19 is registered");
    assert_eq!(MIGRATIONS[nineteen].version, 19);
    apply(&mut db, &path, &MIGRATIONS[..=eighteen]).unwrap();
    db.execute_batch(
        "INSERT INTO definition_version VALUES ('workflow', 'w', 1, 'hash', '{}');
         INSERT INTO workflow (id, mode, state, active_version) VALUES ('w', 'parallel', 'enabled', 1);
         INSERT INTO source (id, kind) VALUES ('webhook', 'webhook');
         INSERT INTO event (source_id,event_id,kind,kind_version,trust,occurred,received,admission_sequence,content_hash,payload)
           VALUES ('webhook','old','webhook.wake',1,'external','old',42,1,'hash-old','{}');
         INSERT INTO run (id,event_admission_id,workflow_id,state,admission_sequence)
           VALUES ('legacy-held',1,'w','held',1);
         INSERT INTO run (id,workflow_id,definition_version,state,admission_sequence,remaining_allowance_ms)
           VALUES ('queued',  'w',1,'queued',2,1000);",
    )
    .unwrap();
    let before = legacy_pause_rows(&db);

    apply(&mut db, &path, &MIGRATIONS[..=nineteen]).unwrap();
    assert_eq!(version(&db), 19);
    assert_eq!(legacy_pause_rows(&db), before);
    assert_eq!(
        db.query_row("SELECT count(*) FROM workflow_pause_control", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    let backup_path = sidecar(&path, ".pre-migration-18-to-19.db");
    let backup =
        Connection::open_with_flags(&backup_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    assert_eq!(version(&backup), 18);
    assert_eq!(legacy_pause_rows(&backup), before);
    assert!(
        backup
            .prepare("SELECT 1 FROM workflow_pause_control")
            .is_err()
    );
    assert!(!sidecar(&path, ".migration-in-progress").exists());

    drop(db);
    let mut reopened = open_writer(&path).unwrap();
    apply(&mut reopened, &path, &MIGRATIONS[..=nineteen]).unwrap();
    assert_eq!(version(&reopened), 19);
    assert_eq!(legacy_pause_rows(&reopened), before);
    assert!(!sidecar(&path, ".migration-in-progress").exists());
    let violations: Vec<String> = reopened
        .prepare("PRAGMA foreign_key_check")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(violations.is_empty(), "{violations:?}");
    for refused in [
        "INSERT INTO workflow_pause_control(workflow_id) VALUES ('absent')",
        "INSERT INTO workflow_pause_control(workflow_id,paused) VALUES ('w',2)",
        "INSERT INTO workflow_pause_control(workflow_id,revision) VALUES ('w',-1)",
        "INSERT INTO workflow_pause_control(workflow_id,admission_watermark) VALUES ('w',-1)",
    ] {
        assert!(reopened.execute(refused, []).is_err(), "{refused}");
    }
}

// Given a home at version 19 holding a workflow task marked as outside text and its rows
// When the registered upgrade runs, then runs again after a reopen
// Then version 20 adds only the empty automatic-start table, every earlier row is
//   byte-identical, the pre-upgrade backup still reads as version 19 with the same rows, the
//   second run changes nothing, no foreign key is broken, and the new table refuses an absent
//   task, a non-text id and a duplicate
#[test]
fn version_20_adds_an_empty_auto_start_table_and_keeps_every_earlier_row() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = open_writer(&path).unwrap();
    let nineteen = MIGRATIONS
        .iter()
        .position(|m| m.version == 19)
        .expect("migration 19 is registered");
    let twenty = MIGRATIONS
        .iter()
        .position(|m| m.version == 20)
        .expect("migration 20 is registered");
    apply(&mut db, &path, &MIGRATIONS[..=nineteen]).unwrap();
    db.execute_batch(
        "INSERT INTO definition_version VALUES ('workflow', 'w', 1, 'hash', '{}');
         INSERT INTO workflow (id, mode, state, active_version) VALUES ('w', 'parallel', 'enabled', 1);
         INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,creator_id,required_rights,evidence)
           VALUES ('legacy-task','Facture','','task','factures','todo','persona','shopper','workflow','budget','[]','[]');
         INSERT INTO task_external_text(task_id) VALUES ('legacy-task');",
    )
    .unwrap();
    let snapshot = |db: &Connection| {
        [
            rows(db, "SELECT * FROM workflow ORDER BY id"),
            rows(db, "SELECT * FROM task ORDER BY id"),
            rows(db, "SELECT * FROM task_external_text ORDER BY task_id"),
        ]
    };
    let before = snapshot(&db);

    apply(&mut db, &path, &MIGRATIONS[..=twenty]).unwrap();
    assert_eq!(version(&db), 20);
    assert_eq!(snapshot(&db), before);
    assert_eq!(
        db.query_row("SELECT count(*) FROM task_auto_start", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    let backup_path = sidecar(&path, ".pre-migration-19-to-20.db");
    let backup =
        Connection::open_with_flags(&backup_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    assert_eq!(version(&backup), 19);
    assert_eq!(snapshot(&backup), before);
    assert!(backup.prepare("SELECT 1 FROM task_auto_start").is_err());
    assert!(!sidecar(&path, ".migration-in-progress").exists());

    drop(db);
    let mut reopened = open_writer(&path).unwrap();
    apply(&mut reopened, &path, &MIGRATIONS[..=twenty]).unwrap();
    assert_eq!(version(&reopened), 20);
    assert_eq!(snapshot(&reopened), before);
    assert!(!sidecar(&path, ".migration-in-progress").exists());
    let violations: Vec<String> = reopened
        .prepare("PRAGMA foreign_key_check")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(violations.is_empty(), "{violations:?}");
    for refused in [
        "INSERT INTO task_auto_start(task_id) VALUES ('absent')",
        "INSERT INTO task_auto_start(task_id) VALUES (1)",
    ] {
        assert!(reopened.execute(refused, []).is_err(), "{refused}");
    }
    reopened
        .execute(
            "INSERT INTO task_auto_start(task_id) VALUES ('legacy-task')",
            [],
        )
        .unwrap();
    assert!(
        reopened
            .execute(
                "INSERT INTO task_auto_start(task_id) VALUES ('legacy-task')",
                [],
            )
            .is_err()
    );
}

// Given a fresh home and a version 19 home holding one task
// When each upgrades through the registered migrations
// Then both reach version 20, and the existing task gained no automatic-start mark: the
//   migration only adds the empty side table
#[test]
fn an_upgrade_to_auto_start_schema_adds_no_mark_to_existing_tasks() {
    for old in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        let mut db = open_writer(&path).unwrap();
        let twenty = MIGRATIONS
            .iter()
            .position(|m| m.version == 20)
            .expect("migration 20 is registered");
        if old {
            apply(&mut db, &path, &MIGRATIONS[..19]).unwrap();
            assert_eq!(version(&db), 19);
            db.execute_batch(
                "INSERT INTO task(id,title,description,kind,category,state,assignee_kind,creator_kind,required_rights,evidence) VALUES('t','é','','task','test','todo','owner','owner','[]','[]')",
            )
            .unwrap();
        }
        apply(&mut db, &path, &MIGRATIONS[..=twenty]).unwrap();
        assert_eq!(version(&db), 20);
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM task WHERE title='é' AND NOT EXISTS(SELECT 1 FROM task_auto_start)",
                [],
                |r| r.get::<_, bool>(0)
            )
            .unwrap(),
            old
        );
    }
}

// Given a home at version 20 holding a workflow, its task marks and a legacy task
// When the registered upgrade runs, then runs again after a reopen
// Then version 21 adds only the empty seen-key table, every earlier row is byte-identical, the
//   pre-upgrade backup still reads as version 20 with the same rows, the second run changes
//   nothing, no foreign key is broken, and the new table refuses a duplicate and non-text values
#[test]
fn version_21_adds_an_empty_seen_key_table_and_keeps_every_earlier_row() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = open_writer(&path).unwrap();
    let twenty = MIGRATIONS
        .iter()
        .position(|m| m.version == 20)
        .expect("migration 20 is registered");
    let twenty_one = MIGRATIONS
        .iter()
        .position(|m| m.version == 21)
        .expect("migration 21 is registered");
    assert_eq!(MIGRATIONS[twenty_one].version, 21);
    apply(&mut db, &path, &MIGRATIONS[..=twenty]).unwrap();
    db.execute_batch(
        "INSERT INTO definition_version VALUES ('workflow', 'w', 1, 'hash', '{}');
         INSERT INTO workflow (id, mode, state, active_version) VALUES ('w', 'parallel', 'enabled', 1);
         INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,creator_id,required_rights,evidence)
           VALUES ('legacy-task','Facture','','task','factures','todo','persona','shopper','workflow','budget','[]','[]');
         INSERT INTO task_external_text(task_id) VALUES ('legacy-task');
         INSERT INTO task_auto_start(task_id) VALUES ('legacy-task');",
    )
    .unwrap();
    let snapshot = |db: &Connection| {
        [
            rows(db, "SELECT * FROM workflow ORDER BY id"),
            rows(db, "SELECT * FROM task ORDER BY id"),
            rows(db, "SELECT * FROM task_external_text ORDER BY task_id"),
            rows(db, "SELECT * FROM task_auto_start ORDER BY task_id"),
        ]
    };
    let before = snapshot(&db);

    apply(&mut db, &path, &MIGRATIONS[..=twenty_one]).unwrap();
    assert_eq!(version(&db), 21);
    assert_eq!(snapshot(&db), before);
    assert_eq!(
        db.query_row("SELECT count(*) FROM seen_key", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    let backup_path = sidecar(&path, ".pre-migration-20-to-21.db");
    let backup =
        Connection::open_with_flags(&backup_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    assert_eq!(version(&backup), 20);
    assert_eq!(snapshot(&backup), before);
    assert!(backup.prepare("SELECT 1 FROM seen_key").is_err());
    assert!(!sidecar(&path, ".migration-in-progress").exists());

    drop(db);
    let mut reopened = open_writer(&path).unwrap();
    apply(&mut reopened, &path, &MIGRATIONS[..=twenty_one]).unwrap();
    assert_eq!(version(&reopened), 21);
    assert_eq!(snapshot(&reopened), before);
    assert!(!sidecar(&path, ".migration-in-progress").exists());
    let violations: Vec<String> = reopened
        .prepare("PRAGMA foreign_key_check")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(violations.is_empty(), "{violations:?}");
    reopened
        .execute(
            "INSERT INTO seen_key (workflow_id,set_name,key,added_at,run_id)
             VALUES ('w','offers','https://a','2026-01-01T00:00:00Z','run-1')",
            [],
        )
        .unwrap();
    for refused in [
        "INSERT INTO seen_key (workflow_id,set_name,key,added_at,run_id)
         VALUES ('w','offers','https://a','2026-01-01T00:00:00Z','run-2')",
        "INSERT INTO seen_key (seq,workflow_id,set_name,key,added_at,run_id)
         VALUES ('not-an-integer','w','offers','https://b','2026-01-01T00:00:00Z','run-2')",
    ] {
        assert!(reopened.execute(refused, []).is_err(), "{refused}");
    }
}

// Given a home at version 21 holding a workflow, a running run, a finished run with its
//   finished sequence and a run with none
// When the registered upgrade runs, then runs again after a reopen
// Then version 22 adds only the partial index on finished_sequence, every earlier row is
//   byte-identical, the pre-upgrade backup still reads as version 21 with the same rows, the
//   second run changes nothing, no foreign key is broken, and the index serves the finished-run
//   read and the MAX lookup
#[test]
fn version_22_adds_the_finished_sequence_index_and_keeps_every_earlier_row() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = open_writer(&path).unwrap();
    let twenty_one = MIGRATIONS
        .iter()
        .position(|m| m.version == 21)
        .expect("migration 21 is registered");
    let twenty_two = MIGRATIONS
        .iter()
        .position(|m| m.version == 22)
        .expect("migration 22 is registered");
    assert_eq!(MIGRATIONS[twenty_two].version, 22);
    apply(&mut db, &path, &MIGRATIONS[..=twenty_one]).unwrap();
    db.execute_batch(
        "INSERT INTO definition_version VALUES ('workflow', 'w', 1, 'hash', '{}');
         INSERT INTO workflow (id, mode, state, active_version) VALUES ('w', 'parallel', 'enabled', 1);
         INSERT INTO run (id, workflow_id, definition_version, state, admission_sequence, remaining_allowance_ms)
           VALUES ('running', 'w', 1, 'running', 1, 180000),
                  ('done', 'w', 1, 'succeeded', 2, 180000),
                  ('failed', 'w', 1, 'failed', 3, 180000);
         UPDATE run SET finished_at=10, finished_sequence=1, failure_cause='failure' WHERE id='failed';
         UPDATE run SET finished_at=11, finished_sequence=2 WHERE id='done';",
    )
    .unwrap();
    let snapshot = |db: &Connection| {
        [
            rows(db, "SELECT * FROM workflow ORDER BY id"),
            rows(db, "SELECT * FROM run ORDER BY id"),
        ]
    };
    let before = snapshot(&db);
    let index_exists = |db: &Connection| -> bool {
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='index' AND name='run_by_finished_sequence')",
            [],
            |r| r.get(0),
        )
        .unwrap()
    };
    assert!(!index_exists(&db));

    apply(&mut db, &path, &MIGRATIONS[..=twenty_two]).unwrap();
    assert_eq!(version(&db), 22);
    assert_eq!(snapshot(&db), before);
    assert!(index_exists(&db));
    let backup_path = sidecar(&path, ".pre-migration-21-to-22.db");
    let backup =
        Connection::open_with_flags(&backup_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    assert_eq!(version(&backup), 21);
    assert_eq!(snapshot(&backup), before);
    assert!(!index_exists(&backup));
    assert!(!sidecar(&path, ".migration-in-progress").exists());

    drop(db);
    let mut reopened = open_writer(&path).unwrap();
    apply(&mut reopened, &path, &MIGRATIONS[..=twenty_two]).unwrap();
    assert_eq!(version(&reopened), 22);
    assert_eq!(snapshot(&reopened), before);
    assert!(!sidecar(&path, ".migration-in-progress").exists());
    let violations: Vec<String> = reopened
        .prepare("PRAGMA foreign_key_check")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(violations.is_empty(), "{violations:?}");
    for sql in [
        "EXPLAIN QUERY PLAN SELECT id FROM run WHERE finished_sequence IS NOT NULL AND (1 IS NULL OR finished_sequence>1) ORDER BY finished_sequence ASC LIMIT 10",
        "EXPLAIN QUERY PLAN SELECT MAX(finished_sequence) FROM run WHERE finished_sequence IS NOT NULL",
    ] {
        let plan = reopened
            .prepare(sql)
            .unwrap()
            .query_map([], |r| r.get::<_, String>(3))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert!(
            plan.iter()
                .any(|row| row.contains("run_by_finished_sequence")),
            "{sql}: {plan:?}"
        );
    }
}

// Given a database migrated to version 21 holding a key-value entry
// When the migrations through version 22 are applied
// Then the version is 22 and the entry is unchanged
#[test]
fn version_22_keeps_kv_entries_through_the_upgrade() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = open_writer(&path).unwrap();
    let twenty_two = MIGRATIONS
        .iter()
        .position(|m| m.version == 22)
        .expect("migration 22 is registered");
    apply(&mut db, &path, &MIGRATIONS[..21]).unwrap();
    assert_eq!(version(&db), 21);
    db.execute(
        "INSERT INTO kv_entry(owner_kind,owner_id,key,size,value) VALUES ('workflow','x','k',1,'z')",
        [],
    )
    .unwrap();
    apply(&mut db, &path, &MIGRATIONS[..=twenty_two]).unwrap();
    assert_eq!(version(&db), 22);
    assert_eq!(
        db.query_row("SELECT value FROM kv_entry WHERE key='k'", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "z"
    );
}

// Given a home at version 22 holding a workflow, its task marks and a legacy task
// When the registered upgrade runs, then runs again after a reopen
// Then version 23 adds only the empty result-request table, every earlier row is
//   byte-identical, the pre-upgrade backup still reads as version 22 with the same rows, the
//   second run changes nothing, no foreign key is broken, and the new table refuses an absent
//   task, a non-text id and a duplicate
#[test]
fn version_23_adds_an_empty_result_request_table_and_keeps_every_earlier_row() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = open_writer(&path).unwrap();
    let twenty_two = MIGRATIONS
        .iter()
        .position(|m| m.version == 22)
        .expect("migration 22 is registered");
    let twenty_three = MIGRATIONS
        .iter()
        .position(|m| m.version == 23)
        .expect("migration 23 is registered");
    assert_eq!(MIGRATIONS[twenty_three].version, 23);
    apply(&mut db, &path, &MIGRATIONS[..=twenty_two]).unwrap();
    db.execute_batch(
        "INSERT INTO definition_version VALUES ('workflow', 'w', 1, 'hash', '{}');
         INSERT INTO workflow (id, mode, state, active_version) VALUES ('w', 'parallel', 'enabled', 1);
         INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,creator_id,required_rights,evidence)
           VALUES ('legacy-task','Facture','','task','factures','todo','persona','shopper','workflow','budget','[]','[]');
         INSERT INTO task_external_text(task_id) VALUES ('legacy-task');
         INSERT INTO task_auto_start(task_id) VALUES ('legacy-task');",
    )
    .unwrap();
    let snapshot = |db: &Connection| {
        [
            rows(db, "SELECT * FROM workflow ORDER BY id"),
            rows(db, "SELECT * FROM task ORDER BY id"),
            rows(db, "SELECT * FROM task_external_text ORDER BY task_id"),
            rows(db, "SELECT * FROM task_auto_start ORDER BY task_id"),
        ]
    };
    let before = snapshot(&db);

    apply(&mut db, &path, &MIGRATIONS[..=twenty_three]).unwrap();
    assert_eq!(version(&db), 23);
    assert_eq!(snapshot(&db), before);
    assert_eq!(
        db.query_row("SELECT count(*) FROM task_result_request", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    let backup_path = sidecar(&path, ".pre-migration-22-to-23.db");
    let backup =
        Connection::open_with_flags(&backup_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    assert_eq!(version(&backup), 22);
    assert_eq!(snapshot(&backup), before);
    assert!(backup.prepare("SELECT 1 FROM task_result_request").is_err());
    assert!(!sidecar(&path, ".migration-in-progress").exists());

    drop(db);
    let mut reopened = open_writer(&path).unwrap();
    apply(&mut reopened, &path, &MIGRATIONS[..=twenty_three]).unwrap();
    assert_eq!(version(&reopened), 23);
    assert_eq!(snapshot(&reopened), before);
    assert!(!sidecar(&path, ".migration-in-progress").exists());
    let violations: Vec<String> = reopened
        .prepare("PRAGMA foreign_key_check")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(violations.is_empty(), "{violations:?}");
    for refused in [
        "INSERT INTO task_result_request(task_id) VALUES ('absent')",
        "INSERT INTO task_result_request(task_id) VALUES (1)",
    ] {
        assert!(reopened.execute(refused, []).is_err(), "{refused}");
    }
    reopened
        .execute(
            "INSERT INTO task_result_request(task_id) VALUES ('legacy-task')",
            [],
        )
        .unwrap();
    assert!(
        reopened
            .execute(
                "INSERT INTO task_result_request(task_id) VALUES ('legacy-task')",
                [],
            )
            .is_err()
    );
}

// Given a home at version 23 holding a workflow, its task marks and two legacy tasks
// When the registered upgrade runs, then runs again after a reopen
// Then version 24 adds only the empty dependency table, every earlier row is byte-identical,
//   the pre-upgrade backup still reads as version 23 with the same rows, the second run changes
//   nothing, no foreign key is broken, and the new table refuses an absent task, a self-reference,
//   a duplicate and non-text ids
#[test]
fn version_24_adds_an_empty_dependency_table_and_keeps_every_earlier_row() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = open_writer(&path).unwrap();
    let twenty_three = MIGRATIONS
        .iter()
        .position(|m| m.version == 23)
        .expect("migration 23 is registered");
    let twenty_four = MIGRATIONS
        .iter()
        .position(|m| m.version == 24)
        .expect("migration 24 is registered");
    assert_eq!(MIGRATIONS[twenty_four].version, 24);
    apply(&mut db, &path, &MIGRATIONS[..=twenty_three]).unwrap();
    db.execute_batch(
        "INSERT INTO definition_version VALUES ('workflow', 'w', 1, 'hash', '{}');
         INSERT INTO workflow (id, mode, state, active_version) VALUES ('w', 'parallel', 'enabled', 1);
         INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,creator_id,required_rights,evidence)
           VALUES ('legacy-task','Facture','','task','factures','todo','persona','shopper','workflow','budget','[]','[]'),
                  ('earlier-task','Devis','','task','factures','todo','persona','shopper','workflow','budget','[]','[]');
         INSERT INTO task_external_text(task_id) VALUES ('legacy-task');
         INSERT INTO task_auto_start(task_id) VALUES ('legacy-task');
         INSERT INTO task_result_request(task_id) VALUES ('legacy-task');",
    )
    .unwrap();
    let snapshot = |db: &Connection| {
        [
            rows(db, "SELECT * FROM workflow ORDER BY id"),
            rows(db, "SELECT * FROM task ORDER BY id"),
            rows(db, "SELECT * FROM task_external_text ORDER BY task_id"),
            rows(db, "SELECT * FROM task_auto_start ORDER BY task_id"),
            rows(db, "SELECT * FROM task_result_request ORDER BY task_id"),
        ]
    };
    let before = snapshot(&db);

    apply(&mut db, &path, &MIGRATIONS[..=twenty_four]).unwrap();
    assert_eq!(version(&db), 24);
    assert_eq!(snapshot(&db), before);
    assert_eq!(
        db.query_row("SELECT count(*) FROM task_dependency", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    let backup_path = sidecar(&path, ".pre-migration-23-to-24.db");
    let backup =
        Connection::open_with_flags(&backup_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    assert_eq!(version(&backup), 23);
    assert_eq!(snapshot(&backup), before);
    assert!(backup.prepare("SELECT 1 FROM task_dependency").is_err());
    assert!(!sidecar(&path, ".migration-in-progress").exists());

    drop(db);
    let mut reopened = open_writer(&path).unwrap();
    apply(&mut reopened, &path, &MIGRATIONS[..=twenty_four]).unwrap();
    assert_eq!(version(&reopened), 24);
    assert_eq!(snapshot(&reopened), before);
    assert!(!sidecar(&path, ".migration-in-progress").exists());
    let violations: Vec<String> = reopened
        .prepare("PRAGMA foreign_key_check")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(violations.is_empty(), "{violations:?}");
    for refused in [
        "INSERT INTO task_dependency(task_id,depends_on) VALUES ('legacy-task','absent')",
        "INSERT INTO task_dependency(task_id,depends_on) VALUES ('legacy-task','legacy-task')",
        "INSERT INTO task_dependency(task_id,depends_on) VALUES (1,'legacy-task')",
    ] {
        assert!(reopened.execute(refused, []).is_err(), "{refused}");
    }
    reopened
        .execute(
            "INSERT INTO task_dependency(task_id,depends_on) VALUES ('legacy-task','earlier-task')",
            [],
        )
        .unwrap();
    assert!(
        reopened
            .execute(
                "INSERT INTO task_dependency(task_id,depends_on) VALUES ('legacy-task','earlier-task')",
                [],
            )
            .is_err()
    );
}

// Given a home of the release before extensions, with an approved HTTP source, its event kind and
//   the card that approved it
// When it is upgraded
// Then the source keeps its versions, its change and its card under its own kind, every reference
//   still finds its row, and foreign keys are enforced again
#[test]
fn a_source_takes_its_own_kind_and_leaves_the_word_extension() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", true).unwrap();
    super::migrate_to_for_test(&mut db, &path, 32);
    let hash = "a".repeat(64);
    db.execute_batch(&format!(
        "INSERT INTO definition_version VALUES ('extension','source.prices',1,'{hash}','{{}}');
         INSERT INTO definition_version VALUES ('workflow','w',1,'{hash}','{{}}');
         INSERT INTO workflow(id,mode,state,active_version) VALUES ('w','parallel','enabled',1);
         INSERT INTO definition_change VALUES ('c','extension','source.prices',NULL,1,'{hash}');
         INSERT INTO card(id,request_id,change_id,binding,request,options,urgent,state,created_at,expires_at)
           VALUES ('k','r','c','{hash}','{{}}','[]',0,'pending',1,2);"
    ))
    .unwrap();
    super::migrate(&mut db, &path).unwrap();
    let kinds: String = db
        .query_row(
            "SELECT v.target_kind || ' ' || d.target_kind || ' ' || k.id FROM card k
             JOIN definition_change d ON d.id=k.change_id
             JOIN definition_version v ON v.target_kind=d.target_kind AND v.target_id=d.target_id",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(kinds, "source source k");
    let active: i64 = db
        .query_row("SELECT active_version FROM workflow", [], |row| row.get(0))
        .unwrap();
    assert_eq!(active, 1);
    assert!(
        db.execute("DELETE FROM definition_version WHERE target_id='w'", [])
            .is_err(),
        "foreign keys are enforced again"
    );
}

// Given a database of schema 33, as the previous release left it, whose definitions other rows
//   refer to
// When it is upgraded, the tables that hold them being rebuilt
// Then every row is kept and foreign keys are enforced again
#[test]
fn a_populated_version_33_database_upgrades_and_keeps_its_rows() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", true).unwrap();
    super::migrate_to_for_test(&mut db, &path, 33);
    let hash = "a".repeat(64);
    db.execute_batch(&format!(
        "INSERT INTO definition_version VALUES ('workflow','w',1,'{hash}','{{}}');
         INSERT INTO workflow(id,mode,state,active_version) VALUES ('w','parallel','enabled',1);
         INSERT INTO definition_change VALUES ('c','workflow','w',NULL,1,'{hash}');
         INSERT INTO card(id,request_id,change_id,binding,request,options,urgent,state,created_at,expires_at)
           VALUES ('k','r','c','{hash}','{{}}','[]',0,'pending',1,2);"
    ))
    .unwrap();
    super::migrate(&mut db, &path).unwrap();
    assert_eq!(version(&db), 40);
    let kept: String = db
        .query_row(
            "SELECT v.target_id || ' ' || d.id || ' ' || k.id || ' ' || w.id FROM card k
             JOIN definition_change d ON d.id=k.change_id
             JOIN definition_version v ON v.target_kind=d.target_kind AND v.target_id=d.target_id
             JOIN workflow w ON w.id=v.target_id AND w.active_version=v.version",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(kept, "w c k w");
    assert!(
        db.execute("DELETE FROM definition_version", []).is_err(),
        "foreign keys are enforced again"
    );
}

// Given a database of schema 34 with missions of the owner's and of a kept display
// When it is upgraded
// Then every mission is kept and a rendez-vous can be tied to a mission of its own
#[test]
fn a_populated_version_34_database_upgrades_and_keeps_its_missions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", true).unwrap();
    super::migrate_to_for_test(&mut db, &path, 34);
    db.execute_batch(
        "INSERT INTO mission(id,persona,title,goal,interval_ms,next_due,state,created_at)
           VALUES ('m','coordinator','T','G',3600000,5,'active',1),
                  ('d','coordinator','D','G',86400000,9,'active',1);
         INSERT INTO mission_display VALUES ('d','kept','0 7 * * *','Europe/Paris');",
    )
    .unwrap();
    super::migrate(&mut db, &path).unwrap();
    assert_eq!(version(&db), 40);
    let kept: String = db
        .query_row(
            "SELECT group_concat(m.id || ':' || m.next_due || ':' || coalesce(d.display_id,'-'), ' ')
             FROM (SELECT * FROM mission ORDER BY id) m
             LEFT JOIN mission_display d ON d.mission_id=m.id",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(kept, "d:9:kept m:5:-");
    db.execute(
        "INSERT INTO mission_meeting VALUES ('m','garden','digest','30 7 * * *',0)",
        [],
    )
    .unwrap();
    assert!(
        db.execute(
            "INSERT INTO mission_meeting VALUES ('x','garden','other','30 7 * * *',0)",
            []
        )
        .is_err(),
        "a rendez-vous has a mission"
    );
}

// Given a database of schema 39 holding a task, and a backup of it taken then
// When the database, then the restored backup, are opened by this version
// Then each keeps the task and records no agent for it
#[test]
fn a_populated_version_39_database_and_its_backup_upgrade_with_no_agent_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let backup = dir.path().join("restored.db");
    let mut db = Connection::open(&path).unwrap();
    super::migrate_to_for_test(&mut db, &path, 39);
    db.execute_batch(
        "INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,
                          creator_kind,creator_id,required_rights,evidence,ever_terminal)
         VALUES ('t','T','D','task','test','failure','persona','coordinator','owner',NULL,'[]','[]',1)",
    )
    .unwrap();
    db.execute("VACUUM INTO ?1", [backup.to_str().unwrap()])
        .unwrap();
    for path in [&path, &backup] {
        let mut db = Connection::open(path).unwrap();
        super::migrate(&mut db, path).unwrap();
        assert_eq!(version(&db), 40);
        let kept: (i64, i64) = db
            .query_row(
                "SELECT (SELECT count(*) FROM task WHERE id='t'), (SELECT count(*) FROM task_agent)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(kept, (1, 0));
    }
}
