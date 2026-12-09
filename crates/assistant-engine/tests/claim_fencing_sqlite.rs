//! Isolated SQLite experiment, not the production schema or a runtime implementation.
// This temporary exception bypasses the SQL boundary lint. Integration must move
// the proof under store, use its real schema and remove this exception.
#![allow(clippy::disallowed_types, clippy::disallowed_macros)]

use std::sync::atomic::{AtomicI64, Ordering};

use assistant_core::execution::Claim;
use rusqlite::{Connection, Error, TransactionBehavior, params};
use tempfile::TempDir;

// The relevant columns mirror the proposed run and node_result tables, without
// their unrelated workflow, admission, definition and history fields.
const SCHEMA: &str = "
    PRAGMA foreign_keys = ON;
    PRAGMA journal_mode = WAL;
    CREATE TABLE run (
        id TEXT PRIMARY KEY NOT NULL,
        state TEXT NOT NULL,
        claim_owner TEXT,
        claim_generation INTEGER NOT NULL,
        claim_expiry INTEGER,
        next_node TEXT,
        iteration INTEGER NOT NULL,
        remaining_allowance_ms INTEGER
    ) STRICT;
    CREATE TABLE node_result (
        run_id TEXT NOT NULL REFERENCES run(id),
        node_id TEXT NOT NULL,
        iteration INTEGER NOT NULL,
        result TEXT,
        PRIMARY KEY (run_id, node_id, iteration)
    ) STRICT;
    INSERT INTO run VALUES ('run', 'running', 'worker', 1, 100, 'first', 0, 50);
";

struct Clock(AtomicI64);

impl Clock {
    fn set(&self, now: i64) {
        self.0.store(now, Ordering::SeqCst);
    }

    fn now(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

struct Fixture {
    dir: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let fixture = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        fixture.connection().execute_batch(SCHEMA).unwrap();
        let mode: String = fixture
            .connection()
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
        fixture
    }

    fn connection(&self) -> Connection {
        let conn = Connection::open(self.dir.path().join("claim.sqlite")).unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 0;")
            .unwrap();
        conn
    }
}

/// The checked update and result insertion share one write transaction.
/// Time is sampled only after acquiring the write lock.
fn checkpoint(
    conn: &mut Connection,
    clock: &Clock,
    owner: &str,
    generation: i64,
    node: &str,
    next: &str,
    remaining: i64,
) -> rusqlite::Result<bool> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let changed = tx.execute(
        "UPDATE run SET next_node = ?1, remaining_allowance_ms = ?2
         WHERE id = 'run' AND state = 'running' AND claim_owner = ?3
           AND claim_generation = ?4 AND claim_expiry > ?5",
        params![next, remaining, owner, generation, clock.now()],
    )?;
    if changed == 0 {
        return Ok(false);
    }
    tx.execute(
        "INSERT INTO node_result (run_id, node_id, iteration, result) VALUES ('run', ?1, 0, ?2)",
        params![node, format!("result-{node}")],
    )?;
    tx.commit()?;
    Ok(true)
}

fn snapshot(conn: &Connection) -> (String, i64, i64, Vec<String>) {
    let row = conn
        .query_row(
            "SELECT next_node, iteration, remaining_allowance_ms FROM run WHERE id = 'run'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    let mut query = conn
        .prepare("SELECT node_id FROM node_result ORDER BY node_id")
        .unwrap();
    let nodes = query
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    (row.0, row.1, row.2, nodes)
}

#[test]
fn independent_connections_fence_checkpoint_and_rollback_as_one_transaction() {
    let fixture = Fixture::new();
    let mut worker = fixture.connection();
    let mut reclaimer = fixture.connection();
    let observer = fixture.connection();
    let clock = Clock(AtomicI64::new(99));
    let first_claim = Claim {
        owner: "worker".into(),
        generation: 1,
        expires_at: 100,
    };

    assert_eq!(
        checkpoint(&mut worker, &clock, "worker", 1, "first", "second", 40).unwrap(),
        first_claim.permits("worker", 1, clock.now())
    );
    let original = snapshot(&observer);
    assert_eq!(original, ("second".into(), 0, 40, vec!["first".into()]));

    // The core claim contract is strictly before expiry, including equality.
    clock.set(100);
    assert_eq!(
        checkpoint(&mut worker, &clock, "worker", 1, "expired", "bad", 1).unwrap(),
        first_claim.permits("worker", 1, clock.now())
    );
    assert_eq!(snapshot(&observer), original);

    // A concurrent writer is blocked before the fence can be evaluated.
    let tx = reclaimer
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    tx.execute(
        "UPDATE run SET claim_owner = 'worker', claim_generation = 2, claim_expiry = 200 WHERE id = 'run'",
        [],
    ).unwrap();
    let error = checkpoint(&mut worker, &clock, "worker", 1, "blocked", "bad", 1).unwrap_err();
    assert!(
        matches!(error, Error::SqliteFailure(ref e, _) if e.code == rusqlite::ErrorCode::DatabaseBusy)
    );
    tx.commit().unwrap();

    let current_claim = Claim {
        owner: "worker".into(),
        generation: 2,
        expires_at: 200,
    };
    assert_eq!(
        checkpoint(&mut worker, &clock, "worker", 1, "stale", "bad", 1).unwrap(),
        current_claim.permits("worker", 1, clock.now())
    );
    assert_eq!(
        checkpoint(&mut worker, &clock, "other", 2, "wrong-owner", "bad", 1).unwrap(),
        current_claim.permits("other", 2, clock.now())
    );
    assert_eq!(snapshot(&observer), original);
    assert_eq!(
        checkpoint(&mut reclaimer, &clock, "worker", 2, "second", "third", 30).unwrap(),
        current_claim.permits("worker", 2, clock.now())
    );
    let current = snapshot(&observer);
    assert_eq!(
        current,
        ("third".into(), 0, 30, vec!["first".into(), "second".into()])
    );

    // Duplicate result fails after the run update; dropping the transaction rolls it back.
    let error = checkpoint(&mut reclaimer, &clock, "worker", 2, "second", "bad", 1).unwrap_err();
    assert!(
        matches!(error, Error::SqliteFailure(ref e, _) if e.code == rusqlite::ErrorCode::ConstraintViolation)
    );
    assert_eq!(snapshot(&observer), current);
    assert!(checkpoint(&mut reclaimer, &clock, "worker", 2, "third", "fourth", 20).unwrap());
    let after = snapshot(&observer);
    assert_eq!(
        after,
        (
            "fourth".into(),
            0,
            20,
            vec!["first".into(), "second".into(), "third".into()]
        )
    );

    reclaimer
        .execute("UPDATE run SET state = 'stopped' WHERE id = 'run'", [])
        .unwrap();
    assert!(!checkpoint(&mut worker, &clock, "worker", 2, "stopped", "bad", 1).unwrap());
    reclaimer.execute("UPDATE run SET state = 'running', claim_owner = NULL, claim_expiry = NULL WHERE id = 'run'", []).unwrap();
    assert!(!checkpoint(&mut worker, &clock, "worker", 2, "unclaimed", "bad", 1).unwrap());
    assert_eq!(snapshot(&observer), after);
}
