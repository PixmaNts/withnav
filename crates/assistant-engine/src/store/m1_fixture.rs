//! Headless fixture joining unregistered store seams; not a production engine.
#![allow(clippy::disallowed_macros)]
use super::{
    Store,
    admission::{Policy, SourceProof},
    claim::{Limits, ReclaimOutcome},
    effects::{BeginEffect, EffectCheckpoint},
    open_writer,
};
use crate::{
    Permit,
    admission::ParsedEvent,
    guard::Dispatching,
    ports::actuator::{Actuator, EffectClass, EffectOutcome},
    test_support::{
        clock::ControlledClock,
        crash_points::park,
        ports::{ActuatorMode, RecordingActuator},
    },
};
use rusqlite::Transaction;
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, UNIX_EPOCH},
};

struct FixturePolicy;
impl Policy for FixturePolicy {
    fn recheck(&self, _: &Transaction<'_>, proof: &SourceProof, _: i64) -> rusqlite::Result<bool> {
        Ok(proof.source_id == "source"
            && proof.credential_id == "fixture"
            && proof.credential_version == 1)
    }
    fn accepts_new(
        &self,
        _: &Transaction<'_>,
        _: &str,
        _: &ParsedEvent,
        _: i64,
    ) -> rusqlite::Result<Vec<String>> {
        Ok(vec![])
    }
    fn allowance_ms(&self, _: &Transaction<'_>, _: &str) -> rusqlite::Result<i64> {
        Ok(50)
    }
}
struct Limit;
impl Limits for Limit {
    fn parallel_limit(&self, _: &str) -> Option<u32> {
        Some(1)
    }
}

pub(crate) fn seed(path: &Path) {
    let writer = open_writer(path).unwrap();
    for sql in [
        include_str!("migrations/event_workflow_run.sql"),
        include_str!("migrations/workflow_pause_control.sql"),
        include_str!("migrations/node_effect_output.sql"),
        include_str!("migrations/definition_grant_settings.sql"),
        include_str!("migrations/task.sql"),
        // Every state change of a task asks whether it was entrusted to an outside agent.
        include_str!("migrations/task_agent.sql"),
        include_str!("migrations/effect_checkpoint.sql"),
        // Finishing a run as cancelled or timed out also cancels the child of a nested
        // workflow call, so the journey's timeout stage needs the link table to exist.
        include_str!("migrations/nested_workflow_call.sql"),
        // Finishing a run also reads the agent step call journal to tell an outside effect in
        // doubt from a clean stop, so every stage needs that table too.
        include_str!("migrations/agent_call.sql"),
        // Finishing a run as cancelled withdraws the questions it left.
        include_str!("migrations/card.sql"),
        include_str!("migrations/card_withdrawal.sql"),
    ] {
        writer.execute_batch(sql).unwrap();
    }
    writer.execute_batch("INSERT INTO source(id,kind) VALUES ('source','fixture'); INSERT INTO definition_version VALUES ('workflow','wf',1,'fixture','{}'),('event_kind','mail.received',1,'fixture','{}'); INSERT INTO workflow(id,mode,state,active_version) VALUES ('wf','parallel','enabled',1); INSERT INTO subscription(workflow_id,kind,kind_version) VALUES ('wf','mail.received',1);").unwrap();
}

pub(crate) fn snapshot(path: &Path) -> (i64, String, String, i64, String) {
    let reader = open_writer(path).unwrap();
    reader.query_row("SELECT (SELECT count(*) FROM event), COALESCE((SELECT state FROM run LIMIT 1),'absent'), COALESCE((SELECT state FROM effect LIMIT 1),'absent'), (SELECT count(*) FROM task WHERE kind='incident'), COALESCE((SELECT next_node FROM run LIMIT 1),'')", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).unwrap()
}

