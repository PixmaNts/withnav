//! The retention purge over runs real workflows made: what a reader sees afterwards, that an
//! erased event is still a duplicate, and when the worker purges.

use super::ask::{approved, pending_card};
use super::branch::{fresh, started};
use super::callable::callable_definition;
use super::*;
use crate::ports::models::{Decision, ModelCall, Usage};
use crate::test_support::ports::ScriptedModels;
use crate::{ClockConfirmed, RetentionSaved, WorkflowCall};
use assistant_api::admin::AdminRetentionWrite;
use assistant_core::time::instant;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// A workflow whose decision takes a note's text and writes the branch taken.
fn deciding() -> Value {
    json!({"lang":1,"kind":"workflow","id":"tri","persona":"budget","mode":"parallel",
        "sensitivity":"private","inputs":[],"subscribe":[{"event":"owner.note@1"}],
        "limits":{"allowance_s":60},"outputs":{"label":{"type":"string"}},"steps":[
        {"id":"triage","decide":{"question":"Laquelle ?","arguments":{"text":"event.payload.text"},
            "answers":{"first":[],"unsure":[]}}},
        {"id":"keep","output":{"label":"triage.decision"}}]})
}

/// `n` days of an engine that keeps running, with its daily purge; the runs erased.
async fn days(engine: &Engine, clock: &ControlledClock, n: u32) -> u64 {
    let mut erased = 0;
    for _ in 0..n {
        clock.advance(DAY);
        erased += engine.purge_finished_runs().await.unwrap();
    }
    erased
}

fn stored(engine: &Engine, sql: &'static str) -> Option<String> {
    engine.store.text_for_test(sql)
}

// Given a decision run, a call run and a one-off clock run, all finished
// When 31 days pass and the purge runs
// Then each still lists with its state, dates and outputs, marked erased; the decision's token
//   counts stay and its choice is gone; and the same note, a changed note, the same call, a
//   changed call and the clock instant are answered exactly as they were before the purge
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_erased_run_says_so_and_its_event_is_still_refused_as_a_duplicate() {
    let (_dir, clock, engine) = fresh();
    let models = Arc::new(ScriptedModels::default());
    models.push_decision(ModelCall {
        result: Ok(Decision::Answer(0)),
        usage: Usage {
            input_tokens: Some(7),
            output_tokens: Some(2),
        },
        elapsed: Duration::from_millis(12),
    });
    engine.set_models(models);
    approved(&engine, &deciding()).await;
    let mut callable = callable_definition("classe", &["coordinator"], &[]);
    callable["steps"].as_array_mut().unwrap().remove(0);
    approved(&engine, &callable).await;
    approved(
        &engine,
        &json!({
            "lang": 1, "kind": "workflow", "id": "reveil", "persona": "budget",
            "mode": "parallel", "sensitivity": "private", "inputs": [],
            "subscribe": [{"event": "clock.once@1", "at": "2026-12-09T10:05:00+01:00"}],
            "limits": {"allowance_s": 60}, "outputs": {"hour": {"type": "integer"}},
            "steps": [{"id": "stamp", "output": {"hour": "dates.hour(now)"}}]
        }),
    )
    .await;

    let note = started(
        engine
            .run_owner_note("tri", "ref", "texte privé", None)
            .await
            .unwrap(),
    );
    let call = async |request: &str, reference: &str| {
        engine
            .call_workflow(
                "coordinator",
                request,
                "classe",
                json!({"reference": reference}),
            )
            .await
            .unwrap()
    };
    let WorkflowCall::Admitted { run_id: called } = call("req", "R-1").await else {
        panic!("the call was refused");
    };
    engine.drain_runs().await.unwrap();
    clock.advance(Duration::from_secs(10 * 60));
    engine.wake_due_clocks().await.unwrap();

    let list = || engine.runs(&RunQuery::default()).unwrap().items;
    // Everything that could start or repeat a run, as the engine answers it.
    let answers = async || {
        let replies = format!(
            "{:?} {:?} {:?} {:?} {:?} {:?}",
            engine
                .run_owner_note("tri", "ref", "texte privé", None)
                .await
                .unwrap(),
            engine
                .run_owner_note("tri", "ref", "autre texte", None)
                .await
                .unwrap(),
            call("req", "R-1").await,
            call("req", "R-2").await,
            engine
                .workflow_call_state("coordinator", "req", "classe")
                .unwrap(),
            engine.wake_due_clocks().await.unwrap(),
        );
        (replies, list().len())
    };
    let before = answers().await;
    assert!(
        before.0.contains("Duplicate") && before.0.contains("Conflict"),
        "{before:?}"
    );
    assert_eq!(before.1, 3);
    let shown = engine.run(&note.run_id).unwrap().unwrap();
    assert_eq!(shown.path[0].decision.as_deref(), Some("first"));
    assert_eq!(shown.item.detail_erased_at, None);

    assert_eq!(engine.purge_finished_runs().await.unwrap(), 0);
    assert_eq!(days(&engine, &clock, 31).await, 3);
    assert_eq!(answers().await, before);
    assert_eq!(
        engine.purge_finished_runs().await.unwrap(),
        0,
        "nothing the replays did gave content back"
    );
    for (kept, table) in [
        ("SELECT CAST(count(payload) AS TEXT) FROM event", "event"),
        (
            "SELECT CAST(count(result) AS TEXT) FROM node_result",
            "node_result",
        ),
    ] {
        assert_eq!(stored(&engine, kept).as_deref(), Some("0"), "{table}");
    }

    let mut erased = engine.run(&note.run_id).unwrap().unwrap();
    assert!(erased.item.detail_erased_at.take().is_some());
    assert_eq!(erased.item, shown.item);
    assert_eq!(erased.outputs, shown.outputs);
    assert_eq!(erased.path[0].decision, None);
    assert_eq!(erased.path[0].usage, shown.path[0].usage);
    assert_eq!(erased.path[1], shown.path[1]);
    assert!(list().iter().all(|run| run.detail_erased_at.is_some()));
    assert!(
        engine
            .run(&called)
            .unwrap()
            .unwrap()
            .item
            .detail_erased_at
            .is_some()
    );
}

