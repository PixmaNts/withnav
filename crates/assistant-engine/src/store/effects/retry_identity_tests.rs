use super::*;
use crate::{
    guard::Dispatching,
    store::{open_reader, open_writer},
    test_support::clock::ControlledClock,
};
use std::time::{Duration, UNIX_EPOCH};

#[tokio::test]
async fn definite_retry_preserves_message_and_account_identity() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("identity.db");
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
    let request = |message: Option<&str>, account: Option<&str>, result: &str| BeginEffect {
        token: token.clone(),
        id: "effect".into(),
        node_id: "first".into(),
        iteration: 0,
        attempt: 0,
        class: EffectClass::Verifiable,
        message_id: message.map(str::to_owned),
        sending_account: account.map(str::to_owned),
        checkpoint: EffectCheckpoint {
            result: result.into(),
            next_node: "second".into(),
            next_iteration: 1,
            remaining_ms: 40,
        },
    };
    let permit = || Permit::issue(Dispatching::fake("effect"));
    drop(
        store
            .begin_effect(
                request(Some("message"), Some("account"), "original"),
                permit(),
                clock.clone(),
            )
            .await
            .unwrap(),
    );
    store
        .settle_tool(
            token.clone(),
            "effect".into(),
            crate::store::effects::tool::ToolSettlement::Failed("failure".into()),
            clock.clone(),
        )
        .await
        .unwrap();
    let reader = open_reader(&path).unwrap();
    let snapshot = || {
        reader.query_row("SELECT e.state,e.message_id,e.sending_account,e.outcome,c.node_result,c.next_node,c.next_iteration,c.remaining_ms,r.state,r.next_node,r.iteration,r.claim_generation FROM effect e JOIN effect_checkpoint c ON c.effect_id=e.id JOIN run r ON r.id=e.run_id WHERE e.id='effect'", [], |r| Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,Option<String>>(2)?,r.get::<_,Option<String>>(3)?,r.get::<_,String>(4)?,r.get::<_,String>(5)?,r.get::<_,i64>(6)?,r.get::<_,i64>(7)?,r.get::<_,String>(8)?,r.get::<_,String>(9)?,r.get::<_,i64>(10)?,r.get::<_,i64>(11)?))).unwrap()
    };
    let before = snapshot();
    for (message, account) in [
        (Some("different"), Some("account")),
        (Some("message"), Some("different")),
        (None, Some("account")),
        (Some("message"), None),
    ] {
        assert!(matches!(
            store
                .begin_effect(
                    request(message, account, "mutated"),
                    permit(),
                    clock.clone()
                )
                .await,
            Err(RunError::InvalidTransition)
        ));
        assert_eq!(snapshot(), before);
    }
    drop(
        store
            .begin_effect(
                request(Some("message"), Some("account"), "original"),
                permit(),
                clock,
            )
            .await
            .unwrap(),
    );
    assert_eq!(snapshot().0, "dispatching");
}
