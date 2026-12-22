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
        next_iteration: 0,
        result: format!("result-{node}"),
        next_node: next.into(),
        remaining_ms,
        duration_ms: None,
        outputs: vec![],
        task: None,
        task_update: None,
        seen: None,
        task_budget: None,
    }
}

fn committed(outcome: CheckpointOutcome) {
    assert!(
        matches!(outcome, CheckpointOutcome::Committed(_)),
        "expected a committed checkpoint, got {outcome:?}"
    );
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
        .execute_batch(include_str!("../migrations/workflow_pause_control.sql"))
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

    let outcome = store
        .checkpoint(request("worker", 1, "first", "second", 40), clock.clone())
        .await
        .unwrap();
    if first_claim.permits("worker", 1, clock.now.load(Ordering::SeqCst)) {
        committed(outcome);
    } else {
        assert_eq!(outcome, CheckpointOutcome::StaleFence);
    }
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
    assert_eq!(
        queued.await.unwrap().unwrap(),
        CheckpointOutcome::StaleFence
    );
    assert_eq!(clock.calls.load(Ordering::SeqCst), 2);
    assert_eq!(snapshot(&observer), first);
    let outcome = store
        .checkpoint(request("worker", 1, "expired", "bad", 1), clock.clone())
        .await
        .unwrap();
    if first_claim.permits("worker", 1, clock.now.load(Ordering::SeqCst)) {
        committed(outcome);
    } else {
        assert_eq!(outcome, CheckpointOutcome::StaleFence);
    }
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
    let outcome = store
        .checkpoint(request("worker", 1, "stale", "bad", 1), clock.clone())
        .await
        .unwrap();
    if current_claim.permits("worker", 1, clock.now.load(Ordering::SeqCst)) {
        committed(outcome);
    } else {
        assert_eq!(outcome, CheckpointOutcome::StaleFence);
    }
    let outcome = store
        .checkpoint(request("other", 2, "wrong-owner", "bad", 1), clock.clone())
        .await
        .unwrap();
    if current_claim.permits("other", 2, clock.now.load(Ordering::SeqCst)) {
        committed(outcome);
    } else {
        assert_eq!(outcome, CheckpointOutcome::StaleFence);
    }
    let mut wrong_iteration = request("worker", 2, "wrong-iteration", "bad", 1);
    wrong_iteration.iteration = 1;
    assert_eq!(
        store
            .checkpoint(wrong_iteration, clock.clone())
            .await
            .unwrap(),
        CheckpointOutcome::IterationMismatch
    );
    let mut stale_wrong_iteration = request("worker", 1, "stale-iteration", "bad", 1);
    stale_wrong_iteration.iteration = 1;
    assert_eq!(
        store
            .checkpoint(stale_wrong_iteration, clock.clone())
            .await
            .unwrap(),
        CheckpointOutcome::StaleFence
    );
    assert_eq!(snapshot(&observer), first);

    let outcome = store
        .checkpoint(request("worker", 2, "second", "third", 30), clock.clone())
        .await
        .unwrap();
    if current_claim.permits("worker", 2, clock.now.load(Ordering::SeqCst)) {
        committed(outcome);
    } else {
        assert_eq!(outcome, CheckpointOutcome::StaleFence);
    }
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
    committed(
        store
            .checkpoint(request("worker", 2, "third", "fourth", 20), clock.clone())
            .await
            .unwrap(),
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
    assert_eq!(
        store
            .checkpoint(request("worker", 2, "stopped", "bad", 1), clock.clone())
            .await
            .unwrap(),
        CheckpointOutcome::StaleFence
    );
    competing
        .execute(
            "UPDATE run SET state='running', claim_owner=NULL, claim_expiry=NULL WHERE id='run'",
            [],
        )
        .unwrap();
    assert_eq!(
        store
            .checkpoint(request("worker", 2, "unclaimed", "bad", 1), clock.clone())
            .await
            .unwrap(),
        CheckpointOutcome::StaleFence
    );
    let mut wrong_run = request("worker", 2, "foreign", "bad", 1);
    wrong_run.token = ClaimToken::new("missing".into(), "worker".into(), 2).unwrap();
    assert_eq!(
        store.checkpoint(wrong_run, clock.clone()).await.unwrap(),
        CheckpointOutcome::StaleFence
    );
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
        crate::store::crash_fixture::child(&path, &stage, 0);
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
            ("second".into(), 1, 46, vec!["first".into()])
        };
        let recovered = crate::store::crash_fixture::snapshot(&path);
        assert_eq!(
            recovered, expected,
            "{stage} commit: restart resumes at the stored next node"
        );
    }
}