pub(crate) fn counts(path: &Path) -> (i64, i64, i64, i64) {
    let reader = open_writer(path).unwrap();
    reader.query_row("SELECT (SELECT count(*) FROM run),(SELECT count(*) FROM effect),(SELECT count(*) FROM node_result),(SELECT count(*) FROM run WHERE claim_owner IS NOT NULL)", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap()
}

pub(crate) fn child(path: &Path, stage: &str, boundary: usize) {
    use std::io::Write;
    use std::sync::atomic::{AtomicBool, Ordering};
    let armed = Arc::new(AtomicBool::new(false));
    let mut writer = open_writer(path).unwrap();
    if stage == "m1-before" {
        let armed_hook = armed.clone();
        let table = [
            "event",
            "run",
            "effect",
            "node_result",
            "run",
            "run",
            "task",
        ][boundary];
        let action = [
            rusqlite::hooks::Action::SQLITE_INSERT,
            rusqlite::hooks::Action::SQLITE_UPDATE,
            rusqlite::hooks::Action::SQLITE_INSERT,
            rusqlite::hooks::Action::SQLITE_INSERT,
            rusqlite::hooks::Action::SQLITE_UPDATE,
            rusqlite::hooks::Action::SQLITE_UPDATE,
            rusqlite::hooks::Action::SQLITE_INSERT,
        ][boundary];
        writer
            .update_hook(Some(
                move |a: rusqlite::hooks::Action, db: &str, name: &str, _: i64| {
                    if armed_hook.load(Ordering::SeqCst)
                        && a == action
                        && db == "main"
                        && name == table
                    {
                        park("M1_BEFORE_COMMIT").unwrap();
                    }
                },
            ))
            .unwrap();
    }
    let store = Store::start_writer(path.to_owned(), writer, 4).unwrap();
    let clock = Arc::new(ControlledClock::new(
        UNIX_EPOCH
            + Duration::from_millis(
                if stage == "m1-resume" || stage == "m1-audit" || boundary == 6 {
                    10000
                } else {
                    10
                },
            ),
    ));
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
        if stage == "m1-audit" {
            let ids = store.timed_out_with_dispatching_effects(10).await.unwrap();
            for id in ids {
                if let Some(request) = store.recover_timed_out_effect(id.clone(), "coordinator".into()).await.unwrap() {
                    use crate::{ports::verification::Verifier, test_support::ports::ScriptedVerifier};
                    let verifier=ScriptedVerifier::new([assistant_core::execution::Verification::ConfirmedNotSent]);
                    let effect_id=request.effect_id.clone();
                    let result=verifier.verify(request).await;
                    store.resolve_timed_out_verification(id,effect_id,result,"coordinator".into()).await.unwrap();
                }
            }
            return;
        }
        let outcomes = Arc::new(Mutex::new(Vec::new()));
        let captured = outcomes.clone();
        let event = ParsedEvent::parse(br#"{"id":"event","kind":"mail.received@1","occurred":"2026-12-03T13:02:00Z","payload":{"a":1}}"#).unwrap();
        armed.store(stage == "m1-before" && boundary == 0, Ordering::SeqCst);
        store.admit_batch(SourceProof { source_id:"source".into(), credential_id:"fixture".into(), credential_version:1, signed_at_seconds:None }, vec![event], clock.clone(), Arc::new(FixturePolicy), move |out| *captured.lock().unwrap()=out.to_vec()).await.unwrap();
        armed.store(false, Ordering::SeqCst);
        if stage == "m1-resume" || boundary == 6 {
            assert!(matches!(outcomes.lock().unwrap().as_slice(), [assistant_api::input::Admission::Admitted { admission_id: 1 } | assistant_api::input::Admission::Duplicate { admission_id: 1 }]));
        } else {
            assert_eq!(*outcomes.lock().unwrap(), vec![assistant_api::input::Admission::Admitted { admission_id: 1 }]);
        }
        if stage == "m1-after" && boundary == 0 { park("M1_AFTER_COMMIT").unwrap(); }
        // Fan-out has no definition-to-entry-node adapter yet.
        armed.store(stage == "m1-before" && boundary == 5, Ordering::SeqCst);
        store.write(|tx| { tx.execute("UPDATE run SET next_node='effect' WHERE next_node IS NULL", [])?; Ok(()) }).await.unwrap();
        armed.store(false, Ordering::SeqCst);
        if stage == "m1-after" && boundary == 5 { park("M1_AFTER_COMMIT").unwrap(); }
        if stage == "m1-resume" || (matches!(stage, "m1-before" | "m1-after") && boundary == 6) {
            armed.store(stage == "m1-before" && boundary == 6, Ordering::SeqCst);
            match store.reclaim_expired("event:1:wf".into(), "recovery".into(), 100, clock.clone(), "coordinator".into()).await.unwrap() {
                ReclaimOutcome::Stopped => {
                    if stage == "m1-after" && boundary == 6 { park("M1_AFTER_COMMIT").unwrap(); }
                    return;
                },
                ReclaimOutcome::Absent | ReclaimOutcome::Queued => {},
                ReclaimOutcome::Verify { .. } => panic!("unexpected verification"),
            }
        }
        let state: String = store.read(|tx| tx.query_row("SELECT state FROM run WHERE id='event:1:wf'", [], |r| r.get(0))).unwrap();
        if state == "succeeded" || state == "stopped" { return; }
        armed.store(stage == "m1-before" && boundary == 1, Ordering::SeqCst);
        let claimed = store.claim_next("worker".into(), 100, clock.clone(), Arc::new(Limit)).await.unwrap().unwrap();
        armed.store(false, Ordering::SeqCst);
        if stage == "m1-after" && boundary == 1 { park("M1_AFTER_COMMIT").unwrap(); }
        let position = store.checkpoint_position(claimed.token.clone(), clock.clone()).await.unwrap();
        if position.next_node == "effect" {
            let class = if stage == "m1-timeout-verify" { EffectClass::Verifiable } else { EffectClass::NonIdempotent };
            let request = BeginEffect { token: claimed.token.clone(), id:"effect".into(), node_id:"effect".into(), iteration:0, attempt:0, class, message_id:None, sending_account:None, checkpoint:EffectCheckpoint { result:"sent".into(), next_node:"done".into(), next_iteration:1, remaining_ms:40 } };
            armed.store(stage == "m1-before" && boundary == 2, Ordering::SeqCst);
            let permit = store.begin_effect(request, Permit::issue(Dispatching::fake("effect")), clock.clone()).await.unwrap();
            armed.store(false, Ordering::SeqCst);
            if stage == "m1-after" && boundary == 2 { park("M1_AFTER_COMMIT").unwrap(); }
            if matches!(stage, "m1-timeout" | "m1-timeout-verify") {
                store.finish_run(claimed.token.clone(), super::runs::FinishOutcome::TimedOut, "effect".into(), 0, "coordinator".into(), clock.clone()).await.unwrap();
                park("M1_TIMEOUT_COMMITTED").unwrap();
            }
            use crate::ports::clock::Clock;
            let actuator = RecordingActuator::new(EffectClass::NonIdempotent, [ActuatorMode::Success]);
            let started = clock.monotonic_now();
            assert_eq!(actuator.perform(permit, "send".into()).await, EffectOutcome::Succeeded(()));
            clock.advance(Duration::from_millis(4));
            let elapsed = clock.monotonic_now().checked_duration_since(started).unwrap();
            let mut log = std::fs::OpenOptions::new().create(true).append(true).open(path.with_extension("deliveries")).unwrap();
            writeln!(log, "delivery").unwrap(); log.sync_all().unwrap();
            armed.store(stage == "m1-before" && boundary == 3, Ordering::SeqCst);
            store.settle_sent(claimed.token.clone(), "effect".into(), "sent".into(), elapsed, clock.clone()).await.unwrap();
            armed.store(false, Ordering::SeqCst);
            if stage == "m1-after" && boundary == 3 { park("M1_AFTER_COMMIT").unwrap(); }
        }
        armed.store(stage == "m1-before" && boundary == 4, Ordering::SeqCst);
        store.finish_run(claimed.token, super::runs::FinishOutcome::Succeeded, "done".into(), 1, "coordinator".into(), clock.clone()).await.unwrap();
        if stage == "m1-after" && boundary == 4 { park("M1_AFTER_COMMIT").unwrap(); }
    });
}
