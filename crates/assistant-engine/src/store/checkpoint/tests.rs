use super::*;
use crate::ports::clock::{Clock, Wait};
use crate::run::{ClaimToken, RunError, next_generation};
use crate::store::{open_reader, open_writer};
use assistant_core::execution::Claim;
use rusqlite::{Connection, ErrorCode, TransactionBehavior};
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

struct ControlledClock {
    now: AtomicI64,
    calls: AtomicUsize,
}

impl Clock for ControlledClock {
    fn now(&self) -> SystemTime {
        self.calls.fetch_add(1, Ordering::SeqCst);
        UNIX_EPOCH + Duration::from_millis(self.now.load(Ordering::SeqCst) as u64)
    }
    fn wait_until(&self, _: SystemTime) -> Wait<'_> {
        Box::pin(std::future::pending())
    }
    fn monotonic_now(&self) -> Instant {
        Instant::now()
    }
    fn wait_until_monotonic(&self, _: Instant) -> Wait<'_> {
        Box::pin(std::future::pending())
    }
}

fn request(owner: &str, generation: u64, node: &str, next: &str, remaining_ms: i64) -> Checkpoint {
    Checkpoint {
        token: ClaimToken::new("run".into(), owner.into(), generation).unwrap(),
        node_id: node.into(),
        iteration: 0,
        result: format!("result-{node}"),
        next_node: next.into(),
        remaining_ms,
    }
}