#[test]
fn checkpoint_outcomes_map_to_runtime_results() {
    assert_eq!(
        CheckpointOutcome::Committed("{}".into()).into_run_result(),
        Ok(())
    );
    assert_eq!(
        CheckpointOutcome::StaleFence.into_run_result(),
        Err(RunError::StaleClaim)
    );
    assert_eq!(
        CheckpointOutcome::IterationMismatch.into_run_result(),
        Err(RunError::IterationMismatch)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restart_resumes_each_checkpoint_in_process() {
    use crate::test_support::clock::ControlledClock as TestClock;
    use crate::workers::checkpoint::{self as worker, CompletedNode};

    for stop_after in 0..=3 {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("resume.db");
        let writer = seeded_database(&path);
        writer
            .execute("UPDATE run SET claim_expiry=10000 WHERE id='run'", [])
            .unwrap();
        let store = Store::start_writer(path.clone(), writer, 4).unwrap();
        let clock = Arc::new(TestClock::new(UNIX_EPOCH + Duration::from_millis(99)));
        let old = ClaimToken::new("run".into(), "worker".into(), 1).unwrap();
        let mut run = worker::resume(&store, &old, 10000, clock.clone())
            .await
            .unwrap();
        let nodes = ["first", "second", "third", "done"];
        let mut executed = Vec::new();
        for i in 0..stop_after {
            let started = clock.monotonic_now();
            clock.advance(Duration::from_millis(4));
            worker::checkpoint(
                &store,
                &mut run,
                &old,
                CompletedNode {
                    node_id: nodes[i].into(),
                    result: format!("result-{i}"),
                    next_node: nodes[i + 1].into(),
                    next_iteration: (i + 1) as u64,
                    outputs: vec![],
                    task: None,
                    task_update: None,
                    seen: None,
                },
                started,
                clock.clone(),
            )
            .await
            .unwrap();
            executed.push(nodes[i]);
        }
        drop(run);
        drop(store);
        // Store drops its sender before the detached writer has closed its connection.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let reopened = loop {
            match open_writer(&path) {
                Ok(writer) => break writer,
                Err(StoreError::Sqlite(rusqlite::Error::SqliteFailure(ref e, _)))
                    if e.code == ErrorCode::DatabaseBusy
                        && std::time::Instant::now() < deadline =>
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Err(error) => panic!("reopen failed: {error}"),
            }
        };
        let stored = snapshot(&reopened);
        assert_eq!(stored.0, nodes[stop_after]);
        assert_eq!(stored.1, stop_after as i64);
        assert_eq!(stored.2, 50 - 4 * stop_after as i64);
        let store = Store::start_writer(path.clone(), reopened, 4).unwrap();
        clock.set_wall(UNIX_EPOCH + Duration::from_millis(10000));
        assert!(matches!(
            store
                .reclaim_expired(
                    "run".into(),
                    "recovery".into(),
                    1000,
                    clock.clone(),
                    "coordinator".into()
                )
                .await
                .unwrap(),
            crate::store::claim::ReclaimOutcome::Queued
        ));
        struct Limit;
        impl crate::store::claim::Limits for Limit {
            fn parallel_limit(&self, _: &str) -> Option<u32> {
                Some(2)
            }
        }
        let replacement = store
            .claim_next("replacement".into(), 1000, clock.clone(), Arc::new(Limit))
            .await
            .unwrap()
            .unwrap()
            .token;
        assert_eq!(
            worker::resume(&store, &old, 10000, clock.clone())
                .await
                .unwrap_err(),
            RunError::StaleClaim
        );
        let mut run = worker::resume(&store, &replacement, 11000, clock.clone())
            .await
            .unwrap();
        assert_eq!(run.position().unwrap().iteration, stop_after as i64);
        while run.position().unwrap().next_node != "done" {
            let i = nodes
                .iter()
                .position(|node| *node == run.position().unwrap().next_node)
                .unwrap();
            let started = clock.monotonic_now();
            clock.advance(Duration::from_millis(4));
            worker::checkpoint(
                &store,
                &mut run,
                &replacement,
                CompletedNode {
                    node_id: nodes[i].into(),
                    result: format!("result-{i}"),
                    next_node: nodes[i + 1].into(),
                    next_iteration: (i + 1) as u64,
                    outputs: vec![],
                    task: None,
                    task_update: None,
                    seen: None,
                },
                started,
                clock.clone(),
            )
            .await
            .unwrap();
            executed.push(nodes[i]);
        }
        assert_eq!(executed, nodes[..3]);
        let position = run.position().unwrap();
        assert_eq!(
            (
                position.next_node.as_str(),
                position.iteration,
                position.remaining_ms
            ),
            ("done", 3, 38)
        );
        let reader = open_reader(&path).unwrap();
        assert_eq!(
            snapshot(&reader),
            (
                "done".into(),
                3,
                38,
                vec!["first".into(), "second".into(), "third".into()]
            )
        );
    }
}

#[tokio::test]
async fn worker_refusals_invalidate_uncertain_position_and_never_write_foreign_run() {
    use crate::test_support::clock::ControlledClock as TestClock;
    use crate::workers::checkpoint::{self as worker, CompletedNode};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("refusal.db");
    let writer = seeded_database(&path);
    writer
        .execute("UPDATE run SET claim_expiry=10000 WHERE id='run'", [])
        .unwrap();
    let store = Store::start_writer(path.clone(), writer, 4).unwrap();
    let clock = Arc::new(TestClock::new(UNIX_EPOCH + Duration::from_millis(99)));
    let token = ClaimToken::new("run".into(), "worker".into(), 1).unwrap();
    let foreign = ClaimToken::new("other-run".into(), "worker".into(), 2).unwrap();
    let mut run = worker::resume(&store, &token, 10000, clock.clone())
        .await
        .unwrap();
    let completed = || CompletedNode {
        node_id: "first".into(),
        result: "{}".into(),
        next_node: "second".into(),
        next_iteration: 0,
        outputs: vec![],
        task: None,
        task_update: None,
        seen: None,
    };
    assert_eq!(
        worker::checkpoint(
            &store,
            &mut run,
            &foreign,
            completed(),
            clock.monotonic_now(),
            clock.clone()
        )
        .await,
        Err(RunError::StaleClaim)
    );
    assert_eq!(
        snapshot(&open_reader(&path).unwrap()),
        ("first".into(), 0, 50, vec![])
    );
    assert!(run.position().is_some());

    store.write(|tx| {
        tx.execute("INSERT INTO node_result (run_id,node_id,iteration,result) VALUES ('run','first',0,'existing')", [])?;
        Ok(())
    }).await.unwrap();
    assert_eq!(
        worker::checkpoint(
            &store,
            &mut run,
            &token,
            completed(),
            clock.monotonic_now(),
            clock.clone()
        )
        .await,
        Err(RunError::Store)
    );
    assert!(run.position().is_none());
    assert_eq!(
        worker::checkpoint(
            &store,
            &mut run,
            &token,
            completed(),
            clock.monotonic_now(),
            clock.clone()
        )
        .await,
        Err(RunError::InvalidTransition)
    );
    let reloaded = worker::resume(&store, &token, 10000, clock).await.unwrap();
    assert_eq!(
        (
            reloaded.position().unwrap().next_node.as_str(),
            reloaded.position().unwrap().remaining_ms
        ),
        ("first", 50)
    );
}

#[tokio::test]
async fn declared_outputs_commit_with_their_node_result_and_never_twice() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let writer = seeded_database(&path);
    writer
        .execute_batch(include_str!("../migrations/output_per_run.sql"))
        .unwrap();
    let store = Store::start_writer(path.clone(), writer, 4).unwrap();
    let observer = open_reader(&path).unwrap();
    let clock = Arc::new(ControlledClock {
        now: AtomicI64::new(10),
        calls: AtomicUsize::new(0),
    });
    let output = |value: &str| NodeOutput {
        name: "matched".into(),
        value: value.into(),
        triggering_time: 7,
    };
    let mut first = request("worker", 1, "first", "second", 40);
    first.duration_ms = Some(3);
    first.outputs = vec![output("true")];
    committed(store.checkpoint(first, clock.clone()).await.unwrap());
    let outputs = || {
        observer
            .prepare("SELECT run_id,workflow_id,name,triggering_time,admission_sequence,schema_version,value FROM output")
            .unwrap()
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, String>(6)?,
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    };
    let written = vec![(
        "run".to_owned(),
        "wf".to_owned(),
        "matched".to_owned(),
        7,
        1,
        1,
        "true".to_owned(),
    )];
    assert_eq!(outputs(), written);
    let duration: Option<i64> = observer
        .query_row(
            "SELECT duration_ms FROM node_result WHERE run_id='run' AND node_id='first'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(duration, Some(3));
    // A second write of the same output is refused, and its node result and position with it.
    let mut second = request("worker", 1, "second", "third", 30);
    second.outputs = vec![output("false")];
    let error = store.checkpoint(second, clock.clone()).await.unwrap_err();
    assert!(
        matches!(error, CheckpointError::Store(StoreError::Sqlite(rusqlite::Error::SqliteFailure(ref e, _))) if e.code == ErrorCode::ConstraintViolation && e.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE),
        "{error:?}"
    );
    assert_eq!(outputs(), written);
    assert_eq!(
        snapshot(&observer),
        ("second".into(), 0, 40, vec!["first".into()])
    );
}

#[tokio::test]
async fn a_checkpoint_outside_its_fence_writes_no_output() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let writer = seeded_database(&path);
    writer
        .execute_batch(include_str!("../migrations/output_per_run.sql"))
        .unwrap();
    let store = Store::start_writer(path.clone(), writer, 4).unwrap();
    let observer = open_reader(&path).unwrap();
    let clock = Arc::new(ControlledClock {
        now: AtomicI64::new(10),
        calls: AtomicUsize::new(0),
    });
    let with_output = |generation: u64| {
        let mut request = request("worker", generation, "first", "second", 40);
        request.outputs = vec![NodeOutput {
            name: "matched".into(),
            value: "true".into(),
            triggering_time: 7,
        }];
        request
    };
    let count = || -> i64 {
        observer
            .query_row("SELECT count(*) FROM output", [], |r| r.get(0))
            .unwrap()
    };
    // A superseded generation, then the right one after its claim expired (expiry 100).
    assert_eq!(
        store
            .checkpoint(with_output(2), clock.clone())
            .await
            .unwrap(),
        CheckpointOutcome::StaleFence
    );
    clock.now.store(100, Ordering::SeqCst);
    assert_eq!(
        store
            .checkpoint(with_output(1), clock.clone())
            .await
            .unwrap(),
        CheckpointOutcome::StaleFence
    );
    assert_eq!(count(), 0);
    assert_eq!(snapshot(&observer), ("first".into(), 0, 50, vec![]));
}

