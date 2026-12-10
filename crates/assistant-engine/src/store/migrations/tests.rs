use super::*;
use crate::store::{Store, StoreError, open_writer};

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
    const CHILD: &str = "ASSISTANT_MIGRATION_KILL_CHILD";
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
    const CHILD: &str = "ASSISTANT_MIGRATION_WAL_CHILD";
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

/// The writer thread closes its connection shortly after the last handle is dropped.
fn reopen_when_released(path: &std::path::Path) -> Store {
    for _ in 0..200 {
        match Store::open(path) {
            Err(StoreError::Sqlite(error))
                if error.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy) =>
            {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            other => return other.unwrap(),
        }
    }
    panic!("the previous writer never released the database");
}

/// The engine schema an empty file reaches through `Store::open`, the only production entry.
#[test]
fn store_opens_a_fresh_file_at_the_latest_registered_schema() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let latest = MIGRATIONS.last().map(|m| m.version).unwrap();
    assert_eq!(latest, MIGRATIONS.len() as i64);
    let store = Store::open(&path).unwrap();
    let tables = [
        "definition_version",
        "workflow",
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
        "change_log",
    ];
    let (found, missing, violations) = store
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
            let violations: i64 =
                tx.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
                    r.get(0)
                })?;
            Ok((found, missing, violations))
        })
        .unwrap();
    assert_eq!(found, latest);
    assert!(missing.is_empty(), "missing tables: {missing:?}");
    assert_eq!(violations, 0);
    assert!(!sidecar(&path, ".migration-in-progress").exists());
    drop(store);
    // A second start finds the latest version and changes nothing.
    let store = reopen_when_released(&path);
    let again: i64 = store
        .read(|tx| tx.pragma_query_value(None, "user_version", |r| r.get(0)))
        .unwrap();
    assert_eq!(again, latest);
    assert!(!sidecar(&path, &format!(".pre-migration-{latest}-to-{latest}.db")).exists());
}
