//! Workflow tasks that ask for their result on Telegram carry a stored mark with the task.

use super::branch::{fresh, started};
use super::*;

fn note_workflow(id: &str, assignee: &str, send_result: Option<&str>) -> Value {
    let mut create = json!({
        "assignee": assignee,
        "title": "event.payload.text",
        "category": "notes",
        "data": {}
    });
    if let Some(send_result) = send_result {
        create["send_result"] = json!(send_result);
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
        "lang": 1, "kind": "workflow", "id": "result-loop", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"count": {"type": "integer"}},
        "steps": [{"id": "guard", "if": "is_set(event.payload.items)",
            "then": [
                {"id": "each", "loop": {"over": "event.payload.items", "max": 3, "as": "item", "do": [
                    {"id": "created", "task": {"create": {
                        "assignee": "persona:shopper", "send_result": "telegram",
                        "title": "item", "category": "notes", "data": {}
                    }}}
                ]}},
                {"id": "counted", "output": {"count": "len(created)"}}
            ],
            "else": [{"id": "none", "output": {"count": "0"}}]
        }]
    })
}

// Given an approved workflow whose task step asks for the result to be sent on Telegram
// When the workflow creates its task from an owner's note
// Then the stored task carries the result-request mark and its view exposes it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workflow_task_created_with_send_result_telegram_carries_the_mark() {
    let (_dir, _clock, engine) = fresh();
    propose(
        &engine,
        &note_workflow("result-request", "persona:shopper", Some("telegram")),
        true,
    )
    .await;
    let run = started(
        engine
            .run_owner_note("result-request", "R-1", "Choisir une chaise", None)
            .await
            .unwrap(),
    );
    assert_eq!(run.state.as_deref(), Some("succeeded"));
    let id = format!("run:{}:started:0", run.run_id);
    let detail = serde_json::to_value(engine.task(&id).unwrap().unwrap()).unwrap();
    assert_eq!(detail["result_request"], json!(true), "{detail}");
    assert_eq!(
        engine
            .store
            .text_for_test("SELECT (SELECT count(*) FROM task) || ':' || (SELECT count(*) FROM task_result_request)")
            .as_deref(),
        Some("1:1")
    );
}

// Given an approved workflow whose task step sets no result request
// When the workflow creates its task from an owner's note
// Then the task carries no mark and its view has no result-request field
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workflow_task_without_send_result_carries_no_mark() {
    let (_dir, _clock, engine) = fresh();
    propose(
        &engine,
        &note_workflow("no-result-request", "persona:shopper", None),
        true,
    )
    .await;
    let run = started(
        engine
            .run_owner_note("no-result-request", "R-1", "Relire l'offre", None)
            .await
            .unwrap(),
    );
    assert_eq!(run.state.as_deref(), Some("succeeded"));
    let id = format!("run:{}:started:0", run.run_id);
    let detail = serde_json::to_value(engine.task(&id).unwrap().unwrap()).unwrap();
    assert!(detail.get("result_request").is_none(), "{detail}");
    assert_eq!(
        engine
            .store
            .text_for_test("SELECT (SELECT count(*) FROM task) || ':' || (SELECT count(*) FROM task_result_request)")
            .as_deref(),
        Some("1:0")
    );
}

// Given an approved workflow whose loop body creates a result-request task for each item
// When the workflow runs over a note holding two items
// Then both created tasks carry the mark, one per iteration
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_loop_creating_result_request_tasks_marks_each_one() {
    let (_dir, _clock, engine) = fresh();
    propose(&engine, &loop_workflow(), true).await;
    let run = started(
        engine
            .run_owner_note(
                "result-loop",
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
        assert_eq!(detail["result_request"], json!(true), "{detail}");
    }
    assert_eq!(
        engine
            .store
            .text_for_test("SELECT (SELECT count(*) FROM task) || ':' || (SELECT count(*) FROM task_result_request)")
            .as_deref(),
        Some("2:2")
    );
}

// Given a loop task creation whose `send_result` is null, a truth value, an expression, the
//   empty string or another value name
// When the workflow is proposed
// Then each is refused by the schema, which admits only the literal telegram
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_step_send_result_outside_telegram_is_refused() {
    let (_dir, _clock, engine) = fresh();
    for send_result in [
        json!(null),
        json!(false),
        json!("event.payload.text"),
        json!(""),
        json!("email"),
    ] {
        let mut workflow = loop_workflow();
        let create = &mut workflow["steps"][0]["then"][0]["loop"]["do"][0]["task"]["create"];
        create["send_result"] = send_result.clone();
        let Proposal::Invalid(errors) = engine
            .propose_workflow(serde_json::to_vec(&workflow).unwrap())
            .await
            .unwrap()
        else {
            panic!("{send_result} was accepted");
        };
        assert!(
            errors.iter().any(|error| error.code == "schema"
                && if send_result.is_null() {
                    error.path == "/steps/0/then/0/loop/do/0/task/create/send_result"
                } else {
                    error.path == "/steps/0"
                }),
            "{send_result}: {errors:?}"
        );
    }
}

// Given workflows whose task creation names the literal telegram, leaves it unset, or names it
//   with trailing whitespace
// When each workflow is proposed and the first two run on an owner's note
// Then the mark follows only the literal telegram and the padded value is refused
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_result_request_is_marked_only_by_the_literal_telegram() {
    let (_dir, _clock, engine) = fresh();
    for (name, flag) in [("listed", Some("telegram")), ("local", None)] {
        propose(&engine, &note_workflow(name, "persona:budget", flag), true).await;
        let run = started(
            engine
                .run_owner_note(name, "ref", "send_result: telegram", None)
                .await
                .unwrap(),
        );
        let id = format!("run:{}:started:0", run.run_id);
        let detail = serde_json::to_value(engine.task(&id).unwrap().unwrap()).unwrap();
        assert_eq!(
            detail["result_request"].as_bool().unwrap_or(false),
            flag.is_some(),
            "{name}: {detail}"
        );
    }
    let bad = note_workflow("bad", "persona:budget", Some("telegram "));
    assert!(matches!(
        engine
            .propose_workflow(serde_json::to_vec(&bad).unwrap())
            .await
            .unwrap(),
        Proposal::Invalid(_)
    ));
}
