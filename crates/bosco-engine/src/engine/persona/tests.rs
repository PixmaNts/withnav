use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::*;
use crate::test_support::clock::ControlledClock;
use crate::{AutoTaskLimits, NewScheduledTask, NewTask, StopScheduledTask, TaskEdit};

const LEASE: Duration = Duration::from_secs(660);

/// 2026-12-09 10:00 in Paris.
fn morning() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_796_806_800)
}

fn engine() -> (tempfile::TempDir, Engine, ControlledClock) {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine =
        Engine::open_with_clock(dir.path().join("engine.db"), Arc::new(clock.clone())).unwrap();
    engine.set_personas(["bosco", "shopper", "ops"]);
    (dir, engine, clock)
}

fn new_task(title: &str, assignee: &str) -> NewTask {
    NewTask {
        title: title.into(),
        description: String::new(),
        category: "test".into(),
        due_at: None,
        assignee: assignee.into(),
        result_request: false,
    }
}

async fn task(engine: &Engine, title: &str, assignee: &str) -> String {
    engine
        .create_owner_task(new_task(title, assignee), morning())
        .await
        .unwrap()
        .item
        .id
}

fn scheduled_task(
    persona: &str,
    in_minutes: Option<u64>,
    every_minutes: Option<u64>,
) -> NewScheduledTask {
    NewScheduledTask {
        persona: persona.into(),
        goal: format!("Scheduled task of {persona}"),
        in_minutes,
        every_minutes,
        ..NewScheduledTask::default()
    }
}

fn limits() -> AutoTaskLimits {
    AutoTaskLimits {
        per_persona: 5,
        total: 5,
        per_hour: 50,
        ..AutoTaskLimits::default()
    }
}

/// Installs workflow `id` at version 1 with `definition`, linked to `persona`.
async fn workflow(engine: &Engine, id: &str, persona: &str, definition: serde_json::Value) {
    let text = definition.to_string().replace('\'', "''");
    engine
        .store
        .execute_batch_for_test(format!(
            "INSERT INTO persona(id,state) VALUES ('{persona}','enabled') ON CONFLICT(id) DO NOTHING;
             INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition)
               VALUES ('workflow','{id}',1,'h','{text}');
             INSERT INTO workflow(id,persona_id,mode,state,active_version)
               VALUES ('{id}','{persona}','parallel','enabled',1);"
        ))
        .await;
}

fn text(engine: &Engine, sql: &'static str) -> String {
    engine.store.text_for_test(sql).unwrap_or_default()
}

// Given a persona the engine never recorded
// When the owner pauses it twice, then resumes it twice
// Then it reads as paused, then not, and no other persona changes
#[tokio::test]
async fn a_persona_is_paused_and_resumed_once() {
    let (_dir, engine, _clock) = engine();
    engine.pause_persona("shopper").await.unwrap();
    engine.pause_persona("shopper").await.unwrap();
    assert_eq!(
        engine.paused_personas().unwrap(),
        BTreeSet::from(["shopper".to_owned()])
    );
    assert_eq!(
        engine.resume_persona("shopper").await.unwrap(),
        PersonaResumed::default()
    );
    engine.resume_persona("shopper").await.unwrap();
    assert!(engine.paused_personas().unwrap().is_empty());
}

// Given a task to do for a paused persona
// When the board, the owner by hand and Bosco's delegation would start work for it
// Then nothing starts and no task is created; after the resume the board starts the waiting task
#[tokio::test]
async fn a_paused_persona_starts_no_task_and_its_tasks_wait() {
    let (_dir, engine, _clock) = engine();
    let id = task(&engine, "Compare", "persona:shopper").await;
    engine.pause_persona("shopper").await.unwrap();
    let personas = ["shopper".to_owned()];
    assert!(
        engine
            .claim_auto_task_with_limits(&personas, &limits(), "a", LEASE)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        engine
            .claim_owner_task(&id, 0, "shopper", "b", LEASE)
            .await
            .unwrap()
            .is_none()
    );
    let refused = engine
        .start_delegated_task(
            "bosco",
            new_task("Delegated", "persona:shopper"),
            "session",
            LEASE,
            morning(),
        )
        .await
        .expect_err("a delegation to a paused persona is refused");
    let EngineError::Invalid(diagnostics) = refused else {
        panic!("a clear refusal: {refused}");
    };
    assert_eq!(diagnostics[0].path, "assignee");
    assert!(diagnostics[0].message.contains("paused"));
    assert_eq!(
        text(&engine, "SELECT CAST(count(*) AS TEXT) FROM task"),
        "1"
    );
    engine.resume_persona("shopper").await.unwrap();
    let (_, started) = engine
        .claim_auto_task_with_limits(&personas, &limits(), "c", LEASE)
        .await
        .unwrap()
        .expect("the waiting task starts");
    assert_eq!(started.task.item.id, id);
}

