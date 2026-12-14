#![allow(clippy::disallowed_macros)]
use super::*;
use crate::ports::clock::Wait;
use crate::store::{
    checkpoint::{Checkpoint, CheckpointOutcome},
    open_reader, open_writer,
};
use crate::workers::claim::claim_loop;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

struct Time(AtomicI64);
impl Clock for Time {
    fn now(&self) -> SystemTime {
        UNIX_EPOCH + Duration::from_millis(self.0.load(Ordering::SeqCst) as u64)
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
struct Limit;
impl Limits for Limit {
    fn parallel_limit(&self, _: &str) -> Option<u32> {
        Some(2)
    }
}

fn fixture() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let db = open_writer(&path).unwrap();
    for sql in [
        include_str!("../migrations/event_workflow_run.sql"),
        include_str!("../migrations/workflow_pause_control.sql"),
        include_str!("../migrations/node_effect_output.sql"),
        include_str!("../migrations/definition_grant_settings.sql"),
    ] {
        db.execute_batch(sql).unwrap();
    }
    db.execute_batch("INSERT INTO definition_version VALUES ('workflow','wf',1,'fixture','{}'); INSERT INTO workflow(id,mode,state,active_version) VALUES ('wf','parallel','enabled',1); INSERT INTO run(id,workflow_id,definition_version,state,admission_sequence,remaining_allowance_ms,next_node) VALUES ('r1','wf',1,'queued',1,100,'first'),('r2','wf',1,'queued',2,100,'first'),('r3','wf',1,'queued',3,100,'first');").unwrap();
    let store = Store::start_writer(path, db, 8).unwrap();
    (dir, store)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claim_generation_fences_superseded_worker() {
    let (_dir, store) = fixture();
    let clock = Arc::new(Time(AtomicI64::new(10)));
    let limits = Arc::new(Limit);
    let (a, b) = tokio::join!(
        store.claim_next("a".into(), 10, clock.clone(), limits.clone()),
        store.claim_next("b".into(), 10, clock.clone(), limits.clone())
    );
    let mut claims = [a.unwrap().unwrap(), b.unwrap().unwrap()];
    claims.sort_by(|a, b| a.token.run_id().cmp(b.token.run_id()));
    assert_eq!(
        (claims[0].token.run_id(), claims[1].token.run_id()),
        ("r1", "r2")
    );
    assert!(
        store
            .claim_next("c".into(), 10, clock.clone(), limits.clone())
            .await
            .unwrap()
            .is_none()
    );
    let old = claims[0].clone();
    assert_eq!((old.token.generation(), old.expires_at), (1, 20));
    clock.0.store(11, Ordering::SeqCst);
    assert_eq!(
        store
            .renew_claim(old.token.clone(), 5, clock.clone())
            .await
            .unwrap(),
        20
    );
    assert_eq!(
        open_reader(&store.path)
            .unwrap()
            .query_row("SELECT claim_expiry FROM run WHERE id='r1'", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        20
    );
    assert_eq!(
        store
            .renew_claim(old.token.clone(), 20, clock.clone())
            .await
            .unwrap(),
        31
    );
    assert_eq!(
        open_reader(&store.path)
            .unwrap()
            .query_row("SELECT claim_expiry FROM run WHERE id='r1'", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        31
    );
    clock.0.store(31, Ordering::SeqCst);
    assert_eq!(
        store
            .renew_claim(old.token.clone(), 20, clock.clone())
            .await,
        Err(RunError::StaleClaim)
    );
    assert!(matches!(
        store
            .reclaim_expired(
                "r1".into(),
                "recovery".into(),
                10,
                clock.clone(),
                "coordinator".into()
            )
            .await
            .unwrap(),
        ReclaimOutcome::Queued
    ));
    let new = store
        .claim_next("a".into(), 10, clock.clone(), limits.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!((new.token.run_id(), new.token.generation()), ("r1", 2));
    assert_eq!(
        store
            .renew_claim(old.token.clone(), 20, clock.clone())
            .await,
        Err(RunError::StaleClaim)
    );
    let checkpoint = |token: &ClaimToken| Checkpoint {
        token: token.clone(),
        node_id: "first".into(),
        iteration: 0,
        next_iteration: 0,
        result: "{}".into(),
        next_node: "second".into(),
        remaining_ms: 90,
        duration_ms: None,
        outputs: vec![],
        task: None,
        task_update: None,
        task_budget: None,
    };
    assert_eq!(
        store
            .checkpoint(checkpoint(&old.token), clock.clone())
            .await
            .unwrap(),
        CheckpointOutcome::StaleFence
    );
    assert_eq!(
        store
            .checkpoint(checkpoint(&new.token), clock.clone())
            .await
            .unwrap(),
        CheckpointOutcome::Committed
    );
    let reader = open_reader(&store.path).unwrap();
    assert_eq!(
        reader
            .query_row(
                "SELECT count(*) FROM node_result WHERE run_id='r1'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn worker_loop_obeys_queued_turn_and_stops_when_none_eligible() {
    let (_dir, store) = fixture();
    store
        .write(|tx| {
            tx.execute("UPDATE workflow SET mode='queued' WHERE id='wf'", [])?;
            tx.execute("UPDATE run SET state='waiting' WHERE id='r1'", [])?;
            Ok(())
        })
        .await
        .unwrap();
    let clock = Arc::new(Time(AtomicI64::new(1)));
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let out = seen.clone();
    claim_loop(
        &store,
        "worker",
        10,
        clock.clone(),
        Arc::new(Limit),
        move |claim| {
            out.lock().unwrap().push(claim.token.run_id().to_owned());
            async {}
        },
    )
    .await
    .unwrap();
    assert!(seen.lock().unwrap().is_empty());
    store
        .write(|tx| {
            tx.execute("UPDATE run SET state='succeeded' WHERE id='r1'", [])?;
            Ok(())
        })
        .await
        .unwrap();
    let out = seen.clone();
    claim_loop(&store, "worker", 10, clock, Arc::new(Limit), move |claim| {
        out.lock().unwrap().push(claim.token.run_id().to_owned());
        async {}
    })
    .await
    .unwrap();
    assert_eq!(&*seen.lock().unwrap(), &["r2"]);
}

#[tokio::test]
async fn unavailable_limits_are_skipped_and_exhausted_generation_is_reported() {
    struct Selective;
    impl Limits for Selective {
        fn parallel_limit(&self, workflow: &str) -> Option<u32> {
            (workflow != "wf").then_some(1)
        }
    }
    let (_dir, store) = fixture();
    store.write(|tx| {
        tx.execute_batch("INSERT INTO definition_version VALUES ('workflow','wf2',1,'fixture','{}'); INSERT INTO workflow(id,mode,state,active_version) VALUES ('wf2','parallel','enabled',1); INSERT INTO run(id,workflow_id,definition_version,state,admission_sequence,remaining_allowance_ms) VALUES ('other','wf2',1,'queued',4,100);")?;
        Ok(())
    }).await.unwrap();
    let clock = Arc::new(Time(AtomicI64::new(10)));
    let selected = store
        .claim_next("w".into(), 10, clock.clone(), Arc::new(Selective))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(selected.token.run_id(), "other");
    store.write(|tx| {
        tx.execute("UPDATE run SET claim_generation=?1 WHERE id IN ('r1','r2','r3')", [i64::MAX])?;
        tx.execute("UPDATE run SET state='queued', claim_owner=NULL, claim_expiry=NULL WHERE id='other'", [])?;
        Ok(())
    }).await.unwrap();
    let selected = store
        .claim_next("w".into(), 10, clock.clone(), Arc::new(Limit))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(selected.token.run_id(), "other");
    assert_eq!(
        store
            .claim_next("w".into(), 10, clock, Arc::new(Limit))
            .await
            .unwrap_err(),
        RunError::GenerationExhausted
    );
}

#[tokio::test]
async fn generation_limit_is_shared_by_claim_and_checkpoint() {
    let (_dir, store) = fixture();
    store
        .write(|tx| {
            tx.execute(
                "UPDATE run SET claim_generation=?1 WHERE id='r1'",
                [i64::MAX - 1],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let clock = Arc::new(Time(AtomicI64::new(10)));
    let claimed = store
        .claim_next("worker".into(), 10, clock.clone(), Arc::new(Limit))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(claimed.token.generation(), i64::MAX as u64);
    let checkpoint = Checkpoint {
        token: claimed.token.clone(),
        node_id: "first".into(),
        iteration: 0,
        next_iteration: 0,
        result: "{}".into(),
        next_node: "next".into(),
        remaining_ms: 90,
        duration_ms: None,
        outputs: vec![],
        task: None,
        task_update: None,
        task_budget: None,
    };
    assert_eq!(
        store.checkpoint(checkpoint, clock.clone()).await.unwrap(),
        CheckpointOutcome::Committed
    );
    store
        .write(|tx| {
            tx.execute(
                "UPDATE run SET state='queued', claim_owner=NULL, claim_expiry=NULL WHERE id='r1'",
                [],
            )?;
            tx.execute(
                "UPDATE run SET state='succeeded' WHERE id IN ('r2','r3')",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(
        store
            .claim_next("worker".into(), 10, clock, Arc::new(Limit))
            .await
            .unwrap_err(),
        RunError::GenerationExhausted
    );
    let reader = open_reader(&store.path).unwrap();
    let row: (String, i64, Option<String>) = reader
        .query_row(
            "SELECT state, claim_generation, claim_owner FROM run WHERE id='r1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(row, ("queued".into(), i64::MAX, None));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queued_renewal_samples_time_after_writer_lock() {
    let (_dir, store) = fixture();
    let clock = Arc::new(Time(AtomicI64::new(10)));
    let claimed = store
        .claim_next("worker".into(), 10, clock.clone(), Arc::new(Limit))
        .await
        .unwrap()
        .unwrap();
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
            .renew_claim(claimed.token, 10, queued_clock)
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        while store.sender.capacity() == store.sender.max_capacity() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    clock.0.store(20, Ordering::SeqCst);
    release_tx.send(()).unwrap();
    blocker.await.unwrap().unwrap();
    assert_eq!(queued.await.unwrap(), Err(RunError::StaleClaim));
}

#[tokio::test]
async fn busy_writer_and_invalid_lease_are_reported_without_changing_claim() {
    let (_dir, store) = fixture();
    let clock = Arc::new(Time(AtomicI64::new(10)));
    assert_eq!(
        store
            .claim_next("worker".into(), 0, clock.clone(), Arc::new(Limit))
            .await
            .unwrap_err(),
        RunError::InvalidExpiry
    );
    let claimed = store
        .claim_next("worker".into(), 10, clock.clone(), Arc::new(Limit))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        store
            .renew_claim(claimed.token.clone(), -1, clock.clone())
            .await,
        Err(RunError::InvalidExpiry)
    );
    let mut competing = open_writer(&store.path).unwrap();
    let tx = competing
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    assert_eq!(
        store
            .renew_claim(claimed.token.clone(), 10, clock.clone())
            .await,
        Err(RunError::StoreBusy)
    );
    drop(tx);
    let expiry: i64 = open_reader(&store.path)
        .unwrap()
        .query_row("SELECT claim_expiry FROM run WHERE id='r1'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(expiry, 20);
}

// Given queued runs without a position: one triggered by an event from source `demo`, one by an
//   event from another source, and one no event started
// When a caller scoped to the `demo` source claims
// Then it gets the demo run alone, positioned at its pinned definition's first step, and the
//   other two stay queued without a position
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_scoped_claim_takes_only_its_runs_and_binds_their_entry() {
    struct DemoOnly;
    impl Limits for DemoOnly {
        fn parallel_limit(&self, _: &str) -> Option<u32> {
            Some(1)
        }
        fn claims_source(&self, source: Option<&str>) -> bool {
            source == Some("demo")
        }
    }
    let (_dir, store) = fixture();
    store.write(|tx| {
        tx.execute_batch(r#"
            UPDATE run SET state='cancelled' WHERE id IN ('r1','r2','r3');
            INSERT INTO definition_version VALUES ('workflow','steps',1,'fixture','{"steps":[{"id":"entry"},{"id":"later"}]}');
            INSERT INTO workflow(id,mode,state,active_version) VALUES ('steps','parallel','enabled',1);
            INSERT INTO source(id,kind) VALUES ('demo','demo'),('mail','mail');
            INSERT INTO event(admission_id,source_id,event_id,kind,kind_version,trust,occurred,received,admission_sequence,content_hash)
              VALUES (1,'demo','e1','k',1,'external','2026-12-01T00:00:00Z',1,10,'h'),(2,'mail','e2','k',1,'external','2026-12-01T00:00:00Z',1,11,'h');
            INSERT INTO run(id,event_admission_id,workflow_id,definition_version,state,admission_sequence,remaining_allowance_ms)
              VALUES ('from-mail',2,'steps',1,'queued',11,100),('from-demo',1,'steps',1,'queued',10,100),('no-event',NULL,'steps',1,'queued',12,100);
        "#)?;
        Ok(())
    }).await.unwrap();
    let clock = Arc::new(Time(AtomicI64::new(10)));
    let claimed = store
        .claim_next("w".into(), 10, clock.clone(), Arc::new(DemoOnly))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(claimed.token.run_id(), "from-demo");
    assert_eq!(
        store
            .checkpoint_position(claimed.token, clock.clone())
            .await
            .unwrap()
            .next_node,
        "entry"
    );
    assert_eq!(
        store
            .claim_next("w".into(), 10, clock, Arc::new(DemoOnly))
            .await
            .unwrap(),
        None
    );
    let reader = open_reader(&store.path).unwrap();
    let others: Vec<(String, String, Option<String>)> = reader
        .prepare(
            "SELECT id,state,next_node FROM run WHERE id IN ('from-mail','no-event') ORDER BY id",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        others,
        [
            ("from-mail".to_owned(), "queued".to_owned(), None),
            ("no-event".to_owned(), "queued".to_owned(), None)
        ]
    );
}

// Given expired claims of a run from another source (expiring first) and of a demo-source run
// When expired claims are listed for the demo source, one at a time
// Then the demo run is found: another source's runs never fill the batch
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn expired_claims_are_listed_by_source() {
    let (_dir, store) = fixture();
    store.write(|tx| {
        tx.execute_batch(r#"
            INSERT INTO source(id,kind) VALUES ('demo','demo'),('mail','mail');
            INSERT INTO event(admission_id,source_id,event_id,kind,kind_version,trust,occurred,received,admission_sequence,content_hash)
              VALUES (1,'demo','e1','k',1,'external','2026-12-01T00:00:00Z',1,10,'h'),(2,'mail','e2','k',1,'external','2026-12-01T00:00:00Z',1,11,'h');
            UPDATE run SET state='running', claim_owner='w', claim_generation=1, claim_expiry=1, event_admission_id=2 WHERE id='r1';
            UPDATE run SET state='running', claim_owner='w', claim_generation=1, claim_expiry=2, event_admission_id=1 WHERE id='r2';
        "#)?;
        Ok(())
    }).await.unwrap();
    let clock = Arc::new(Time(AtomicI64::new(10)));
    assert_eq!(
        store
            .expired_runs(1, Some("demo"), clock.clone())
            .await
            .unwrap(),
        ["r2"]
    );
    assert_eq!(
        store.expired_runs(5, None, clock).await.unwrap(),
        ["r1", "r2"]
    );
}

// Given a webhook run whose workflow names a persona that does not exist, with an open pause
//   control row, and a mail run and an eventless run of a workflow whose control row is paused
// When runs are claimed, then the first workflow's control row is removed
// Then the webhook run is kept back while its control row exists (a missing persona blocks like
//   a paused one), the mail and eventless runs are claimed as before since the barrier only
//   concerns webhook runs, and without a row the webhook run is claimed as it always was
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_pause_barrier_holds_only_webhook_runs_of_controlled_workflows() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let db = open_writer(&path).unwrap();
    for sql in [
        include_str!("../migrations/event_workflow_run.sql"),
        include_str!("../migrations/workflow_pause_control.sql"),
        include_str!("../migrations/node_effect_output.sql"),
        include_str!("../migrations/definition_grant_settings.sql"),
    ] {
        db.execute_batch(sql).unwrap();
    }
    // A dangling persona id cannot be written with foreign keys on; it stands for a row the
    // engine did not write.
    db.execute_batch(r#"
        PRAGMA foreign_keys=OFF;
        INSERT INTO definition_version VALUES ('workflow','ghosted',1,'fixture','{}'),('workflow','free',1,'fixture','{}');
        INSERT INTO workflow(id,persona_id,mode,state,active_version) VALUES ('ghosted','ghost','parallel','enabled',1);
        PRAGMA foreign_keys=ON;
        INSERT INTO workflow(id,mode,state,active_version) VALUES ('free','parallel','enabled',1);
        INSERT INTO source(id,kind) VALUES ('webhook','webhook'),('mail','mail');
        INSERT INTO event(admission_id,source_id,event_id,kind,kind_version,trust,occurred,received,admission_sequence,content_hash)
          VALUES (1,'webhook','e1','k',1,'external','2026-12-01T00:00:00Z',1,1,'h'),(2,'mail','e2','k',1,'external','2026-12-01T00:00:00Z',1,2,'h');
        INSERT INTO run(id,event_admission_id,workflow_id,definition_version,state,admission_sequence,remaining_allowance_ms)
          VALUES ('hook',1,'ghosted',1,'queued',1,100),('mail',2,'free',1,'queued',2,100),('bare',NULL,'free',1,'queued',3,100);
        INSERT INTO workflow_pause_control(workflow_id,paused) VALUES ('ghosted',0),('free',1);
    "#).unwrap();
    let store = Store::start_writer(path, db, 8).unwrap();
    let clock = Arc::new(Time(AtomicI64::new(10)));
    let mut claimed = Vec::new();
    while let Some(run) = store
        .claim_next("w".into(), 10, clock.clone(), Arc::new(Limit))
        .await
        .unwrap()
    {
        claimed.push(run.token.run_id().to_owned());
    }
    assert_eq!(claimed, ["mail", "bare"]);
    store
        .write(|tx| {
            tx.execute(
                "DELETE FROM workflow_pause_control WHERE workflow_id='ghosted'",
                [],
            )
        })
        .await
        .unwrap();
    let run = store
        .claim_next("w".into(), 10, clock, Arc::new(Limit))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(run.token.run_id(), "hook");
}