fn node_task(id: &str, title: &str) -> NodeTask {
    use assistant_core::kanban::{Assignee, Creator, TaskKind, TaskState, task::Task};
    let creator = Creator::Workflow {
        linked_persona: "budget".into(),
    };
    NodeTask {
        create: CreateTask {
            task: Task {
                id: id.into(),
                title: title.into(),
                description: String::new(),
                kind: TaskKind::Task,
                category: "factures".into(),
                state: TaskState::Todo,
                assignee: Assignee::Owner,
                creator: creator.clone(),
                parent: None,
                required_rights: vec![],
                due_at_ms: None,
                expires_at_ms: None,
                data: Some(serde_json::json!({"reference": "F-1"})),
                source_label: Some("synthétique".into()),
                result: None,
                evidence: vec![],
                waiting_for: None,
                block_reason: None,
                wake_reason: None,
                lock: None,
                last_lock_generation: 0,
                ever_terminal: false,
                revision: 0,
            },
            creator,
            coordinator: "coordinator".into(),
            incident: None,
            result_request: false,
            after: vec![],
        },
        external_text: true,
        auto_start: false,
    }
}

/// A migrated store with one running run `run` of `wf`, claimed by `worker` at generation 1
/// until 100, at node `first`.
async fn claimed_store(path: &std::path::Path) -> Store {
    let store = Store::open(path).unwrap();
    store
        .execute_batch_for_test(
            "INSERT INTO definition_version VALUES ('workflow', 'wf', 1, 'fixture', '{}');
             INSERT INTO workflow (id, mode, state, active_version) VALUES ('wf', 'parallel', 'enabled', 1);
             INSERT INTO run (id, workflow_id, definition_version, state, admission_sequence,
                              claim_owner, claim_generation, claim_expiry, next_node, iteration, remaining_allowance_ms)
               VALUES ('run', 'wf', 1, 'running', 1, 'worker', 1, 100, 'first', 0, 50);"
                .into(),
        )
        .await;
    store
}

