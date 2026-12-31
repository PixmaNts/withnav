use super::*;
use bosco_core::api::web::RunQuery;
use std::time::Duration;

fn workflow(schedule: serde_json::Value) -> serde_json::Value {
    json!({"lang":1,"kind":"workflow","id":"delay","persona":"budget","mode":"parallel",
        "sensitivity":"private","inputs":[],"subscribe":[{"event":"owner.note@1"}],
        "limits":{"allowance_s":1},"outputs":{"done":{"type":"boolean"}},"steps":[
        {"id":"wait","schedule":schedule},{"id":"after","output":{"done":"True"}}]})
}

async fn start(engine: &Engine, definition: &serde_json::Value) -> crate::engine::runs::NoteRun {
    ask::approved(engine, definition).await;
    let NoteSubmitted::Started(run) = engine
        .run_owner_note("delay", "R-1", "Attendre", None)
        .await
        .unwrap()
    else {
        panic!("note refused")
    };
    run
}

// Given a run of an older home, admitted by an HTTP source or by the owner finishing a task, two
//   starts since removed, and waiting for its hour
// When that hour comes while the event worker runs
// Then the run finishes all the same
#[tokio::test]
async fn a_run_admitted_by_a_removed_start_still_finishes() {
    for source in ["source.prices", "kanban"] {
        let dir = tempfile::tempdir().unwrap();
        let clock = ControlledClock::new(morning());
        let engine = open(&dir.path().join("engine.db"), &clock);
        let run = start(&engine, &workflow(json!({"in_minutes":1}))).await;
        engine
            .store
            .execute_batch_for_test(format!(
                "INSERT OR IGNORE INTO source(id,kind) VALUES ('{source}','old');
                 UPDATE event SET source_id='{source}'"
            ))
            .await;
        let worker = tokio::spawn(engine.clone().run_event_runs());
        clock.advance(Duration::from_secs(60));
        tokio::time::timeout(Duration::from_secs(2), async {
            while ask::run_state(&engine, &run.run_id) != "succeeded" {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("the run of {source} did not finish"));
        worker.abort();
    }
}

#[tokio::test]
async fn schedule_overdue_at_startup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let clock = ControlledClock::new(morning());
    let engine = open(&path, &clock);
    let run = start(&engine, &workflow(json!({"in_minutes":1}))).await;
    engine.close();
    clock.advance(Duration::from_secs(120));
    let engine = open(&path, &clock);
    assert_eq!(engine.drain_at_startup().await.unwrap(), 1);
    assert_eq!(ask::run_state(&engine, &run.run_id), "succeeded");
    assert_eq!(engine.drain_runs().await.unwrap(), 0);
}

#[tokio::test]
async fn schedule_defers_for_pause_but_still_honors_cancel() {
    for (field, cancel) in [("workflow", false), ("persona", false), ("workflow", true)] {
        let dir = tempfile::tempdir().unwrap();
        let clock = ControlledClock::new(morning());
        let engine = open(&dir.path().join("engine.db"), &clock);
        let run = start(&engine, &workflow(json!({"in_minutes":1}))).await;
        let (pause, resume) = if field == "workflow" {
            (
                "UPDATE workflow SET paused=1 WHERE id='delay'",
                "UPDATE workflow SET paused=0 WHERE id='delay'",
            )
        } else {
            (
                "INSERT INTO persona(id,state) VALUES ('budget','paused') ON CONFLICT(id) DO UPDATE SET state='paused'",
                "UPDATE persona SET state='enabled' WHERE id='budget'",
            )
        };
        engine.store.execute_batch_for_test(pause.into()).await;
        if !cancel {
            clock.advance(Duration::from_secs(60));
        }
        assert_eq!(engine.drain_runs().await.unwrap(), 0);
        assert_eq!(ask::run_state(&engine, &run.run_id), "waiting");
        engine
            .store
            .execute_batch_for_test(
                if cancel {
                    "UPDATE run SET cancel_requested=1"
                } else {
                    resume
                }
                .into(),
            )
            .await;
        assert_eq!(engine.drain_runs().await.unwrap(), 1);
        assert_eq!(
            ask::run_state(&engine, &run.run_id),
            if cancel { "cancelled" } else { "succeeded" }
        );
    }
}

#[tokio::test]
async fn schedule_absolute_past_and_beyond_the_horizon() {
    for (date, state, failure) in [
        ("2000-01-01T00:00:00Z", "succeeded", None),
        ("2099-01-01T00:00:00Z", "failed", Some("schedule_too_far")),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let clock = ControlledClock::new(morning());
        let engine = open(&dir.path().join("engine.db"), &clock);
        let run = start(&engine, &workflow(json!({"at":format!("'{date}'")}))).await;
        assert_eq!(run.state.as_deref(), Some(state));
        let item = engine
            .runs(&RunQuery::default())
            .unwrap()
            .items
            .into_iter()
            .find(|item| item.id == run.run_id)
            .unwrap();
        assert_eq!(item.failure_cause.as_deref(), failure);
    }
}

#[tokio::test]
async fn schedule_is_refused_inside_a_loop() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine = open(&dir.path().join("engine.db"), &clock);
    let mut definition = workflow(json!({"in_minutes":1}));
    definition["steps"][0] = json!({"id":"each","loop":{"over":"[1, 2]","max":2,"as":"item","do":[definition["steps"][0].clone()]}});
    let result = engine
        .propose_workflow(serde_json::to_vec(&definition).unwrap())
        .await
        .unwrap();
    assert!(
        format!("{result:?}").contains("loop_body_step"),
        "{result:?}"
    );
}

#[tokio::test]
async fn schedule_resumes_the_same_run_once_after_restart_without_charging_wait() {
    // Given a parked run with only one second of execution allowance.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let clock = ControlledClock::new(morning());
    let engine = open(&path, &clock);
    ask::approved(&engine, &workflow(json!({"in_minutes":1}))).await;
    let NoteSubmitted::Started(run) = engine
        .run_owner_note("delay", "R-1", "Attendre", None)
        .await
        .unwrap()
    else {
        panic!("note refused")
    };
    assert_eq!(run.state.as_deref(), Some("waiting"));
    engine.close();
    // When the host restarts one second before the deadline, nothing wakes early.
    clock.advance(Duration::from_secs(59));
    let first = open(&path, &clock);
    assert_eq!(first.drain_at_startup().await.unwrap(), 0);
    assert_eq!(ask::run_state(&first, &run.run_id), "waiting");
    // Then concurrent drains at the deadline finish the original run only once.
    clock.advance(Duration::from_secs(1));
    let second = first.clone();
    let (a, b) = tokio::join!(first.drain_runs(), second.drain_runs());
    assert_eq!(a.unwrap() + b.unwrap(), 1);
    assert_eq!(ask::run_state(&first, &run.run_id), "succeeded");
    assert_eq!(first.drain_runs().await.unwrap(), 0);
}