fn snapshot(conn: &Connection) -> (String, i64, i64, Vec<String>) {
    let run = conn
        .query_row(
            "SELECT next_node, iteration, remaining_allowance_ms FROM run WHERE id='run'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    let nodes = conn
        .prepare("SELECT node_id FROM node_result WHERE run_id='run' ORDER BY node_id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    (run.0, run.1, run.2, nodes)
}

fn seeded_database(path: &std::path::Path) -> Connection {
    let writer = open_writer(path).unwrap();
    writer
        .execute_batch(include_str!("../migrations/event_workflow_run.sql"))
        .unwrap();
    writer
        .execute_batch(include_str!("../migrations/node_effect_output.sql"))
        .unwrap();
    writer
        .execute_batch(include_str!("../migrations/definition_grant_settings.sql"))
        .unwrap();
    writer.execute_batch(r#"
        INSERT INTO definition_version VALUES ('workflow', 'wf', 1, 'fixture', '{}');
        INSERT INTO workflow (id, mode, state, active_version) VALUES ('wf', 'parallel', 'enabled', 1);
        INSERT INTO run (id, workflow_id, definition_version, state, admission_sequence,
                         claim_owner, claim_generation, claim_expiry, next_node, iteration, remaining_allowance_ms)
          VALUES ('run', 'wf', 1, 'running', 1, 'worker', 1, 100, 'first', 0, 50),
                 ('other-run', 'wf', 1, 'running', 2, 'worker', 2, 200, 'other', 0, 99);
    "#).unwrap();
    writer
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_schema_checkpoint_fences_and_rolls_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let writer = seeded_database(&path);
    let store = Store::start_writer(path.clone(), writer, 4).unwrap();
    let mut competing = open_writer(&path).unwrap();
    let observer = open_reader(&path).unwrap();
    let clock = Arc::new(ControlledClock {
        now: AtomicI64::new(99),
        calls: AtomicUsize::new(0),
    });
    let first_claim = Claim {
        owner: "worker".into(),
        generation: 1,
        expires_at: 100,
    };

    assert_eq!(
        ClaimToken::new("run".into(), "worker".into(), i64::MAX as u64 + 1),
        Err(RunError::GenerationExhausted)
    );
    assert_eq!(clock.calls.load(Ordering::SeqCst), 0);
    assert_eq!(snapshot(&observer), ("first".into(), 0, 50, vec![]));

    assert_eq!(
        store
            .checkpoint(request("worker", 1, "first", "second", 40), clock.clone())
            .await
            .unwrap(),
        first_claim.permits("worker", 1, clock.now.load(Ordering::SeqCst))
    );
    let first = snapshot(&observer);
    assert_eq!(first, ("second".into(), 0, 40, vec!["first".into()]));

    // Hold the writer so the checkpoint queues before expiry, then let it start
    // only after expiry. Sampling at submission would wrongly accept the job.
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let blocker_store = store.clone();
    let blocker = tokio::spawn(async move {
        blocker_store
            .write(move |_| {
                let _ = entered_tx.send(());
                release_rx.recv().unwrap();
                Ok(())
            })
            .await
    });
    entered_rx.await.unwrap();
    let queued_store = store.clone();
    let queued_clock = clock.clone();
    let queued = tokio::spawn(async move {
        queued_store
            .checkpoint(request("worker", 1, "queued", "bad", 1), queued_clock)
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while store.sender.capacity() == store.sender.max_capacity() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(clock.calls.load(Ordering::SeqCst), 1);
    clock.now.store(100, Ordering::SeqCst);
    release_tx.send(()).unwrap();
    blocker.await.unwrap().unwrap();
    assert!(!queued.await.unwrap().unwrap());
    assert_eq!(clock.calls.load(Ordering::SeqCst), 2);
    assert_eq!(snapshot(&observer), first);
    assert_eq!(
        store
            .checkpoint(request("worker", 1, "expired", "bad", 1), clock.clone())
            .await
            .unwrap(),
        first_claim.permits("worker", 1, clock.now.load(Ordering::SeqCst))
    );
    assert_eq!(snapshot(&observer), first);

    let tx = competing
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    tx.execute(
        "UPDATE run SET claim_generation=2, claim_expiry=200 WHERE id='run'",
        [],
    )
    .unwrap();
    let calls = clock.calls.load(Ordering::SeqCst);
    let error = store
        .checkpoint(request("worker", 1, "busy", "bad", 1), clock.clone())
        .await
        .unwrap_err();
    assert!(
        matches!(error, CheckpointError::Store(StoreError::Sqlite(rusqlite::Error::SqliteFailure(ref e, _))) if e.code == ErrorCode::DatabaseBusy)
    );
    assert_eq!(
        clock.calls.load(Ordering::SeqCst),
        calls,
        "a busy writer must not sample time before acquiring the transaction"
    );
    tx.commit().unwrap();

    let current_claim = Claim {
        owner: "worker".into(),
        generation: 2,
        expires_at: 200,
    };
    assert_eq!(
        store
            .checkpoint(request("worker", 1, "stale", "bad", 1), clock.clone())
            .await
            .unwrap(),
        current_claim.permits("worker", 1, clock.now.load(Ordering::SeqCst))
    );
    assert_eq!(
        store
            .checkpoint(request("other", 2, "wrong-owner", "bad", 1), clock.clone())
            .await
            .unwrap(),
        current_claim.permits("other", 2, clock.now.load(Ordering::SeqCst))
    );
    let mut wrong_iteration = request("worker", 2, "wrong-iteration", "bad", 1);
    wrong_iteration.iteration = 1;
    assert!(
        !store
            .checkpoint(wrong_iteration, clock.clone())
            .await
            .unwrap()
    );
    assert_eq!(snapshot(&observer), first);

    assert_eq!(
        store
            .checkpoint(request("worker", 2, "second", "third", 30), clock.clone())
            .await
            .unwrap(),
        current_claim.permits("worker", 2, clock.now.load(Ordering::SeqCst))
    );
    let second = snapshot(&observer);
    assert_eq!(
        second,
        ("third".into(), 0, 30, vec!["first".into(), "second".into()])
    );
    let error = store
        .checkpoint(request("worker", 2, "second", "bad", 1), clock.clone())
        .await
        .unwrap_err();
    assert!(
        matches!(error, CheckpointError::Store(StoreError::Sqlite(rusqlite::Error::SqliteFailure(ref e, _))) if e.code == ErrorCode::ConstraintViolation && e.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_PRIMARYKEY)
    );
    assert_eq!(snapshot(&observer), second);
    assert!(
        store
            .checkpoint(request("worker", 2, "third", "fourth", 20), clock.clone())
            .await
            .unwrap()
    );
    let final_snapshot = snapshot(&observer);
    assert_eq!(
        final_snapshot,
        (
            "fourth".into(),
            0,
            20,
            vec!["first".into(), "second".into(), "third".into()]
        )
    );
    competing
        .execute("UPDATE run SET state='stopped' WHERE id='run'", [])
        .unwrap();
    assert!(
        !store
            .checkpoint(request("worker", 2, "stopped", "bad", 1), clock.clone())
            .await
            .unwrap()
    );
    competing
        .execute(
            "UPDATE run SET state='running', claim_owner=NULL, claim_expiry=NULL WHERE id='run'",
            [],
        )
        .unwrap();
    assert!(
        !store
            .checkpoint(request("worker", 2, "unclaimed", "bad", 1), clock.clone())
            .await
            .unwrap()
    );
    let mut wrong_run = request("worker", 2, "foreign", "bad", 1);
    wrong_run.token = ClaimToken::new("missing".into(), "worker".into(), 2).unwrap();
    assert!(!store.checkpoint(wrong_run, clock.clone()).await.unwrap());
    assert_eq!(snapshot(&observer), final_snapshot);
    assert_eq!(
        observer
            .query_row("SELECT next_node FROM run WHERE id='other-run'", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap(),
        "other"
    );
    assert_eq!(
        observer
            .query_row(
                "SELECT count(*) FROM node_result WHERE run_id='other-run'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
}

#[test]
fn generation_boundaries_do_not_wrap() {
    assert_eq!(next_generation(i64::MAX as u64 - 1), Ok(i64::MAX as u64));
    assert_eq!(
        next_generation(i64::MAX as u64),
        Err(RunError::GenerationExhausted)
    );
    assert_eq!(
        ClaimToken::new("run".into(), "worker".into(), i64::MAX as u64 + 1),
        Err(RunError::GenerationExhausted)
    );
}

#[test]
fn checkpoint_survives_process_stop_before_and_after_commit() {
    use std::process::Command;
    const CHILD_PATH: &str = "ASSISTANT_CHECKPOINT_STOP_PATH";
    const CHILD_STAGE: &str = "ASSISTANT_CHECKPOINT_STOP_STAGE";

    if let Some(path) = std::env::var_os(CHILD_PATH) {
        let path = std::path::PathBuf::from(path);
        let stage = std::env::var(CHILD_STAGE).unwrap();
        crate::store::crash_fixture::child(&path, &stage);
        return;
    }

    for stage in ["before", "after"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("engine.db");
        crate::store::crash_fixture::seed(&path);
        let mut child = Command::new(std::env::current_exe().unwrap());
        child.args(["--exact", "store::checkpoint::tests::checkpoint_survives_process_stop_before_and_after_commit", "--nocapture"])
            .env(CHILD_PATH, &path).env(CHILD_STAGE, stage);
        crate::test_support::crash_points::kill_at_marker(
            &mut child,
            if stage == "before" {
                "CHECKPOINT_BEFORE_COMMIT"
            } else {
                "CHECKPOINT_AFTER_COMMIT"
            },
        );

        let expected = if stage == "before" {
            ("first".into(), 0, 50, vec![])
        } else {
            ("second".into(), 0, 40, vec!["first".into()])
        };
        let recovered = crate::store::crash_fixture::snapshot(&path);
        assert_eq!(
            recovered, expected,
            "{stage} commit: restart resumes at the stored next node"
        );
    }
}
