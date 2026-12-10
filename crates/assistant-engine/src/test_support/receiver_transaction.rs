//! Process-local test code for a shared SQLite-backed fake receiver.
//!
//! The unique key models a receiver explicitly offering idempotent application;
//! it says nothing about arbitrary or non-idempotent external services.
#![allow(clippy::disallowed_types, clippy::disallowed_macros)]

use rusqlite::{Connection, TransactionBehavior, params};
use std::path::Path;
use std::time::Duration;

fn open(path: &Path) -> rusqlite::Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(10))?;
    Ok(db)
}

fn initialize(path: &Path) {
    open(path).unwrap().execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE attempts(id INTEGER PRIMARY KEY, effect_key TEXT NOT NULL); CREATE TABLE receipts(effect_key TEXT PRIMARY KEY NOT NULL);").unwrap();
}

/// The receiver's attempt and idempotent application commit as one transaction.
fn apply(
    path: &Path,
    key: &str,
    before_commit: impl FnOnce(),
    after_commit: impl FnOnce(),
) -> rusqlite::Result<bool> {
    let mut db = open(path)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute("INSERT INTO attempts(effect_key) VALUES (?1)", [key])?;
    let applied = tx.execute(
        "INSERT INTO receipts(effect_key) VALUES (?1) ON CONFLICT(effect_key) DO NOTHING",
        params![key],
    )? == 1;
    before_commit();
    tx.commit()?;
    after_commit();
    Ok(applied)
}

fn counts(path: &Path) -> (i64, i64) {
    open(path)
        .unwrap()
        .query_row(
            "SELECT (SELECT count(*) FROM attempts),(SELECT count(*) FROM receipts)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::crash_points::kill_at_marker;
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc;

    const DB: &str = "FAKE_TRANSACTION_DB";
    const MODE: &str = "FAKE_TRANSACTION_MODE";

    #[test]
    #[ignore = "invoked explicitly by parent process tests"]
    fn receiver_child() {
        let path = std::path::PathBuf::from(std::env::var_os(DB).unwrap());
        let mode = std::env::var(MODE).unwrap();
        if mode == "race" {
            println!("READY");
            std::io::stdout().flush().unwrap();
            let mut input = String::new();
            assert!(std::io::stdin().read_line(&mut input).unwrap() > 0);
            assert_eq!(input.trim(), "GO");
        }
        let applied = apply(
            &path,
            "same-effect",
            || {
                if mode == "before" {
                    crate::test_support::crash_points::park("RECEIVER_BEFORE_COMMIT").unwrap();
                }
            },
            || {
                if mode == "after" {
                    crate::test_support::crash_points::park("RECEIVER_AFTER_COMMIT").unwrap();
                }
            },
        )
        .unwrap();
        println!("APPLIED={applied}");
    }

    struct Guard(Child);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn command(path: &Path, mode: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "test_support::receiver_transaction::tests::receiver_child",
                "--ignored",
                "--nocapture",
            ])
            .env(DB, path)
            .env(MODE, mode);
        command
    }

    #[test]
    fn concurrent_idempotent_fake_receiver_applies_same_key_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("receiver.db");
        initialize(&path);
        let (tx, rx) = mpsc::channel();
        let mut children = Vec::new();
        for _ in 0..2 {
            let mut child = Guard(
                command(&path, "race")
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::inherit())
                    .spawn()
                    .unwrap(),
            );
            let stdout = child.0.stdout.take().unwrap();
            let sender = tx.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    let line = line.unwrap();
                    if line.contains("READY") {
                        sender.send("ready").unwrap();
                    }
                }
            });
            children.push(child);
        }
        for _ in 0..2 {
            assert_eq!(rx.recv_timeout(Duration::from_secs(10)).unwrap(), "ready");
        }
        for child in &mut children {
            writeln!(child.0.stdin.as_mut().unwrap(), "GO").unwrap();
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        for child in &mut children {
            loop {
                if let Some(status) = child.0.try_wait().unwrap() {
                    assert!(status.success());
                    break;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "child timed out after barrier"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        assert_eq!(counts(&path), (2, 1));
    }

    #[test]
    fn fake_receiver_transaction_reopens_after_kill_and_insert_failure() {
        for (mode, marker, expected) in [
            ("before", "RECEIVER_BEFORE_COMMIT", (0, 0)),
            ("after", "RECEIVER_AFTER_COMMIT", (1, 1)),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("receiver.db");
            initialize(&path);
            kill_at_marker(&mut command(&path, mode), marker);
            assert_eq!(counts(&path), expected);
            assert_eq!(
                apply(&path, "same-effect", || {}, || {}).unwrap(),
                mode == "before"
            );
            assert_eq!(counts(&path), (expected.0 + 1, 1));
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("receiver.db");
        initialize(&path);
        open(&path).unwrap().execute_batch("CREATE TRIGGER reject_receipt BEFORE INSERT ON receipts BEGIN SELECT RAISE(ABORT,'fixture failure'); END;").unwrap();
        let error = apply(&path, "same-effect", || {}, || {}).unwrap_err();
        assert!(error.to_string().contains("fixture failure"), "{error}");
        assert_eq!(counts(&path), (0, 0));
    }
}
