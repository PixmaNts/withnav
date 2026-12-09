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
        .settle_sent(token, "effect".into(), "sent".into(), clock)
        .await
        .unwrap();
    let row: (String,String,i64,i64,String) = reader.query_row("SELECT e.state,r.next_node,r.iteration,r.remaining_allowance_ms,n.result FROM effect e JOIN run r ON r.id=e.run_id JOIN node_result n ON n.run_id=r.id WHERE e.id='effect'", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).unwrap();
    assert_eq!(
        row,
        ("sent".into(), "second".into(), 1, 40, "result".into())
    );
}