// Given a run waiting for the owner's answer to a question
// When 40 days pass, the purge runs, and the question's card expires
// Then the waiting run kept what it needs and finishes on its refusal branch
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_waiting_for_an_answer_survives_the_purge_and_finishes() {
    let (_dir, clock, engine) = fresh();
    approved(
        &engine,
        &json!({"lang":1,"kind":"workflow","id":"choix","persona":"budget","mode":"parallel",
            "sensitivity":"private","inputs":[],"subscribe":[{"event":"owner.note@1"}],
            "limits":{"allowance_s":60},"outputs":{"text":{"type":"string"}},"steps":[
            {"id":"which","ask":{"context":"event.payload.text","options":["keep","drop"],
                "on_answer":{"keep":[],"drop":[]},"on_refused":[]}},
            {"id":"say","output":{"text":"event.payload.text"}}]}),
    )
    .await;
    let run = started(
        engine
            .run_owner_note("choix", "ref", "à garder", None)
            .await
            .unwrap(),
    );
    pending_card(&engine, &run.run_id).await;
    assert_eq!(engine.purge_finished_runs().await.unwrap(), 0);
    assert_eq!(days(&engine, &clock, 40).await, 0);
    engine.drain_runs().await.unwrap();
    let detail = engine.run(&run.run_id).unwrap().unwrap();
    assert_eq!(detail.item.state, "succeeded");
    assert_eq!(detail.outputs[0].value, json!("à garder"));
    assert_eq!(engine.purge_finished_runs().await.unwrap(), 0);
}

