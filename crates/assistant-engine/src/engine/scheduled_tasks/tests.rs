use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::*;
use crate::test_support::clock::ControlledClock;
use crate::{DelegationEnd, NewReminder, NewTask, ReminderCreator};

const LEASE: Duration = Duration::from_secs(660);

/// 2026-12-09 10:00 in Paris.
fn morning() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_796_806_800)
}

fn open(path: &std::path::Path, clock: &ControlledClock) -> Result<Engine, EngineError> {
    let engine = Engine::open_with_clock(path, Arc::new(clock.clone()))?;
    engine.set_personas(["coordinator", "shopper", "ops"]);
    Ok(engine)
}

fn engine() -> (tempfile::TempDir, Engine, ControlledClock) {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine = open(&dir.path().join("engine.db"), &clock).unwrap();
    (dir, engine, clock)
}

fn scheduled_task(persona: &str, in_minutes: Option<u64>, every: Option<u64>) -> NewScheduledTask {
    NewScheduledTask {
        persona: persona.into(),
        title: None,
        goal: "Check the shortlist".into(),
        in_minutes,
        at: None,
        every_minutes: every,
    }
}

fn done() -> DelegationEnd {
    DelegationEnd::Done {
        answer: "checked".into(),
        evidence: vec![],
    }
}

async fn claim(engine: &Engine) -> Option<ClaimedScheduledTask> {
    engine.claim_due_scheduled_task(LEASE).await.unwrap()
}

// Given a one-shot scheduled task for Shopper in 4 hours, and a passive reminder due at the same time
// When the clock reaches 1 minute before, then the deadline, and the host claims twice
// Then nothing is claimed early; one claim creates the owner's task assigned to Shopper,
//   running under the firing's lock, linked to the scheduled task; the scheduled task is done; the second
//   claim finds nothing; closing the task shows its outcome in the scheduled task; the reminder still
//   fires as before, and the scheduled task left no firing
#[tokio::test]
async fn a_one_shot_scheduled_task_is_claimed_once() {
    let (_dir, engine, clock) = engine();
    let created = engine
        .create_scheduled_task(scheduled_task("shopper", Some(240), None))
        .await
        .unwrap();
    assert_eq!(
        (created.kind.as_str(), created.state.as_str()),
        ("once", "active")
    );
    assert_eq!(created.title, "Check the shortlist");
    engine
        .create_reminder(
            ReminderCreator::Owner,
            NewReminder {
                label: "Rappel".into(),
                in_minutes: Some(240),
                ..NewReminder::default()
            },
        )
        .await
        .unwrap();
    clock.advance(Duration::from_secs(239 * 60));
    assert!(claim(&engine).await.is_none());
    clock.advance(Duration::from_secs(60));
    let claimed = claim(&engine).await.unwrap();
    assert!(claim(&engine).await.is_none(), "a firing is claimed once");
    assert_eq!(claimed.scheduled_task.state, "done");
    assert_eq!(claimed.scheduled_task.next_due_at, None);
    assert_eq!(claimed.lock, format!("scheduled_task:{}", claimed.task_id));
    let task = engine.task(&claimed.task_id).unwrap().unwrap();
    assert_eq!(task.item.state, "running");
    assert_eq!(task.item.category, "scheduled_task");
    assert_eq!(task.item.creator.kind, "owner");
    assert_eq!(task.item.assignee.id.as_deref(), Some("shopper"));
    assert_eq!(task.item.description, "Check the shortlist");
    assert_eq!(
        task.data,
        Some(serde_json::json!({"scheduled_task_id": created.id}))
    );
    let last = claimed.scheduled_task.last_task.clone().unwrap();
    assert_eq!(
        (last.id.as_str(), last.state.as_str()),
        (claimed.task_id.as_str(), "running")
    );

    let closed = engine
        .close_delegated_task(&claimed.task_id, &claimed.lock, claimed.generation, done())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(closed.item.state, "done");
    let listed = engine.scheduled_tasks(false).unwrap();
    assert_eq!(listed[0].last_task.as_ref().unwrap().state, "done");
    assert!(listed[0].last_fired_at.is_some());
    assert!(engine.firings(true, None).unwrap().is_empty());
    assert_eq!(engine.fire_due_reminders().await.unwrap(), 1);
    assert_eq!(engine.firings(true, None).unwrap().len(), 1);
}

// Given a scheduled task for Ops every 15 minutes
// When it fires at 15, then the clock jumps to 65 while that task still runs, the task ends,
//   and the clock reaches 75
// Then the firing due while the task runs is skipped and the missed ones coalesced: no second
//   task until 75, and the next deadline is always after now
#[tokio::test]
async fn a_recurring_scheduled_task_never_overlaps_and_coalesces_missed_firings() {
    let (_dir, engine, clock) = engine();
    let created = engine
        .create_scheduled_task(scheduled_task("ops", None, Some(15)))
        .await
        .unwrap();
    assert_eq!(created.every_minutes, Some(15));
    clock.advance(Duration::from_secs(15 * 60));
    let first = claim(&engine).await.unwrap();
    clock.advance(Duration::from_secs(50 * 60));
    assert!(
        claim(&engine).await.is_none(),
        "no overlap with the running task"
    );
    let listed = &engine.scheduled_tasks(true).unwrap()[0];
    assert_eq!(listed.last_task.as_ref().unwrap().id, first.task_id);
    let next = listed.next_due_at.clone().unwrap();
    engine
        .close_delegated_task(&first.task_id, &first.lock, first.generation, done())
        .await
        .unwrap()
        .unwrap();
    assert!(
        claim(&engine).await.is_none(),
        "the skipped firing is not queued"
    );
    clock.advance(Duration::from_secs(10 * 60));
    let second = claim(&engine).await.unwrap();
    assert_ne!(second.task_id, first.task_id);
    assert_eq!(second.scheduled_task.state, "active");
    assert_eq!(
        engine.scheduled_tasks(true).unwrap()[0]
            .next_due_at
            .as_ref()
            .map(|n| n > &next),
        Some(true)
    );
    assert_eq!(engine.tasks(&Default::default()).unwrap().items.len(), 2);
}