fn clock_at(now: i64) -> Arc<ControlledClock> {
    Arc::new(ControlledClock {
        now: AtomicI64::new(now),
        calls: AtomicUsize::new(0),
    })
}

fn task_count(store: &Store) -> Option<String> {
    store.text_for_test(
        "SELECT count(*) || ':' || (SELECT count(*) FROM task_external_text) FROM task",
    )
}

// Given a claimed run at a task step
// When the checkpoint carries the step's task, marked as outside text and asking for an
//   automatic start
// Then the task and its automatic-start mark commit with the node result and the next position
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_commits_with_its_checkpoint() {
    let dir = tempfile::tempdir().unwrap();
    let store = claimed_store(&dir.path().join("engine.db")).await;
    let mut checkpoint = request("worker", 1, "first", "$end", 40);
    let mut created = node_task("run:run:first:0", "Facture F-1");
    created.auto_start = true;
    checkpoint.task = Some(created);
    committed(store.checkpoint(checkpoint, clock_at(99)).await.unwrap());
    assert_eq!(task_count(&store).as_deref(), Some("1:1"));
    assert_eq!(
        store
            .text_for_test(
                "SELECT count(*) || '' FROM task_auto_start WHERE task_id='run:run:first:0'"
            )
            .as_deref(),
        Some("1")
    );
    assert_eq!(
        store
            .text_for_test("SELECT next_node FROM run WHERE id='run'")
            .as_deref(),
        Some("$end")
    );
    let item = store
        .task_detail("run:run:first:0".into())
        .unwrap()
        .unwrap()
        .item;
    assert_eq!(item.provenance, assistant_api::web::Provenance::External);
    assert_eq!(item.creator.kind, "workflow");
    assert!(item.auto_start);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn expired_allowance_never_commits_a_task_while_waiting_for_writer() {
    use crate::workers::checkpoint::{self as worker, CompletedNode};
    let dir = tempfile::tempdir().unwrap();
    let store = claimed_store(&dir.path().join("engine.db")).await;
    let clock = Arc::new(crate::test_support::clock::ControlledClock::new(
        UNIX_EPOCH + Duration::from_millis(10),
    ));
    let token = ClaimToken::new("run".into(), "worker".into(), 1).unwrap();
    let mut run = worker::resume(&store, &token, 100, clock.clone())
        .await
        .unwrap();
    let started = clock.monotonic_now();
    let (entered, entered_rx) = tokio::sync::oneshot::channel();
    let (release, release_rx) = std::sync::mpsc::channel();
    let blocker_store = store.clone();
    let blocker = tokio::spawn(async move {
        blocker_store
            .hold_writer_for_test(entered, release_rx)
            .await
    });
    entered_rx.await.unwrap();
    let seen = store.enqueued_for_test();
    let queued_store = store.clone();
    let queued_clock = clock.clone();
    let queued = tokio::spawn(async move {
        worker::checkpoint(
            &queued_store,
            &mut run,
            &token,
            CompletedNode {
                node_id: "first".into(),
                result: "{}".into(),
                next_node: "$end".into(),
                next_iteration: 0,
                outputs: vec![],
                task: Some(node_task("late", "late")),
                task_update: None,
                seen: None,
            },
            started,
            queued_clock,
        )
        .await
    });
    store.wait_enqueued_for_test(seen).await;
    clock.advance(Duration::from_millis(50));
    release.send(()).unwrap();
    blocker.await.unwrap();
    assert_eq!(queued.await.unwrap(), Err(RunError::AllowanceExhausted));
    assert_eq!(task_count(&store).as_deref(), Some("0:0"));
    assert_eq!(store.text_for_test("SELECT next_node || ':' || (SELECT count(*) FROM node_result) FROM run WHERE id='run'").as_deref(), Some("first:0"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn task_checkpoint_refuses_when_step_consumes_its_last_millisecond() {
    use crate::workers::checkpoint::{self as worker, CompletedNode};
    let dir = tempfile::tempdir().unwrap();
    let store = claimed_store(&dir.path().join("engine.db")).await;
    let clock = Arc::new(crate::test_support::clock::ControlledClock::new(
        UNIX_EPOCH + Duration::from_millis(10),
    ));
    let token = ClaimToken::new("run".into(), "worker".into(), 1).unwrap();
    let mut run = worker::resume(&store, &token, 100, clock.clone())
        .await
        .unwrap();
    let started = clock.monotonic_now();
    clock.advance(Duration::from_millis(49));
    let task = node_task("evaluated", "evaluated");
    clock.advance(Duration::from_millis(1));
    assert_eq!(
        worker::checkpoint(
            &store,
            &mut run,
            &token,
            CompletedNode {
                node_id: "first".into(),
                result: "{}".into(),
                next_node: "$end".into(),
                next_iteration: 0,
                outputs: vec![],
                task: Some(task),
                task_update: None,
                seen: None,
            },
            started,
            clock,
        )
        .await,
        Err(RunError::AllowanceExhausted)
    );
    assert_eq!(task_count(&store).as_deref(), Some("0:0"));
    assert_eq!(
        store.text_for_test("SELECT next_node || ':' || (SELECT count(*) FROM node_result) FROM run WHERE id='run'").as_deref(),
        Some("first:0")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn task_checkpoint_charges_time_waiting_for_the_writer() {
    use crate::workers::checkpoint::{self as worker, CompletedNode};
    let dir = tempfile::tempdir().unwrap();
    let store = claimed_store(&dir.path().join("engine.db")).await;
    let clock = Arc::new(crate::test_support::clock::ControlledClock::new(
        UNIX_EPOCH + Duration::from_millis(10),
    ));
    let token = ClaimToken::new("run".into(), "worker".into(), 1).unwrap();
    let mut run = worker::resume(&store, &token, 100, clock.clone())
        .await
        .unwrap();
    let started = clock.monotonic_now();
    let (entered, entered_rx) = tokio::sync::oneshot::channel();
    let (release, release_rx) = std::sync::mpsc::channel();
    let blocker_store = store.clone();
    let blocker = tokio::spawn(async move {
        blocker_store
            .hold_writer_for_test(entered, release_rx)
            .await
    });
    entered_rx.await.unwrap();
    let seen = store.enqueued_for_test();
    let queued_store = store.clone();
    let queued_clock = clock.clone();
    let queued = tokio::spawn(async move {
        worker::checkpoint(
            &queued_store,
            &mut run,
            &token,
            CompletedNode {
                node_id: "first".into(),
                result: "{}".into(),
                next_node: "$end".into(),
                next_iteration: 0,
                outputs: vec![],
                task: Some(node_task("on-time", "on time")),
                task_update: None,
                seen: None,
            },
            started,
            queued_clock,
        )
        .await
        .unwrap();
        run.position().unwrap().remaining_ms
    });
    store.wait_enqueued_for_test(seen).await;
    clock.advance(Duration::from_millis(20));
    release.send(()).unwrap();
    blocker.await.unwrap();
    assert_eq!(queued.await.unwrap(), 30);
    assert_eq!(task_count(&store).as_deref(), Some("1:1"));
    assert_eq!(store.text_for_test("SELECT remaining_allowance_ms || ':' || (SELECT duration_ms FROM node_result WHERE run_id='run') FROM run WHERE id='run'").as_deref(), Some("30:20"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn task_is_rolled_back_when_budget_expires_inside_transaction() {
    struct ExpiringClock {
        base: crate::test_support::clock::ControlledClock,
        checks: AtomicUsize,
    }
    impl Clock for ExpiringClock {
        fn now(&self) -> SystemTime {
            self.base.now()
        }
        fn wait_until(&self, deadline: SystemTime) -> Wait<'_> {
            self.base.wait_until(deadline)
        }
        fn monotonic_now(&self) -> Instant {
            if self.checks.fetch_add(1, Ordering::SeqCst) == 1 {
                self.base.advance(Duration::from_millis(50));
            }
            self.base.monotonic_now()
        }
        fn wait_until_monotonic(&self, deadline: Instant) -> Wait<'_> {
            self.base.wait_until_monotonic(deadline)
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let store = claimed_store(&dir.path().join("engine.db")).await;
    let base =
        crate::test_support::clock::ControlledClock::new(UNIX_EPOCH + Duration::from_millis(10));
    let deadline = base.monotonic_now() + Duration::from_millis(50);
    let clock = Arc::new(ExpiringClock {
        base,
        checks: AtomicUsize::new(0),
    });
    let mut checkpoint = request("worker", 1, "first", "$end", 50);
    checkpoint.task = Some(node_task("expired", "expired"));
    checkpoint.task_budget = Some((deadline, 50));
    assert_eq!(
        store.checkpoint(checkpoint, clock).await.unwrap(),
        CheckpointOutcome::AllowanceExhausted
    );
    assert_eq!(task_count(&store).as_deref(), Some("0:0"));
    assert_eq!(store.text_for_test("SELECT next_node || ':' || remaining_allowance_ms || ':' || (SELECT count(*) FROM node_result) FROM run WHERE id='run'").as_deref(), Some("first:50:0"));
}

// Given a claimed run at a task step
// When its fence went stale, its task id is already taken, or its task breaks the task rules
// Then no task is written, no node result either, and the run keeps its position
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_or_unfenced_task_writes_nothing_and_does_not_advance() {
    let dir = tempfile::tempdir().unwrap();
    let store = claimed_store(&dir.path().join("engine.db")).await;
    let position = || {
        store.text_for_test(
            "SELECT next_node || ':' || (SELECT count(*) FROM node_result) FROM run WHERE id='run'",
        )
    };
    let with = |task: NodeTask| {
        let mut checkpoint = request("worker", 1, "first", "$end", 40);
        checkpoint.task = Some(task);
        checkpoint
    };
    // Past the claim's expiry.
    assert_eq!(
        store
            .checkpoint(with(node_task("t-stale", "x")), clock_at(100))
            .await
            .unwrap(),
        CheckpointOutcome::StaleFence
    );
    assert_eq!(task_count(&store).as_deref(), Some("0:0"));
    store
        .execute_batch_for_test(
            "INSERT INTO task(id,title,description,kind,category,state,assignee_kind,creator_kind,required_rights,evidence)
             VALUES ('taken','x','','task','x','todo','owner','owner','[]','[]');"
                .into(),
        )
        .await;
    let mut duplicate = node_task("taken", "x");
    duplicate.auto_start = true;
    assert_eq!(
        store
            .checkpoint(with(duplicate), clock_at(99))
            .await
            .unwrap(),
        CheckpointOutcome::TaskRefused(CreateResult::DuplicateId)
    );
    let mut persona = node_task("t-persona", "x");
    persona.create.task.assignee = assistant_core::kanban::Assignee::Persona(String::new());
    assert_eq!(
        store.checkpoint(with(persona), clock_at(99)).await.unwrap(),
        CheckpointOutcome::TaskRefused(CreateResult::Refused)
    );
    assert_eq!(task_count(&store).as_deref(), Some("1:0"));
    assert_eq!(
        store
            .text_for_test("SELECT count(*) || '' FROM task_auto_start")
            .as_deref(),
        Some("0"),
        "a refused task writes no automatic-start mark"
    );
    assert_eq!(position().as_deref(), Some("first:0"));
}

/// A claimed store with one workflow task, `t1`, in `state` at the default revision 0.
async fn claimed_store_with_task(path: &std::path::Path, state: &str) -> Store {
    let store = claimed_store(path).await;
    store
        .execute_batch_for_test(format!(
            "INSERT INTO task(id,title,description,kind,category,state,assignee_kind,creator_kind,creator_id,required_rights,evidence)
               VALUES ('t1','Facture','','task','factures','{state}','owner','workflow','budget','[]','[]');"
        ))
        .await;
    store
}

fn moving(task_id: &str, target: assistant_core::kanban::TaskState) -> TaskStepUpdate {
    TaskStepUpdate {
        task_id: task_id.into(),
        target,
        expected_revision: None,
        result: None,
        external_text: false,
        acting_persona: "budget".into(),
    }
}

// Given the owner's task, moved twice with a result
// When the first result is the workflow's own and the second came from outside it
// Then only the second marks the task as holding outside text
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_result_from_outside_marks_the_task_it_is_written_to() {
    use assistant_core::kanban::TaskState;
    for (external_text, marked) in [(false, "0"), (true, "1")] {
        let dir = tempfile::tempdir().unwrap();
        let store = claimed_store_with_task(&dir.path().join("engine.db"), "waiting").await;
        let mut checkpoint = request("worker", 1, "first", "second", 40);
        checkpoint.task_update = Some(TaskStepUpdate {
            result: Some("lu ailleurs".into()),
            external_text,
            ..moving("t1", TaskState::Done)
        });
        committed(store.checkpoint(checkpoint, clock_at(99)).await.unwrap());
        assert_eq!(
            store
                .text_for_test("SELECT CAST(count(*) AS TEXT) FROM task_external_text")
                .as_deref(),
            Some(marked)
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_update_writes_the_task_and_the_position_or_neither() {
    use assistant_core::kanban::TaskState;
    let dir = tempfile::tempdir().unwrap();
    let store = claimed_store_with_task(&dir.path().join("engine.db"), "waiting").await;
    let mut checkpoint = request("worker", 1, "first", "second", 40);
    checkpoint.task_update = Some(TaskStepUpdate {
        expected_revision: Some(0),
        result: Some("traitée".into()),
        ..moving("t1", TaskState::Done)
    });
    committed(store.checkpoint(checkpoint, clock_at(99)).await.unwrap());
    assert_eq!(
        store
            .text_for_test(
                "SELECT state || ':' || revision || ':' || result FROM task WHERE id='t1'"
            )
            .as_deref(),
        Some("done:1:\"traitée\"")
    );
    assert_eq!(
        store
            .text_for_test(
                "SELECT next_node || ':' || (SELECT count(*) FROM node_result) FROM run WHERE id='run'"
            )
            .as_deref(),
        Some("second:1")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_update_whose_revision_moved_writes_nothing() {
    use assistant_core::kanban::TaskState;
    let dir = tempfile::tempdir().unwrap();
    let store = claimed_store_with_task(&dir.path().join("engine.db"), "waiting").await;
    store
        .execute_batch_for_test("UPDATE task SET revision=5 WHERE id='t1'".into())
        .await;
    let mut checkpoint = request("worker", 1, "first", "second", 40);
    checkpoint.task_update = Some(TaskStepUpdate {
        expected_revision: Some(2),
        ..moving("t1", TaskState::Done)
    });
    assert_eq!(
        store.checkpoint(checkpoint, clock_at(99)).await.unwrap(),
        CheckpointOutcome::TaskUpdateRefused(TaskUpdateRefusal::RevisionChanged)
    );
    assert_eq!(
        store
            .text_for_test("SELECT state || ':' || revision FROM task WHERE id='t1'")
            .as_deref(),
        Some("waiting:5")
    );
    assert_eq!(
        store
            .text_for_test(
                "SELECT next_node || ':' || (SELECT count(*) FROM node_result) FROM run WHERE id='run'"
            )
            .as_deref(),
        Some("first:0")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workflow_closes_the_todo_task_it_created_for_its_persona() {
    use assistant_core::kanban::TaskState;
    let dir = tempfile::tempdir().unwrap();
    // `claimed_store_with_task` records a `workflow` creator linked to `budget`, and the
    // update acts for that same persona.
    let store = claimed_store_with_task(&dir.path().join("engine.db"), "todo").await;
    let mut checkpoint = request("worker", 1, "first", "second", 40);
    checkpoint.task_update = Some(moving("t1", TaskState::Done));
    committed(store.checkpoint(checkpoint, clock_at(99)).await.unwrap());
    assert_eq!(
        store
            .text_for_test("SELECT state || ':' || revision FROM task WHERE id='t1'")
            .as_deref(),
        Some("done:1")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workflow_cannot_close_a_todo_task_an_owner_created() {
    use assistant_core::kanban::TaskState;
    let dir = tempfile::tempdir().unwrap();
    let store = claimed_store_with_task(&dir.path().join("engine.db"), "todo").await;
    // The same task, but created by the owner: the close loses its only basis.
    store
        .execute_batch_for_test(
            "UPDATE task SET creator_kind='owner', creator_id=NULL WHERE id='t1'".into(),
        )
        .await;
    let mut checkpoint = request("worker", 1, "first", "second", 40);
    checkpoint.task_update = Some(moving("t1", TaskState::Done));
    assert_eq!(
        store.checkpoint(checkpoint, clock_at(99)).await.unwrap(),
        CheckpointOutcome::TaskUpdateRefused(TaskUpdateRefusal::TransitionRefused)
    );
    assert_eq!(
        store
            .text_for_test("SELECT state || ':' || revision FROM task WHERE id='t1'")
            .as_deref(),
        Some("todo:0")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workflow_cannot_close_a_todo_task_another_workflow_linked_to_another_persona() {
    use assistant_core::kanban::TaskState;
    let dir = tempfile::tempdir().unwrap();
    let store = claimed_store_with_task(&dir.path().join("engine.db"), "todo").await;
    store
        .execute_batch_for_test("UPDATE task SET creator_id='ops' WHERE id='t1'".into())
        .await;
    let mut checkpoint = request("worker", 1, "first", "second", 40);
    checkpoint.task_update = Some(moving("t1", TaskState::Done));
    assert_eq!(
        store.checkpoint(checkpoint, clock_at(99)).await.unwrap(),
        CheckpointOutcome::TaskUpdateRefused(TaskUpdateRefusal::TransitionRefused)
    );
    assert_eq!(
        store
            .text_for_test("SELECT state || ':' || revision FROM task WHERE id='t1'")
            .as_deref(),
        Some("todo:0")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_update_the_domain_forbids_writes_nothing() {
    use assistant_core::kanban::TaskState;
    let dir = tempfile::tempdir().unwrap();
    // A blocked task: no workflow may move one from there.
    let store = claimed_store_with_task(&dir.path().join("engine.db"), "blocked").await;
    let mut checkpoint = request("worker", 1, "first", "second", 40);
    checkpoint.task_update = Some(moving("t1", TaskState::Todo));
    assert_eq!(
        store.checkpoint(checkpoint, clock_at(99)).await.unwrap(),
        CheckpointOutcome::TaskUpdateRefused(TaskUpdateRefusal::TransitionRefused)
    );
    assert_eq!(
        store
            .text_for_test("SELECT state || ':' || revision FROM task WHERE id='t1'")
            .as_deref(),
        Some("blocked:0")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_update_of_a_task_that_is_not_there_writes_nothing() {
    use assistant_core::kanban::TaskState;
    let dir = tempfile::tempdir().unwrap();
    let store = claimed_store_with_task(&dir.path().join("engine.db"), "waiting").await;
    let mut checkpoint = request("worker", 1, "first", "second", 40);
    checkpoint.task_update = Some(moving("missing", TaskState::Done));
    assert_eq!(
        store.checkpoint(checkpoint, clock_at(99)).await.unwrap(),
        CheckpointOutcome::TaskUpdateRefused(TaskUpdateRefusal::NotFound)
    );
    assert_eq!(
        store
            .text_for_test(
                "SELECT next_node || ':' || (SELECT count(*) FROM node_result) FROM run WHERE id='run'"
            )
            .as_deref(),
        Some("first:0")
    );
}