async fn until(what: &str, ready: impl Fn() -> bool) {
    for _ in 0..2000 {
        if ready() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("never happened: {what}");
}

// Given finished runs of three ages and the worker started
// When it starts, a day passes on the engine's clock, and the owner shortens the duration
// Then it purges at once, again after the day, and at once on the owner's save
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_worker_purges_at_start_every_day_and_when_the_setting_is_saved() {
    let (_dir, clock, engine) = fresh();
    let mut echo = callable_definition("classe", &["coordinator"], &[]);
    echo["steps"].as_array_mut().unwrap().remove(0);
    approved(&engine, &echo).await;
    let call = async |request: &str| {
        engine
            .call_workflow("coordinator", request, "classe", json!({"reference": "R"}))
            .await
            .unwrap();
        engine.drain_runs().await.unwrap();
    };
    call("first").await;
    assert_eq!(engine.purge_finished_runs().await.unwrap(), 0);
    assert_eq!(days(&engine, &clock, 1).await, 0);
    call("second").await;
    assert_eq!(days(&engine, &clock, 20).await, 0);
    call("third").await;
    assert_eq!(days(&engine, &clock, 9).await, 0);
    clock.advance(Duration::from_secs(1));

    let worker = tokio::spawn(engine.clone().run_retention());
    let erased = || engine.retention().unwrap().erased_runs;
    until("the purge at start", || erased() == 1).await;
    until("the purge is recorded", || {
        engine
            .retention()
            .unwrap()
            .last_purge
            .is_some_and(|p| p.runs == 1)
    })
    .await;
    // The worker reads the clock every ten minutes; each reading registers a wait again.
    for _ in 0..24 {
        until("the worker waits", || clock.pending_waits() > 0).await;
        clock.advance(Duration::from_secs(60 * 60));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    until("the daily purge", || erased() == 2).await;
    let shorter = |confirmed_runs| AdminRetentionWrite {
        revision: 0,
        enabled: true,
        days: 5,
        confirmed_runs,
    };
    assert_eq!(
        engine.save_retention(&shorter(0)).await.unwrap(),
        RetentionSaved::Unconfirmed(1)
    );
    assert!(matches!(
        engine.save_retention(&shorter(1)).await.unwrap(),
        RetentionSaved::Applied(_)
    ));
    until("the purge on save", || erased() == 3).await;
    worker.abort();
}

// Given the owner's setting
// When a duration of 0 or 3651 days is saved
// Then it is refused naming the field, and the setting is unchanged
#[tokio::test]
async fn a_duration_out_of_bounds_is_refused() {
    let (_dir, _clock, engine) = fresh();
    for days in [0, 3651] {
        let saved = engine
            .save_retention(&AdminRetentionWrite {
                revision: 0,
                enabled: true,
                days,
                confirmed_runs: 0,
            })
            .await
            .unwrap();
        assert!(
            matches!(&saved, RetentionSaved::Refused(errors) if errors[0].path == "/days"),
            "{saved:?}"
        );
    }
    let now = engine.retention().unwrap();
    assert_eq!((now.revision, now.enabled, now.days), (0, true, 30));
}

// Given a home of the previous version with a run of yesterday and one of 40 days ago
// When it is upgraded and started by a machine whose date is a year ahead, whose first act is to
//   admit an event under that date, and the worker runs; then the owner confirms a date the
//   clock has left, and the right one once corrected
// Then nothing is erased until the date shown is confirmed, and then only the old run is
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_upgraded_home_started_with_a_wrong_date_erases_nothing_until_confirmed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let clock = ControlledClock::new(morning());
    let now = crate::run::clock_ms(&clock).unwrap();
    let day = i64::try_from(DAY.as_millis()).unwrap();
    crate::store::retention::home_before_retention_for_test(
        &path,
        &[("old", now - 40 * day), ("recent", now - day)],
    );
    clock.set_wall(morning() + 365 * DAY);
    let engine = open(&path, &clock);
    let mut echo = callable_definition("classe", &["coordinator"], &[]);
    echo["steps"].as_array_mut().unwrap().remove(0);
    approved(&engine, &echo).await;
    engine
        .call_workflow("coordinator", "req", "classe", json!({"reference": "R"}))
        .await
        .unwrap();
    engine.drain_runs().await.unwrap();
    let worker = tokio::spawn(engine.clone().run_retention());
    let suspended = || engine.retention().unwrap().suspended;
    until("the purge is suspended", || suspended().is_some()).await;
    let shown = suspended().unwrap();
    assert_eq!(shown.trusted_at, instant::text_or_empty(now - day));
    assert_eq!(shown.since, shown.clock_at);
    clock.set_wall(morning());
    assert_eq!(
        engine.confirm_clock(&shown.clock_at).await.unwrap(),
        ClockConfirmed::Moved
    );
    assert_eq!(
        engine.confirm_clock("hier").await.unwrap(),
        ClockConfirmed::Unreadable
    );
    assert_eq!(engine.retention().unwrap().erased_runs, 0);
    let right = suspended().unwrap().clock_at;
    let ClockConfirmed::Resumed(state) = engine.confirm_clock(&right).await.unwrap() else {
        panic!("the right date is refused");
    };
    assert_eq!(state.suspended, None);
    until("the purge after the confirmation", || {
        engine.retention().unwrap().erased_runs == 1
    })
    .await;
    assert!(
        engine
            .run("old")
            .unwrap()
            .unwrap()
            .item
            .detail_erased_at
            .is_some()
    );
    assert_eq!(
        engine.run("recent").unwrap().unwrap().item.detail_erased_at,
        None
    );
    worker.abort();
}