// Given a turn already running for a persona
// When the owner pauses that persona
// Then the turn's task is still running and closes with its answer
#[tokio::test]
async fn a_pause_does_not_cut_a_running_turn() {
    let (_dir, engine, _clock) = engine();
    let id = task(&engine, "Compare", "persona:shopper").await;
    let (lock, started) = engine
        .claim_owner_task(&id, 0, "shopper", "a", LEASE)
        .await
        .unwrap()
        .unwrap();
    engine.pause_persona("shopper").await.unwrap();
    assert_eq!(engine.task(&id).unwrap().unwrap().item.state, "running");
    let closed = engine
        .close_delegated_task(
            &id,
            &lock,
            started.generation,
            crate::DelegationEnd::Done {
                answer: "done".into(),
                evidence: vec![],
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(closed.item.state, "done");
}

// Given a one-shot and a recurring scheduled task due for a paused persona, and one due for another
// When the host claims what is due, days pass, and the persona is resumed
// Then the other persona's scheduled task alone fires meanwhile; nothing of the paused one is lost or
//   run late in a burst: the one-shot fires once after the resume, the recurring one at its next
//   occurrence only
#[tokio::test]
async fn scheduled_tasks_of_a_paused_persona_wait() {
    let (_dir, engine, clock) = engine();
    let once = engine
        .create_scheduled_task(scheduled_task("shopper", Some(10), None))
        .await
        .unwrap();
    let every = engine
        .create_scheduled_task(scheduled_task("shopper", None, Some(60)))
        .await
        .unwrap();
    let other = engine
        .create_scheduled_task(scheduled_task("ops", Some(61), None))
        .await
        .unwrap();
    engine.pause_persona("shopper").await.unwrap();
    clock.advance(Duration::from_secs(62 * 60));
    let fired = engine
        .claim_due_scheduled_task(LEASE)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(fired.scheduled_task.id, other.id);
    assert!(
        engine
            .claim_due_scheduled_task(LEASE)
            .await
            .unwrap()
            .is_none()
    );
    clock.advance(Duration::from_secs(3 * 24 * 3600));
    assert!(
        engine
            .claim_due_scheduled_task(LEASE)
            .await
            .unwrap()
            .is_none()
    );
    let states: Vec<String> = engine
        .scheduled_tasks(true)
        .unwrap()
        .into_iter()
        .map(|m| m.state)
        .collect();
    assert_eq!(states, ["active", "active"], "both wait for the resume");
    engine.resume_persona("shopper").await.unwrap();
    clock.advance(Duration::from_secs(61));
    let fired = engine
        .claim_due_scheduled_task(LEASE)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(fired.scheduled_task.id, once.id);
    assert!(
        engine
            .claim_due_scheduled_task(LEASE)
            .await
            .unwrap()
            .is_none()
    );
    clock.advance(Duration::from_secs(60 * 60));
    let fired = engine
        .claim_due_scheduled_task(LEASE)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(fired.scheduled_task.id, every.id);
    assert!(
        engine
            .claim_due_scheduled_task(LEASE)
            .await
            .unwrap()
            .is_none()
    );
}

// Given a run held by an event received before the pause (its workflow was invalid then) and one
//   held by an event received during it
// When the persona is resumed
// Then only the run the pause held is queued, on the active version, and its source is named
#[tokio::test]
async fn a_resume_releases_only_the_runs_its_pause_held() {
    let (_dir, engine, clock) = engine();
    workflow(
        &engine,
        "wake",
        "shopper",
        serde_json::json!({"persona": "shopper", "limits": {"allowance_s": 60}, "steps": []}),
    )
    .await;
    let held = |n: i64, received: i64| {
        format!(
            "INSERT INTO event(admission_id,source_id,event_id,kind,kind_version,trust,occurred,received,admission_sequence,content_hash)
               VALUES ({n},'src','e{n}','k',1,'external','2026-12-09T09:00:00Z',{received},{n},'h{n}');
             INSERT INTO run(id,event_admission_id,workflow_id,state,admission_sequence)
               VALUES ('r{n}',{n},'wake','held',{n});"
        )
    };
    engine
        .store
        .execute_batch_for_test(format!(
            "INSERT INTO source(id,kind) VALUES ('src','demo');
             INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition)
               VALUES ('event_kind','k',1,'h','{{}}');
             INSERT INTO subscription(workflow_id,kind,kind_version) VALUES ('wake','k',1);
             {}",
            held(1, engine.current_time_ms())
        ))
        .await;
    clock.advance(Duration::from_secs(5));
    engine.pause_persona("shopper").await.unwrap();
    clock.advance(Duration::from_secs(5));
    engine
        .store
        .execute_batch_for_test(held(2, engine.current_time_ms()))
        .await;
    assert_eq!(
        engine.resume_persona("shopper").await.unwrap(),
        PersonaResumed {
            released_runs: 1,
            sources: vec!["src".into()]
        }
    );
    assert_eq!(
        text(
            &engine,
            "SELECT group_concat(id || ':' || state || ':' || coalesce(definition_version,'-'), ' ')
             FROM (SELECT * FROM run ORDER BY id)"
        ),
        "r1:held:- r2:queued:1"
    );
}

fn definition(persona: &str, steps: serde_json::Value) -> serde_json::Value {
    serde_json::json!({"lang": 1, "kind": "workflow", "id": "w", "persona": persona,
        "mode": "parallel", "sensitivity": "private", "inputs": [], "subscribe": [],
        "limits": {"allowance_s": 1}, "outputs": {}, "steps": steps})
}

fn creating(assignee: &str) -> serde_json::Value {
    serde_json::json!({"id": "t", "task": {"create": {"assignee": assignee, "title": "'t'",
        "category": "c", "data": {}}}})
}

// Given a persona with a running task, a linked workflow, a workflow assigning it tasks, a
//   workflow it may only call, and an active scheduled task
// When it would be retired, then each cause is lifted in turn
// Then every refusal names what is left and writes nothing; the callable right alone never blocks
#[tokio::test]
async fn a_persona_in_use_is_not_retired() {
    let (_dir, engine, _clock) = engine();
    let open = task(&engine, "Open", "persona:shopper").await;
    let running = task(&engine, "Running", "persona:shopper").await;
    let (lock, started) = engine
        .claim_owner_task(&running, 0, "shopper", "a", LEASE)
        .await
        .unwrap()
        .unwrap();
    workflow(
        &engine,
        "linked",
        "shopper",
        definition("shopper", serde_json::json!([])),
    )
    .await;
    workflow(
        &engine,
        "assigning",
        "ops",
        definition(
            "ops",
            serde_json::json!([{"id": "s", "if": "True",
                "then": [creating("persona:shopper")], "else": []}]),
        ),
    )
    .await;
    let mut callable = definition("ops", serde_json::json!([creating("persona:shopper-two")]));
    callable["callable"] = serde_json::json!({"description": "d",
        "input": {"type": "object", "properties": {}}, "allow": ["shopper"], "pin": ["shopper"]});
    workflow(&engine, "callable", "ops", callable).await;
    let scheduled = engine
        .create_scheduled_task(scheduled_task("shopper", Some(10), None))
        .await
        .unwrap();
    let PersonaRetired::InUse(found) = engine.retire_persona("shopper", "first").await.unwrap()
    else {
        panic!("a persona in use was retired");
    };
    assert_eq!(found, engine.persona_use("shopper").unwrap());
    assert_eq!(
        (
            found.running_tasks,
            found.workflows,
            found.scheduled_tasks,
            found.open_tasks
        ),
        (
            vec![NamedUse {
                id: running.clone(),
                title: "Running".into()
            }],
            vec!["assigning".to_owned(), "linked".to_owned()],
            vec![NamedUse {
                id: scheduled.id.clone(),
                title: scheduled.title.clone()
            }],
            1
        )
    );
    assert_eq!(
        engine.task(&open).unwrap().unwrap().item.assignee.kind,
        "persona"
    );
    assert!(engine.paused_personas().unwrap().is_empty());
    assert!(engine.persona_deletions().unwrap().is_empty());

    engine
        .close_delegated_task(
            &running,
            &lock,
            started.generation,
            crate::DelegationEnd::Done {
                answer: "ok".into(),
                evidence: vec![],
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        engine.stop_scheduled_task(&scheduled.id).await.unwrap(),
        StopScheduledTask::Stopped(_)
    ));
    assert!(matches!(
        engine.retire_persona("shopper", "first").await.unwrap(),
        PersonaRetired::InUse(_)
    ));
    engine
        .store
        .execute_batch_for_test(
            "UPDATE workflow SET state='disabled' WHERE id IN ('linked','assigning')".into(),
        )
        .await;
    assert!(matches!(
        engine.retire_persona("shopper", "first").await.unwrap(),
        PersonaRetired::Done { tasks: 1, .. }
    ));
}

// Given a persona with a task to do, a waiting one, a finished one, and a right to call a workflow
// When it is retired twice, then forgotten
// Then its open tasks are the owner's at their next revision, none is deleted, the finished one
//   keeps its name, its right is revoked and nothing starts as it; once forgotten its id is
//   enabled again and holds no right
#[tokio::test]
async fn retiring_a_persona_moves_its_open_tasks_and_revokes_its_rights() {
    let (_dir, engine, _clock) = engine();
    let todo = task(&engine, "To do", "persona:shopper").await;
    let waiting = task(&engine, "Waiting", "persona:shopper").await;
    engine
        .edit_task_as_owner(
            &waiting,
            0,
            TaskEdit {
                state: Some("waiting".into()),
                waiting_for: Some("a reply".into()),
                ..TaskEdit::default()
            },
            morning(),
        )
        .await
        .unwrap();
    let done = task(&engine, "Done", "persona:shopper").await;
    engine.finish_task_as_owner(&done, 0).await.unwrap();
    let foreign = task(&engine, "Other", "persona:ops").await;
    workflow(
        &engine,
        "callable",
        "ops",
        serde_json::json!({"persona": "ops", "steps": []}),
    )
    .await;
    engine
        .store
        .execute_batch_for_test(
            ["shopper", "ops"]
                .map(|p| {
                    format!(
                        "INSERT INTO grant_right(id,holder_kind,holder_id,target_kind,target_id,right_name,provenance,definition_kind,definition_id,definition_version)
                         VALUES ('g-{p}','persona','{p}','workflow','callable','execute','definition','workflow','callable',1);"
                    )
                })
                .concat(),
        )
        .await;
    assert_eq!(
        engine.retire_persona("shopper", "first").await.unwrap(),
        PersonaRetired::Done {
            tasks: 2,
            grants: 1
        }
    );
    assert_eq!(
        engine.retire_persona("shopper", "first").await.unwrap(),
        PersonaRetired::Done {
            tasks: 0,
            grants: 0
        }
    );
    let of = |id: &str| engine.task(id).unwrap().unwrap().item;
    for (id, revision, state) in [(&todo, 1, "todo"), (&waiting, 2, "waiting")] {
        let item = of(id);
        assert_eq!(
            (item.assignee.kind.as_str(), item.assignee.id.as_deref()),
            ("owner", None)
        );
        assert_eq!((item.revision, item.state.as_str()), (revision, state));
    }
    assert_eq!(of(&done).assignee.id.as_deref(), Some("shopper"));
    assert_eq!(of(&foreign).assignee.id.as_deref(), Some("ops"));
    assert_eq!(
        text(
            &engine,
            "SELECT group_concat(id, ' ') FROM grant_right WHERE revoked_at IS NULL"
        ),
        "g-ops"
    );
    assert_eq!(
        engine.persona_deletions().unwrap(),
        BTreeMap::from([("shopper".to_owned(), "first".to_owned())])
    );
    engine.pause_persona("ops").await.unwrap();
    for id in ["shopper", "ops"] {
        engine.forget_retired_persona(id).await.unwrap();
    }
    assert!(engine.persona_deletions().unwrap().is_empty());
    assert_eq!(
        engine.paused_personas().unwrap(),
        BTreeSet::from(["ops".to_owned()]),
        "a pause of the owner's is not a retirement"
    );
}

// Given a retired workflow of a persona, with a run still queued, then with none
// When the owner asks what depends on the persona
// Then the workflow counts until its last admitted run has ended: that run still acts as it
#[tokio::test]
async fn a_retired_workflow_counts_until_its_runs_end() {
    let (_dir, engine, _clock) = engine();
    workflow(
        &engine,
        "retired",
        "shopper",
        serde_json::json!({"persona": "shopper", "steps": []}),
    )
    .await;
    let run = |sql: &'static str| engine.store.execute_batch_for_test(sql.to_owned());
    run("UPDATE workflow SET state='disabled' WHERE id='retired'").await;
    assert!(engine.persona_use("shopper").unwrap().workflows.is_empty());
    run(
        "INSERT INTO run(id,workflow_id,definition_version,state,admission_sequence,remaining_allowance_ms)
         VALUES('left','retired',1,'queued',1,1000)",
    )
    .await;
    assert_eq!(
        engine.persona_use("shopper").unwrap().workflows,
        ["retired"]
    );
    run("UPDATE run SET state='succeeded',finished_at=2 WHERE id='left'").await;
    assert!(engine.persona_use("shopper").unwrap().workflows.is_empty());
}