// Given an active recurring scheduled task whose firing is running, and another not yet due
// When the owner stops both, stops one again, and stops an unknown id; then time passes
// Then the stopped ones never fire again; the running task goes on; a second stop is refused
#[tokio::test]
async fn stopping_a_scheduled_task_ends_its_firings_not_its_running_task() {
    let (_dir, engine, clock) = engine();
    let running = engine
        .create_scheduled_task(scheduled_task("ops", None, Some(15)))
        .await
        .unwrap();
    let later = engine
        .create_scheduled_task(scheduled_task("shopper", Some(60), None))
        .await
        .unwrap();
    clock.advance(Duration::from_secs(15 * 60));
    let claimed = claim(&engine).await.unwrap();
    for id in [&running.id, &later.id] {
        let StopScheduledTask::Stopped(stopped) = engine.stop_scheduled_task(id).await.unwrap()
        else {
            panic!("an active scheduled_task stops");
        };
        assert_eq!(
            (stopped.state.as_str(), stopped.next_due_at),
            ("stopped", None)
        );
    }
    assert!(matches!(
        engine.stop_scheduled_task(&later.id).await.unwrap(),
        StopScheduledTask::NotActive(_)
    ));
    assert_eq!(
        engine
            .stop_scheduled_task("scheduled-task-nope")
            .await
            .unwrap(),
        StopScheduledTask::Missing
    );
    clock.advance(Duration::from_secs(120 * 60));
    assert!(claim(&engine).await.is_none());
    assert_eq!(
        engine.task(&claimed.task_id).unwrap().unwrap().item.state,
        "running"
    );
    assert!(engine.scheduled_tasks(true).unwrap().is_empty());
}

// Given a one-shot scheduled task claimed, a task the owner had assigned to Shopper, and a host that
//   stops before closing the claimed task
// When the engine reopens and fails the delegations it interrupted, and the host claims again
// Then the firing's task fails with the interruption, the scheduled task never fires again, and the
//   owner's task is untouched
#[tokio::test]
async fn a_firing_interrupted_by_a_restart_is_failed_never_replayed() {
    let (dir, engine, clock) = engine();
    let path = dir.path().join("engine.db");
    engine
        .create_scheduled_task(scheduled_task("shopper", Some(5), None))
        .await
        .unwrap();
    let pending = engine
        .create_owner_task(
            NewTask {
                title: "Lamp".into(),
                description: String::new(),
                category: "home".into(),
                due_at: None,
                assignee: "persona:shopper".into(),
                result_request: false,
            },
            morning(),
        )
        .await
        .unwrap();
    clock.advance(Duration::from_secs(5 * 60));
    let claimed = claim(&engine).await.unwrap();
    engine.close();
    let mut reopened = open(&path, &clock);
    for _ in 0..100 {
        if !matches!(reopened, Err(EngineError::InUse(_))) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        reopened = open(&path, &clock);
    }
    let engine = reopened.unwrap();
    assert_eq!(engine.fail_interrupted_delegations().await.unwrap(), 1);
    let failed = engine.task(&claimed.task_id).unwrap().unwrap();
    assert_eq!(failed.item.state, "failure");
    clock.advance(Duration::from_secs(60 * 60));
    assert!(claim(&engine).await.is_none());
    let scheduled_task = &engine.scheduled_tasks(false).unwrap()[0];
    assert_eq!(scheduled_task.state, "done");
    assert_eq!(scheduled_task.last_task.as_ref().unwrap().state, "failure");
    assert_eq!(engine.task(&pending.item.id).unwrap().unwrap(), pending);
}

// Given scheduled tasks naming an unknown persona, an empty goal, a past instant, or no timing
// When the owner schedules them
// Then each is refused with its field and nothing is stored
#[tokio::test]
async fn a_scheduled_task_is_checked_before_it_is_stored() {
    let (_dir, engine, _clock) = engine();
    let cases = [
        (scheduled_task("nobody", Some(5), None), "persona"),
        (
            NewScheduledTask {
                goal: "  ".into(),
                ..scheduled_task("shopper", Some(5), None)
            },
            "goal",
        ),
        (
            NewScheduledTask {
                at: Some("2020-01-01T00:00:00Z".into()),
                ..scheduled_task("shopper", None, None)
            },
            "at",
        ),
        (scheduled_task("shopper", None, None), "in_minutes"),
    ];
    for (scheduled_task, path) in cases {
        let Err(EngineError::Invalid(errors)) = engine.create_scheduled_task(scheduled_task).await
        else {
            panic!("refused");
        };
        assert_eq!(errors[0].path, path, "{errors:?}");
        assert_eq!(errors[0].code, "invalid_scheduled_task");
    }
    assert!(engine.scheduled_tasks(false).unwrap().is_empty());
}
