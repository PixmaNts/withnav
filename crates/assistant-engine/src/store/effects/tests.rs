use super::*;
use crate::{
    guard::Dispatching,
    store::{open_reader, open_writer},
    test_support::clock::ControlledClock,
};
use std::time::{Duration, UNIX_EPOCH};

#[tokio::test]
async fn begin_and_settle_share_fence_and_atomic_checkpoint() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("effects.db");
    let writer = open_writer(&path).unwrap();
    for sql in [
        include_str!("../migrations/event_workflow_run.sql"),
        include_str!("../migrations/workflow_pause_control.sql"),
        include_str!("../migrations/node_effect_output.sql"),
        include_str!("../migrations/definition_grant_settings.sql"),
        include_str!("../migrations/effect_checkpoint.sql"),
        include_str!("../migrations/task.sql"),
        include_str!("../migrations/task_agent.sql"),
    ] {
        writer.execute_batch(sql).unwrap();
    }
    writer.execute_batch("INSERT INTO definition_version VALUES ('workflow','wf',1,'fixture','{}'); INSERT INTO workflow(id,mode,state,active_version) VALUES ('wf','parallel','enabled',1); INSERT INTO run(id,workflow_id,definition_version,state,admission_sequence,claim_owner,claim_generation,claim_expiry,next_node,iteration,remaining_allowance_ms) VALUES ('run','wf',1,'running',1,'worker',1,100,'first',0,50);").unwrap();
    let store = Store::start_writer(path.clone(), writer, 4).unwrap();
    let clock = Arc::new(ControlledClock::new(UNIX_EPOCH + Duration::from_millis(10)));
    let token = ClaimToken::new("run".into(), "worker".into(), 1).unwrap();
    let request = BeginEffect {
        token: token.clone(),
        id: "effect".into(),
        node_id: "first".into(),
        iteration: 0,
        attempt: 0,
        class: EffectClass::NonIdempotent,
        message_id: None,
        sending_account: None,
        checkpoint: EffectCheckpoint {
            result: "result".into(),
            next_node: "second".into(),
            next_iteration: 1,
            remaining_ms: 40,
        },
    };
    let permit = Permit::issue(Dispatching::fake("effect"));
    drop(
        store
            .begin_effect(request, permit, clock.clone())
            .await
            .unwrap(),
    );
    let reader = open_reader(&path).unwrap();
    assert_eq!(
        reader
            .query_row("SELECT state FROM effect WHERE id='effect'", [], |r| r
                .get::<_, String>(
                0
            ))
            .unwrap(),
        "dispatching"
    );
    let attempt = |id: &str| BeginEffect {
        token: token.clone(),
        id: id.into(),
        node_id: "first".into(),
        iteration: 0,
        attempt: 1,
        class: EffectClass::NonIdempotent,
        message_id: None,
        sending_account: None,
        checkpoint: EffectCheckpoint {
            result: "result".into(),
            next_node: "second".into(),
            next_iteration: 1,
            remaining_ms: 40,
        },
    };
    assert!(matches!(
        store
            .begin_effect(
                attempt("other"),
                Permit::issue(Dispatching::fake("other")),
                clock.clone()
            )
            .await,
        Err(RunError::InvalidTransition)
    ));
    let checkpoint = crate::store::checkpoint::Checkpoint {
        token: token.clone(),
        node_id: "first".into(),
        iteration: 0,
        next_iteration: 1,
        result: "result".into(),
        next_node: "second".into(),
        remaining_ms: 40,
        duration_ms: None,
        outputs: vec![],
        task: None,
        task_update: None,
        seen: None,
        task_budget: None,
    };
    assert_eq!(
        store.checkpoint(checkpoint, clock.clone()).await.unwrap(),
        crate::store::checkpoint::CheckpointOutcome::EffectInFlight
    );
    assert_eq!(
        store
            .settle_sent(
                ClaimToken::new("run".into(), "old".into(), 1).unwrap(),
                "effect".into(),
                "sent".into(),
                Duration::ZERO,
                clock.clone()
            )
            .await,
        Err(RunError::StaleClaim)
    );
    assert_eq!(
        reader
            .query_row("SELECT count(*) FROM node_result", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    store
        .write(|tx| {
            tx.execute(
                "UPDATE run SET remaining_allowance_ms=20 WHERE id='run'",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    store
        .settle_sent(
            token,
            "effect".into(),
            "sent".into(),
            Duration::from_micros(1),
            clock,
        )
        .await
        .unwrap();
    let row: (String,String,i64,i64,String) = reader.query_row("SELECT e.state,r.next_node,r.iteration,r.remaining_allowance_ms,n.result FROM effect e JOIN run r ON r.id=e.run_id JOIN node_result n ON n.run_id=r.id WHERE e.id='effect'", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).unwrap();
    assert_eq!(
        row,
        ("sent".into(), "second".into(), 1, 19, "result".into())
    );
}

#[tokio::test]
async fn verifiable_recovery_fences_old_worker_and_records_safe_outcomes() {
    use crate::store::claim::ReclaimOutcome;
    use assistant_core::execution::Verification;
    for verification in [
        Verification::ConfirmedSent,
        Verification::ConfirmedNotSent,
        Verification::Inconclusive,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("verify.db");
        let writer = open_writer(&path).unwrap();
        for sql in [
            include_str!("../migrations/event_workflow_run.sql"),
            include_str!("../migrations/workflow_pause_control.sql"),
            include_str!("../migrations/node_effect_output.sql"),
            include_str!("../migrations/definition_grant_settings.sql"),
            include_str!("../migrations/effect_checkpoint.sql"),
            include_str!("../migrations/task.sql"),
            include_str!("../migrations/task_agent.sql"),
        ] {
            writer.execute_batch(sql).unwrap();
        }
        writer.execute_batch("INSERT INTO definition_version VALUES ('workflow','wf',1,'fixture','{}'); INSERT INTO workflow(id,mode,state,active_version) VALUES ('wf','parallel','enabled',1); INSERT INTO run(id,workflow_id,definition_version,state,admission_sequence,claim_owner,claim_generation,claim_expiry,next_node,iteration,remaining_allowance_ms) VALUES ('run','wf',1,'running',1,'worker',1,100,'first',0,50); INSERT INTO effect(id,run_id,node_id,iteration,attempt,effect_class,state) VALUES ('effect','run','first',0,0,'verifiable','dispatching'); INSERT INTO effect_checkpoint VALUES ('effect','result','second',1,40);").unwrap();
        let store = Store::start_writer(path.clone(), writer, 4).unwrap();
        let clock = Arc::new(ControlledClock::new(
            UNIX_EPOCH + Duration::from_millis(100),
        ));
        let hold = match store
            .reclaim_expired(
                "run".into(),
                "recovery".into(),
                50,
                clock.clone(),
                "coordinator".into(),
            )
            .await
            .unwrap()
        {
            ReclaimOutcome::Verify { hold, .. } => hold,
            other => panic!("unexpected {other:?}"),
        };
        let old = ClaimToken::new("run".into(), "worker".into(), 1).unwrap();
        assert_eq!(
            store
                .settle_tool(
                    old,
                    "effect".into(),
                    crate::store::effects::tool::ToolSettlement::Failed("failed".into()),
                    clock.clone()
                )
                .await,
            Err(RunError::StaleClaim)
        );
        store
            .resolve_verified(
                hold,
                "effect".into(),
                verification,
                "coordinator".into(),
                clock.clone(),
            )
            .await
            .unwrap();
        let reader = open_reader(&path).unwrap();
        let row: (String,String,i64,i64) = reader.query_row("SELECT r.state,e.state,(SELECT count(*) FROM task WHERE kind='incident'),(SELECT count(*) FROM node_result) FROM run r JOIN effect e ON e.run_id=r.id WHERE r.id='run'", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
        let expected = if verification == Verification::ConfirmedSent {
            ("queued", "sent", 0, 1)
        } else {
            ("stopped", "unknown", 1, 0)
        };
        assert_eq!((row.0.as_str(), row.1.as_str(), row.2, row.3), expected);
        assert!(matches!(
            store
                .reclaim_expired(
                    "run".into(),
                    "recovery".into(),
                    50,
                    clock,
                    "coordinator".into()
                )
                .await
                .unwrap(),
            ReclaimOutcome::Absent
        ));
    }
}

#[tokio::test]
async fn idempotent_reclaim_reuses_effect_key_and_failure_is_fenced() {
    use crate::store::claim::{Limits, ReclaimOutcome};
    use crate::store::effects::tool::ToolSettlement;
    struct Limit;
    impl Limits for Limit {
        fn parallel_limit(&self, _: &str) -> Option<u32> {
            Some(1)
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("retry.db");
    let writer = open_writer(&path).unwrap();
    for sql in [
        include_str!("../migrations/event_workflow_run.sql"),
        include_str!("../migrations/workflow_pause_control.sql"),
        include_str!("../migrations/node_effect_output.sql"),
        include_str!("../migrations/definition_grant_settings.sql"),
        include_str!("../migrations/effect_checkpoint.sql"),
        include_str!("../migrations/task.sql"),
        include_str!("../migrations/task_agent.sql"),
    ] {
        writer.execute_batch(sql).unwrap();
    }
    writer.execute_batch("INSERT INTO definition_version VALUES ('workflow','wf',1,'fixture','{}'); INSERT INTO workflow(id,mode,state,active_version) VALUES ('wf','parallel','enabled',1); INSERT INTO run(id,workflow_id,definition_version,state,admission_sequence,claim_owner,claim_generation,claim_expiry,next_node,iteration,remaining_allowance_ms) VALUES ('run','wf',1,'running',1,'worker',1,100,'first',0,50); INSERT INTO effect(id,run_id,node_id,iteration,attempt,effect_class,state) VALUES ('effect','run','first',0,0,'idempotent','dispatching'); INSERT INTO effect_checkpoint VALUES ('effect','result','second',1,40);").unwrap();
    let store = Store::start_writer(path.clone(), writer, 4).unwrap();
    let clock = Arc::new(ControlledClock::new(
        UNIX_EPOCH + Duration::from_millis(100),
    ));
    assert!(matches!(
        store
            .reclaim_expired(
                "run".into(),
                "recover".into(),
                20,
                clock.clone(),
                "coordinator".into()
            )
            .await
            .unwrap(),
        ReclaimOutcome::Queued
    ));
    let reader = open_reader(&path).unwrap();
    assert_eq!(
        reader
            .query_row("SELECT state FROM effect WHERE id='effect'", [], |r| r
                .get::<_, String>(
                0
            ))
            .unwrap(),
        "intent"
    );
    let token = store
        .claim_next("new".into(), 20, clock.clone(), Arc::new(Limit))
        .await
        .unwrap()
        .unwrap()
        .token;
    let request = |id: &str, attempt, class| BeginEffect {
        token: token.clone(),
        id: id.into(),
        node_id: "first".into(),
        iteration: 0,
        attempt,
        class,
        message_id: None,
        sending_account: None,
        checkpoint: EffectCheckpoint {
            result: "result".into(),
            next_node: "second".into(),
            next_iteration: 1,
            remaining_ms: 40,
        },
    };
    assert!(matches!(
        store
            .begin_effect(
                request("other", 1, EffectClass::Idempotent),
                Permit::issue(Dispatching::fake("other")),
                clock.clone()
            )
            .await,
        Err(RunError::InvalidTransition)
    ));
    assert!(matches!(
        store
            .begin_effect(
                request("effect", 1, EffectClass::Idempotent),
                Permit::issue(Dispatching::fake("effect")),
                clock.clone()
            )
            .await,
        Err(RunError::InvalidTransition)
    ));
    drop(
        store
            .begin_effect(
                request("effect", 0, EffectClass::Idempotent),
                Permit::issue(Dispatching::fake("effect")),
                clock.clone(),
            )
            .await
            .unwrap(),
    );
    assert!(matches!(
        store
            .begin_effect(
                request("effect", 0, EffectClass::Idempotent),
                Permit::issue(Dispatching::fake("effect")),
                clock.clone()
            )
            .await,
        Err(RunError::InvalidTransition)
    ));
    // The failure settles through the path the driver uses, and only once.
    assert_eq!(
        store
            .settle_tool(
                ClaimToken::new("run".into(), "worker".into(), 1).unwrap(),
                "effect".into(),
                ToolSettlement::Failed("error".into()),
                clock.clone()
            )
            .await,
        Err(RunError::StaleClaim)
    );
    store
        .settle_tool(
            token.clone(),
            "effect".into(),
            ToolSettlement::Failed("error".into()),
            clock.clone(),
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .settle_tool(
                token.clone(),
                "effect".into(),
                ToolSettlement::Failed("error".into()),
                clock.clone()
            )
            .await,
        Err(RunError::StaleClaim)
    );
    drop(
        store
            .begin_effect(
                request("effect", 0, EffectClass::Idempotent),
                Permit::issue(Dispatching::fake("effect")),
                clock,
            )
            .await
            .unwrap(),
    );
}

#[tokio::test]
async fn timed_out_effect_recovery_never_resumes_run() {
    use crate::store::runs::FinishOutcome;
    use assistant_core::execution::Verification;
    for class in ["non_idempotent", "verifiable"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("timeout.db");
        let writer = open_writer(&path).unwrap();
        for sql in [
            include_str!("../migrations/event_workflow_run.sql"),
            include_str!("../migrations/workflow_pause_control.sql"),
            include_str!("../migrations/node_effect_output.sql"),
            include_str!("../migrations/definition_grant_settings.sql"),
            include_str!("../migrations/task.sql"),
            include_str!("../migrations/task_agent.sql"),
        ] {
            writer.execute_batch(sql).unwrap();
        }
        writer.execute_batch("INSERT INTO definition_version VALUES ('workflow','wf',1,'fixture','{}'); INSERT INTO workflow(id,mode,state,active_version) VALUES ('wf','parallel','enabled',1); INSERT INTO run(id,workflow_id,definition_version,state,admission_sequence,claim_owner,claim_generation,claim_expiry,next_node,remaining_allowance_ms) VALUES ('run','wf',1,'running',1,'worker',1,100,'first',50);").unwrap();
        writer.execute("INSERT INTO effect(id,run_id,node_id,iteration,attempt,effect_class,state) VALUES ('effect','run','first',0,0,?1,'dispatching')",[class]).unwrap();
        writer
            .execute_batch(include_str!("../migrations/nested_workflow_call.sql"))
            .unwrap();
        writer
            .execute_batch(include_str!("../migrations/agent_call.sql"))
            .unwrap();
        let store = Store::start_writer(path.clone(), writer, 4).unwrap();
        let clock = Arc::new(ControlledClock::new(UNIX_EPOCH + Duration::from_millis(10)));
        store
            .finish_run(
                ClaimToken::new("run".into(), "worker".into(), 1).unwrap(),
                FinishOutcome::TimedOut,
                "first".into(),
                0,
                "coordinator".into(),
                clock,
            )
            .await
            .unwrap();
        let request = store
            .recover_timed_out_effect("run".into(), "coordinator".into())
            .await
            .unwrap();
        if class == "verifiable" {
            assert!(request.is_some());
            store
                .resolve_timed_out_verification(
                    "run".into(),
                    "effect".into(),
                    Verification::ConfirmedSent,
                    "coordinator".into(),
                )
                .await
                .unwrap();
        } else {
            assert!(request.is_none());
        }
        let reader = open_reader(&path).unwrap();
        let row:(String,String,i64)=reader.query_row("SELECT r.state,e.state,(SELECT count(*) FROM task WHERE kind='incident') FROM run r JOIN effect e ON e.run_id=r.id",[],|r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
        assert_eq!(
            row,
            if class == "verifiable" {
                ("timed_out".into(), "sent".into(), 0)
            } else {
                ("timed_out".into(), "unknown".into(), 1)
            }
        );
    }
}

#[tokio::test]
async fn recovery_driver_fences_late_verifier_and_stops_on_negative() {
    use crate::{
        effects::recovery::recover_expired_run,
        ports::verification::{VerificationFuture, VerificationRequest, Verifier},
        test_support::ports::ScriptedVerifier,
    };
    use assistant_core::execution::Verification;
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct LateVerifier {
        clock: ControlledClock,
        calls: AtomicUsize,
    }
    impl Verifier for LateVerifier {
        fn verify(&self, _: VerificationRequest) -> VerificationFuture<'_> {
            Box::pin(async move {
                self.calls.fetch_add(1, Ordering::SeqCst);
                self.clock.advance(Duration::from_millis(50));
                Verification::ConfirmedSent
            })
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("driver.db");
    let writer = open_writer(&path).unwrap();
    for sql in [
        include_str!("../migrations/event_workflow_run.sql"),
        include_str!("../migrations/workflow_pause_control.sql"),
        include_str!("../migrations/node_effect_output.sql"),
        include_str!("../migrations/definition_grant_settings.sql"),
        include_str!("../migrations/effect_checkpoint.sql"),
        include_str!("../migrations/task.sql"),
        include_str!("../migrations/task_agent.sql"),
    ] {
        writer.execute_batch(sql).unwrap();
    }
    writer.execute_batch("INSERT INTO definition_version VALUES ('workflow','wf',1,'fixture','{}'); INSERT INTO workflow(id,mode,state,active_version) VALUES ('wf','parallel','enabled',1); INSERT INTO run(id,workflow_id,definition_version,state,admission_sequence,claim_owner,claim_generation,claim_expiry,next_node,iteration,remaining_allowance_ms) VALUES ('run','wf',1,'running',1,'worker',1,100,'first',0,50); INSERT INTO effect(id,run_id,node_id,iteration,attempt,effect_class,state,message_id,sending_account) VALUES ('effect','run','first',0,0,'verifiable','dispatching','msg','account'); INSERT INTO effect_checkpoint VALUES ('effect','result','second',1,40);").unwrap();
    let store = Store::start_writer(path.clone(), writer, 4).unwrap();
    let controlled = ControlledClock::new(UNIX_EPOCH + Duration::from_millis(100));
    let clock = Arc::new(controlled.clone());
    let late = LateVerifier {
        clock: controlled,
        calls: AtomicUsize::new(0),
    };
    assert_eq!(
        recover_expired_run(
            &store,
            "run".into(),
            "recovery-1".into(),
            50,
            "coordinator".into(),
            clock.clone(),
            &late
        )
        .await,
        Err(RunError::StaleClaim)
    );
    assert_eq!(late.calls.load(Ordering::SeqCst), 1);
    let reader = open_reader(&path).unwrap();
    assert_eq!(
        reader
            .query_row("SELECT state FROM effect WHERE id='effect'", [], |r| r
                .get::<_, String>(
                0
            ))
            .unwrap(),
        "dispatching"
    );
    let verifier = ScriptedVerifier::new([Verification::ConfirmedNotSent]);
    recover_expired_run(
        &store,
        "run".into(),
        "recovery-2".into(),
        50,
        "coordinator".into(),
        clock.clone(),
        &verifier,
    )
    .await
    .unwrap();
    let calls = verifier.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].message_id.as_deref(), Some("msg"));
    assert_eq!(calls[0].sending_account.as_deref(), Some("account"));
    recover_expired_run(
        &store,
        "run".into(),
        "recovery-3".into(),
        50,
        "coordinator".into(),
        clock,
        &verifier,
    )
    .await
    .unwrap();
    let row:(String,String,i64)=reader.query_row("SELECT r.state,e.state,(SELECT count(*) FROM task WHERE kind='incident') FROM run r JOIN effect e ON e.run_id=r.id",[],|r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(row, ("stopped".into(), "unknown".into(), 1));
    assert_eq!(verifier.calls().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dropped_verifier_can_be_reclaimed_after_store_reopen() {
    use crate::{
        effects::recovery::recover_expired_run,
        ports::verification::{VerificationFuture, VerificationRequest, Verifier},
        test_support::ports::ScriptedVerifier,
    };
    use assistant_core::execution::Verification;
    struct Pending {
        entered: std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    }
    impl Verifier for Pending {
        fn verify(&self, _: VerificationRequest) -> VerificationFuture<'_> {
            Box::pin(async move {
                self.entered
                    .lock()
                    .unwrap()
                    .take()
                    .unwrap()
                    .send(())
                    .unwrap();
                std::future::pending().await
            })
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("reopen.db");
    let writer = open_writer(&path).unwrap();
    for sql in [
        include_str!("../migrations/event_workflow_run.sql"),
        include_str!("../migrations/workflow_pause_control.sql"),
        include_str!("../migrations/node_effect_output.sql"),
        include_str!("../migrations/definition_grant_settings.sql"),
        include_str!("../migrations/effect_checkpoint.sql"),
        include_str!("../migrations/task.sql"),
        include_str!("../migrations/task_agent.sql"),
    ] {
        writer.execute_batch(sql).unwrap();
    }
    writer.execute_batch("INSERT INTO definition_version VALUES ('workflow','wf',1,'fixture','{}'); INSERT INTO workflow(id,mode,state,active_version) VALUES ('wf','parallel','enabled',1); INSERT INTO run(id,workflow_id,definition_version,state,admission_sequence,claim_owner,claim_generation,claim_expiry,next_node,iteration,remaining_allowance_ms) VALUES ('run','wf',1,'running',1,'worker',1,100,'first',0,50); INSERT INTO effect(id,run_id,node_id,iteration,attempt,effect_class,state) VALUES ('effect','run','first',0,0,'verifiable','dispatching'); INSERT INTO effect_checkpoint VALUES ('effect','result','second',1,40);").unwrap();
    let store = Store::start_writer(path.clone(), writer, 4).unwrap();
    let controlled = ControlledClock::new(UNIX_EPOCH + Duration::from_millis(100));
    let clock = Arc::new(controlled.clone());
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let verifier = Arc::new(Pending {
        entered: std::sync::Mutex::new(Some(entered_tx)),
    });
    let task_store = store.clone();
    let task_clock = clock.clone();
    let task = tokio::spawn(async move {
        recover_expired_run(
            &task_store,
            "run".into(),
            "recovery-1".into(),
            50,
            "coordinator".into(),
            task_clock,
            verifier.as_ref(),
        )
        .await
    });
    entered_rx.await.unwrap();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    drop(store);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let writer = loop {
        match open_writer(&path) {
            Ok(writer) => break writer,
            Err(crate::store::StoreError::Sqlite(rusqlite::Error::SqliteFailure(ref e, _)))
                if e.code == rusqlite::ErrorCode::DatabaseBusy
                    && std::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(Duration::from_millis(10)).await
            }
            Err(error) => panic!("reopen failed: {error}"),
        }
    };
    let store = Store::start_writer(path.clone(), writer, 4).unwrap();
    controlled.advance(Duration::from_millis(50));
    let verifier = ScriptedVerifier::new([Verification::Inconclusive]);
    recover_expired_run(
        &store,
        "run".into(),
        "recovery-2".into(),
        50,
        "coordinator".into(),
        clock,
        &verifier,
    )
    .await
    .unwrap();
    let reader = open_reader(&path).unwrap();
    let state:(String,String,i64)=reader.query_row("SELECT r.state,e.state,(SELECT count(*) FROM task WHERE kind='incident') FROM run r JOIN effect e ON e.run_id=r.id",[],|r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(state, ("stopped".into(), "unknown".into(), 1));
    assert_eq!(verifier.calls().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pending_verifier_is_bounded_by_monotonic_deadline() {
    use crate::{
        effects::recovery::recover_expired_run,
        ports::verification::{VerificationFuture, VerificationRequest, Verifier},
    };
    struct Pending(std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>);
    impl Verifier for Pending {
        fn verify(&self, _: VerificationRequest) -> VerificationFuture<'_> {
            Box::pin(async move {
                self.0.lock().unwrap().take().unwrap().send(()).unwrap();
                std::future::pending().await
            })
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("deadline.db");
    let writer = open_writer(&path).unwrap();
    for sql in [
        include_str!("../migrations/event_workflow_run.sql"),
        include_str!("../migrations/workflow_pause_control.sql"),
        include_str!("../migrations/node_effect_output.sql"),
        include_str!("../migrations/definition_grant_settings.sql"),
        include_str!("../migrations/effect_checkpoint.sql"),
        include_str!("../migrations/task.sql"),
        include_str!("../migrations/task_agent.sql"),
    ] {
        writer.execute_batch(sql).unwrap();
    }
    writer.execute_batch("INSERT INTO definition_version VALUES ('workflow','wf',1,'fixture','{}'); INSERT INTO workflow(id,mode,state,active_version) VALUES ('wf','parallel','enabled',1); INSERT INTO run(id,workflow_id,definition_version,state,admission_sequence,claim_owner,claim_generation,claim_expiry,next_node,iteration,remaining_allowance_ms) VALUES ('run','wf',1,'running',1,'worker',1,100,'first',0,50); INSERT INTO effect(id,run_id,node_id,iteration,attempt,effect_class,state) VALUES ('effect','run','first',0,0,'verifiable','dispatching'); INSERT INTO effect_checkpoint VALUES ('effect','result','second',1,40);").unwrap();
    let store = Store::start_writer(path.clone(), writer, 4).unwrap();
    let controlled = ControlledClock::new(UNIX_EPOCH + Duration::from_millis(100));
    let clock = Arc::new(controlled.clone());
    let (tx, rx) = tokio::sync::oneshot::channel();
    let task_store = store.clone();
    let task_clock = clock.clone();
    let task = tokio::spawn(async move {
        let verifier = Pending(std::sync::Mutex::new(Some(tx)));
        recover_expired_run(
            &task_store,
            "run".into(),
            "recovery".into(),
            50,
            "coordinator".into(),
            task_clock,
            &verifier,
        )
        .await
    });
    rx.await.unwrap();
    controlled.advance(Duration::from_millis(50));
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap(),
        Err(RunError::StaleClaim)
    );
    let reader = open_reader(&path).unwrap();
    assert_eq!(
        reader
            .query_row("SELECT state FROM effect WHERE id='effect'", [], |r| r
                .get::<_, String>(
                0
            ))
            .unwrap(),
        "dispatching"
    );
}

// Given a tool call left unrecorded by runs in each state
// Then only the calls of runs that can still go on are held as unsettled
#[tokio::test]
async fn a_call_is_unsettled_only_while_its_run_can_resume() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let store = Store::open(&path).unwrap();
    let writer = rusqlite::Connection::open(&path).unwrap();
    writer
        .execute_batch(
            "INSERT INTO definition_version VALUES ('workflow','wf',1,'fixture','{}');
             INSERT INTO workflow(id,mode,state,active_version) VALUES ('wf','parallel','enabled',1);",
        )
        .unwrap();
    for (at, state) in [
        "queued",
        "running",
        "waiting",
        "cancelled",
        "failed",
        "timed_out",
        "stopped",
    ]
    .iter()
    .enumerate()
    {
        writer
            .execute(
                "INSERT INTO run(id,workflow_id,definition_version,state,admission_sequence,remaining_allowance_ms) VALUES (?1,'wf',1,?1,?2,50)",
                rusqlite::params![state, i64::try_from(at).unwrap() + 1],
            )
            .unwrap();
        writer
            .execute(
                "INSERT INTO effect(id,run_id,node_id,iteration,attempt,effect_class,state) VALUES ('tool:'||?1,?1,'first',0,0,'idempotent','dispatching')",
                [state],
            )
            .unwrap();
    }
    let mut unsettled = store.unsettled_tool_calls().unwrap();
    unsettled.sort();
    assert_eq!(unsettled, ["tool:queued", "tool:running", "tool:waiting"]);
    store
        .write(|tx| super::super::retire::end_invalidated(tx, "wf", 1))
        .await
        .unwrap();
    assert!(store.unsettled_tool_calls().unwrap().is_empty());
}

// Given each class a call can have, and a word that names none
// When the class is written as the `effect` table stores it and read back
// Then every class comes back as itself, under the word the table's check admits, and the other
//   word names no class
#[test]
fn a_class_reads_back_from_its_stored_word_and_no_other() {
    for (class, word) in [
        (EffectClass::Read, "read"),
        (EffectClass::Idempotent, "idempotent"),
        (EffectClass::Verifiable, "verifiable"),
        (EffectClass::NonIdempotent, "non_idempotent"),
    ] {
        assert_eq!(class_name(class), word);
        assert_eq!(class_named(word), Some(class));
    }
    assert_eq!(class_named("reads"), None);
}

// Given each class a call can have
// When recovery's SQL list of the calls it makes again is read
// Then it names exactly the classes that may be made again
#[test]
fn the_sql_list_of_repeatable_classes_is_the_one_the_classes_give() {
    let listed: Vec<&str> = sql_repeatable_effect_classes!()
        .split(',')
        .map(|word| word.trim_matches('\''))
        .collect();
    let repeatable: Vec<&str> = [
        EffectClass::Read,
        EffectClass::Idempotent,
        EffectClass::Verifiable,
        EffectClass::NonIdempotent,
    ]
    .into_iter()
    .filter(|class| class.may_be_made_again())
    .map(class_name)
    .collect();
    assert_eq!(listed, repeatable);
}
