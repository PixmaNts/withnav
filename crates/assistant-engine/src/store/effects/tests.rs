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
        include_str!("../migrations/node_effect_output.sql"),
        include_str!("../migrations/definition_grant_settings.sql"),
        include_str!("../migrations/effect_checkpoint.sql"),
        include_str!("../migrations/task.sql"),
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
            include_str!("../migrations/node_effect_output.sql"),
            include_str!("../migrations/definition_grant_settings.sql"),
            include_str!("../migrations/effect_checkpoint.sql"),
            include_str!("../migrations/task.sql"),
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
                .settle_failed(old, "effect".into(), "failed".into(), clock.clone())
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
        include_str!("../migrations/node_effect_output.sql"),
        include_str!("../migrations/definition_grant_settings.sql"),
        include_str!("../migrations/effect_checkpoint.sql"),
        include_str!("../migrations/task.sql"),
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
    assert_eq!(
        store
            .settle_failed(
                ClaimToken::new("run".into(), "worker".into(), 1).unwrap(),
                "effect".into(),
                "error".into(),
                clock.clone()
            )
            .await,
        Err(RunError::StaleClaim)
    );
    store
        .settle_failed(
            token.clone(),
            "effect".into(),
            "error".into(),
            clock.clone(),
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .settle_failed(
                token.clone(),
                "effect".into(),
                "error".into(),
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
            include_str!("../migrations/node_effect_output.sql"),
            include_str!("../migrations/definition_grant_settings.sql"),
            include_str!("../migrations/task.sql"),
        ] {
            writer.execute_batch(sql).unwrap();
        }
        writer.execute_batch("INSERT INTO definition_version VALUES ('workflow','wf',1,'fixture','{}'); INSERT INTO workflow(id,mode,state,active_version) VALUES ('wf','parallel','enabled',1); INSERT INTO run(id,workflow_id,definition_version,state,admission_sequence,claim_owner,claim_generation,claim_expiry,next_node,remaining_allowance_ms) VALUES ('run','wf',1,'running',1,'worker',1,100,'first',50);").unwrap();
        writer.execute("INSERT INTO effect(id,run_id,node_id,iteration,attempt,effect_class,state) VALUES ('effect','run','first',0,0,?1,'dispatching')",[class]).unwrap();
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
