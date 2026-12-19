//! Workflow tasks that ask for an automatic start carry a stored mark with the task.

use super::branch::{fresh, started};
use super::*;

fn note_workflow(id: &str, assignee: &str, start: Option<&str>) -> Value {
    let mut create = json!({
        "assignee": assignee,
        "title": "event.payload.text",
        "category": "notes",
        "data": {}
    });
    if let Some(start) = start {
        create["start"] = json!(start);
    }
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60}, "outputs": {},
        "steps": [{"id": "started", "task": {"create": create}}]
    })
}

fn loop_workflow() -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": "auto-loop", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"count": {"type": "integer"}},
        "steps": [{"id": "guard", "if": "is_set(event.payload.items)",
            "then": [
                {"id": "each", "loop": {"over": "event.payload.items", "max": 3, "as": "item", "do": [
                    {"id": "created", "task": {"create": {
                        "assignee": "persona:shopper", "start": "auto",
                        "title": "item", "category": "notes", "data": {}
                    }}}
                ]}},
                {"id": "counted", "output": {"count": "len(created)"}}
            ],
            "else": [{"id": "none", "output": {"count": "0"}}]
        }]
    })
}

// Given an approved workflow whose task step asks for an automatic start for a persona
// When the workflow creates its task from an owner's note
// Then the stored task carries the automatic-start mark and its view exposes it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workflow_task_created_with_start_auto_carries_the_mark() {
    let (_dir, _clock, engine) = fresh();
    propose(
        &engine,
        &note_workflow("auto-start", "persona:shopper", Some("auto")),
        true,
    )
    .await;
    let run = started(
        engine
            .run_owner_note("auto-start", "R-1", "Choisir une chaise", None)
            .await
            .unwrap(),
    );
    assert_eq!(run.state.as_deref(), Some("succeeded"));
    let id = format!("run:{}:started:0", run.run_id);
    let detail = serde_json::to_value(engine.task(&id).unwrap().unwrap()).unwrap();
    assert_eq!(detail["auto_start"], json!(true), "{detail}");
    assert_eq!(
        engine
            .store
            .text_for_test("SELECT (SELECT count(*) FROM task) || ':' || (SELECT count(*) FROM task_auto_start)")
            .as_deref(),
        Some("1:1")
    );
}

// Given an approved workflow whose task step sets no automatic start
// When the workflow creates its task from an owner's note
// Then the task carries no mark and its view has no automatic-start field
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workflow_task_without_start_carries_no_mark() {
    let (_dir, _clock, engine) = fresh();
    propose(
        &engine,
        &note_workflow("manual-start", "persona:shopper", None),
        true,
    )
    .await;
    let run = started(
        engine
            .run_owner_note("manual-start", "R-1", "Relire l'offre", None)
            .await
            .unwrap(),
    );
    assert_eq!(run.state.as_deref(), Some("succeeded"));
    let id = format!("run:{}:started:0", run.run_id);
    let detail = serde_json::to_value(engine.task(&id).unwrap().unwrap()).unwrap();
    assert!(detail.get("auto_start").is_none(), "{detail}");
    assert_eq!(
        engine
            .store
            .text_for_test("SELECT (SELECT count(*) FROM task) || ':' || (SELECT count(*) FROM task_auto_start)")
            .as_deref(),
        Some("1:0")
    );
}

// Given an approved workflow whose loop body creates an automatically started task for each item
// When the workflow runs over a note holding two items
// Then both created tasks carry the mark, one per iteration
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_loop_creating_automatically_started_tasks_marks_each_one() {
    let (_dir, _clock, engine) = fresh();
    propose(&engine, &loop_workflow(), true).await;
    let run = started(
        engine
            .run_owner_note(
                "auto-loop",
                "R-1",
                "note",
                Some(vec!["one".into(), "two".into()]),
            )
            .await
            .unwrap(),
    );
    assert_eq!(run.state.as_deref(), Some("succeeded"));
    for n in 0..2 {
        let id = format!("run:{}:created:{n}", run.run_id);
        let detail = serde_json::to_value(engine.task(&id).unwrap().unwrap()).unwrap();
        assert_eq!(detail["auto_start"], json!(true), "{detail}");
    }
    assert_eq!(
        engine
            .store
            .text_for_test("SELECT (SELECT count(*) FROM task) || ':' || (SELECT count(*) FROM task_auto_start)")
            .as_deref(),
        Some("2:2")
    );
}

// Given an approved loop workflow creating three marked tasks for Shopper after its run ends,
//   and the per-persona bound of one
// When automatic claims are made while the first task runs and after it closes
// Then the first task starts, the second claim starts nothing and the other two stay to do,
//   then the second task starts after the close
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_loop_creating_three_marked_tasks_claims_one_at_a_time() {
    let (_dir, _clock, engine) = fresh();
    propose(&engine, &loop_workflow(), true).await;
    let run = started(
        engine
            .run_owner_note(
                "auto-loop",
                "R-1",
                "note",
                Some(vec!["one".into(), "two".into(), "three".into()]),
            )
            .await
            .unwrap(),
    );
    assert_eq!(run.state.as_deref(), Some("succeeded"));
    let personas = vec!["shopper".to_owned()];
    let lease = Duration::from_secs(60);
    let (lock, first) = engine
        .claim_auto_task(&personas, 1, 4, 6, "one", lease)
        .await
        .unwrap()
        .expect("the oldest marked task starts");
    let first_id = format!("run:{}:created:0", run.run_id);
    assert_eq!(first.task.item.id, first_id);
    assert_eq!(first.task.item.state, "running");
    assert!(
        engine
            .claim_auto_task(&personas, 1, 4, 6, "blocked", lease)
            .await
            .unwrap()
            .is_none()
    );
    for n in 1..3 {
        let id = format!("run:{}:created:{n}", run.run_id);
        assert_eq!(
            engine.task(&id).unwrap().unwrap().item.state,
            "todo",
            "{id}"
        );
    }
    let closed = engine
        .close_delegated_task(
            &first_id,
            &lock,
            first.generation,
            crate::DelegationEnd::Done {
                answer: "done".into(),
                evidence: vec![],
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(closed.item.state, "done");
    let (_, second) = engine
        .claim_auto_task(&personas, 1, 4, 6, "two", lease)
        .await
        .unwrap()
        .expect("the next marked task starts after the close");
    assert_eq!(second.task.item.id, format!("run:{}:created:1", run.run_id));
}
