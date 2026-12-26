//! Real call admission of callable workflows: authenticated caller scoping, typed arguments,
//! request deduplication and declared outputs.

use std::collections::BTreeMap;

use super::*;
use crate::{WorkflowCall, WorkflowCallState};
use assistant_api::web::{RunQuery, TaskQuery};

pub(super) fn callable_definition(id: &str, allow: &[&str], pin: &[&str]) -> Value {
    let mut value = json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [], "limits": {"allowance_s": 60},
        "callable": {
            "description": "Classe un document et renvoie sa décision.",
            "input": {
                "type": "object",
                "properties": {
                    "reference": {"type": "string"},
                    "lines": {"type": "array", "items": {"type": "string"}}
                },
                "required": ["reference"]
            },
            "allow": allow
        },
        "outputs": {"echo": {"type": "string"}},
        "steps": [
            {"id": "make_task", "task": {"create": {
                "assignee": "owner", "title": "event.payload.reference", "category": "calls",
                "data": {"reference": "event.payload.reference"}
            }}},
            {"id": "reply", "output": {"echo": "event.payload.reference"}}
        ]
    });
    if !pin.is_empty() {
        value["callable"]["pin"] = json!(pin);
    }
    value
}

fn mixed_definition(input: Value) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": "mix", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "callable": {
            "description": "Classe un document et renvoie sa décision.",
            "input": input,
            "allow": ["coordinator"]
        },
        "outputs": {"echo": {"type": "string"}},
        "steps": [{"id": "reply", "output": {"echo": "event.payload.text"}}]
    })
}

fn mixed_input() -> Value {
    json!({
        "type": "object",
        "properties": {
            "reference": {"type": "string"},
            "text": {"type": "string"},
            "items": {"type": "array", "items": {"type": "string"}}
        },
        "required": ["reference", "text"]
    })
}

struct CallHome {
    dir: tempfile::TempDir,
    clock: ControlledClock,
    engine: Engine,
}

fn call_home() -> CallHome {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine = open(&dir.path().join("engine.db"), &clock);
    CallHome { dir, clock, engine }
}

fn text(engine: &Engine, sql: &'static str) -> String {
    engine.store.text_for_test(sql).unwrap_or_default()
}

fn calls_tasks(engine: &Engine) -> Vec<TaskItem> {
    engine
        .tasks(&TaskQuery::default())
        .unwrap()
        .items
        .into_iter()
        .filter(|task| task.category == "calls")
        .collect()
}

fn call_runs(engine: &Engine, workflow: &str) -> Vec<(String, String)> {
    engine
        .runs(&RunQuery {
            workflow: Some(workflow.into()),
            ..RunQuery::default()
        })
        .unwrap()
        .items
        .into_iter()
        .map(|run| (run.id, run.state))
        .collect()
}

fn invoking(id: &str, target: &str) -> Value {
    let mut parent = callable_definition(id, &["coordinator", "budget"], &[]);
    parent["outputs"] = json!({});
    parent["steps"] = json!([
        {"id":"invoke", "call":{"workflow":target,
            "arguments":{"reference":"event.payload.reference"}}}
    ]);
    parent
}

async fn invoke(engine: &Engine, workflow: &str, request: &str) -> String {
    let WorkflowCall::Admitted { run_id } = engine
        .call_workflow("coordinator", request, workflow, json!({"reference":"R-9"}))
        .await
        .unwrap()
    else {
        panic!("expected admission")
    };
    run_id
}

fn failed_step(engine: &Engine, run: &str, code: &str) {
    let run = engine.run(run).unwrap().unwrap();
    assert_eq!(run.item.state, "failed");
    assert_eq!(run.path.len(), 1);
    assert_eq!(run.path[0].node_id, "invoke");
    assert_eq!(run.path[0].failure.as_deref(), Some(code));
    assert!(run.outputs.is_empty());
}

async fn queued_nested_child(engine: &Engine) -> String {
    propose(
        engine,
        &callable_definition("child", &["budget"], &[]),
        true,
    )
    .await;
    let mut parent = invoking("parent", "child");
    parent["subscribe"] = json!([{"event":"owner.note@1"}]);
    parent["callable"]["input"] = mixed_input();
    propose(engine, &parent, true).await;
    let WorkflowCall::Admitted { run_id } = engine
        .call_workflow(
            "coordinator",
            "parent",
            "parent",
            json!({"reference":"R-9", "text":"note"}),
        )
        .await
        .unwrap()
    else {
        panic!("parent admission")
    };
    assert_eq!(
        engine
            .drain_stopping(&|_, step| step != "make_task")
            .await
            .unwrap(),
        0
    );
    assert_eq!(call_runs(engine, "parent")[0].1, "waiting");
    run_id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nested_wait_expires_and_requests_child_cancel() {
    // Given a parent waiting for a child that cannot make progress.
    let home = call_home();
    let engine = &home.engine;
    let parent = queued_nested_child(engine).await;
    engine.store.execute_batch_for_test("INSERT INTO workflow_pause_control(workflow_id,paused) VALUES ('child',1); UPDATE run SET state='queued',claim_owner=NULL,claim_expiry=NULL WHERE workflow_id='child'".into()).await;
    // When the wait exceeds a day, then the parent fails and cancellation is requested.
    home.clock.advance(Duration::from_secs(86_401));
    engine.drive_call_runs().await.unwrap();
    failed_step(engine, &parent, "workflow_call_wait_expired");
    let child = &call_runs(engine, "child")[0].0;
    assert!(
        engine
            .run(&parent)
            .unwrap()
            .unwrap()
            .item
            .failure_cause
            .unwrap()
            .contains(child)
    );
    assert_eq!(
        text(
            engine,
            "SELECT CAST(cancel_requested AS TEXT) FROM run WHERE workflow_id='child'"
        ),
        "1"
    );
    assert!(calls_tasks(engine).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_nested_wait_prevents_the_child_step() {
    // Given a waiting parent and its child held before its first step.
    let home = call_home();
    let engine = &home.engine;
    let parent = queued_nested_child(engine).await;
    // When the parent is cancelled and the child claim expires, then neither starts an effect.
    engine.store.execute_batch_for_test("UPDATE run SET cancel_requested=1 WHERE workflow_id='parent'; UPDATE run SET state='queued',claim_owner=NULL,claim_expiry=NULL WHERE workflow_id='child'".into()).await;
    engine.drive_call_runs().await.unwrap();
    assert_eq!(
        engine.run(&parent).unwrap().unwrap().item.state,
        "cancelled"
    );
    assert_eq!(call_runs(engine, "child")[0].1, "cancelled");
    assert_eq!(
        text(
            engine,
            "SELECT CAST(cancel_requested AS TEXT) FROM run WHERE workflow_id='child'"
        ),
        "1"
    );
    assert!(calls_tasks(engine).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nested_call_refuses_output_contract_drift() {
    // Given a parent approved when the child declared `echo`.
    let home = call_home();
    let engine = &home.engine;
    let mut child = callable_definition("child", &["budget"], &[]);
    propose(engine, &child, true).await;
    let mut parent = invoking("parent", "child");
    parent["outputs"] = json!({"answer":{"type":"string"}});
    parent["steps"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"reply","output":{"answer":"invoke.outputs.echo"}}));
    propose(engine, &parent, true).await;
    // When the child no longer declares it, then the calling step fails before the next step.
    child["outputs"] = json!({});
    child["steps"].as_array_mut().unwrap().pop();
    propose(engine, &child, true).await;
    let parent = invoke(engine, "parent", "root").await;
    engine.drive_call_runs().await.unwrap();
    assert_eq!(call_runs(engine, "child")[0].1, "succeeded");
    failed_step(engine, &parent, "workflow_call_output_mismatch");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_and_timed_out_children_fail_the_parent() {
    // Given a child queued before it can do work, exercise each terminal path independently.
    for (update, state) in [
        ("cancel_requested=1", "cancelled"),
        ("remaining_allowance_ms=0", "timed_out"),
    ] {
        let home = call_home();
        let engine = &home.engine;
        let parent = queued_nested_child(engine).await;
        let child = call_runs(engine, "child")[0].0.clone();
        // When its cancellation or exhausted allowance is observed, then neither run writes outputs.
        engine
            .store
            .execute_batch_for_test(format!(
                "UPDATE run SET state='queued',claim_owner=NULL,
            claim_expiry=NULL,{update} WHERE workflow_id='child'"
            ))
            .await;
        assert_eq!(engine.drive_call_runs().await.unwrap(), 2);
        assert_eq!(
            call_runs(engine, "child"),
            vec![(child.clone(), state.into())]
        );
        failed_step(engine, &parent, "workflow_call_child_failed");
        assert_eq!(
            engine.run(&parent).unwrap().unwrap().item.failure_cause,
            Some(format!("child workflow run {child} ended {state}"))
        );
        assert!(calls_tasks(engine).is_empty());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nested_call_preserves_cap_diagnostics_without_admitting_a_second_child() {
    // Given that the callee has spent its only run today.
    let home = call_home();
    let engine = &home.engine;
    let mut child = callable_definition("child", &["coordinator", "budget"], &[]);
    child["limits"]["runs_per_day"] = json!(1);
    propose(engine, &child, true).await;
    propose(engine, &invoking("parent", "child"), true).await;
    let first = invoke(engine, "child", "first").await;
    assert_eq!(engine.drive_call_runs().await.unwrap(), 1);
    // When the parent attempts another call, then only its own failure and the cap hit are stored.
    let parent = invoke(engine, "parent", "parent").await;
    assert_eq!(engine.drive_call_runs().await.unwrap(), 1);
    failed_step(engine, &parent, "runs_per_day_reached");
    assert_eq!(
        call_runs(engine, "child"),
        vec![(first, "succeeded".into())]
    );
    assert!(
        engine
            .workflow_call_state("budget", &format!("{parent}:invoke"), "child")
            .unwrap()
            .is_none()
    );
    assert_eq!(
        text(engine, "SELECT CAST(count(*) AS TEXT) FROM event"),
        "2"
    );
    assert_eq!(
        text(engine, "SELECT CAST(count(*) AS TEXT) FROM workflow_call"),
        "2"
    );
    assert_eq!(
        text(
            engine,
            "SELECT value FROM kv_entry WHERE owner_kind='cap.hit' AND owner_id='child'"
        ),
        "1"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nested_call_refusal_and_child_failure_end_the_parent_step() {
    // Given one unauthorized callee and one that fails during a task step.
    let home = call_home();
    let engine = &home.engine;
    let denied = callable_definition("denied", &["coordinator"], &[]);
    propose(engine, &denied, true).await;
    let mut broken = callable_definition("broken", &["budget"], &[]);
    broken["steps"][0]["task"]["create"]["title"] = json!("''");
    propose(engine, &broken, true).await;
    propose(engine, &invoking("deny_parent", "denied"), true).await;
    propose(engine, &invoking("fail_parent", "broken"), true).await;
    // When each parent runs, then refusal starts no child and execution failure names its child.
    let denied_parent = invoke(engine, "deny_parent", "deny").await;
    let failed_parent = invoke(engine, "fail_parent", "fail").await;
    assert_eq!(engine.drive_call_runs().await.unwrap(), 3);
    failed_step(engine, &denied_parent, "unauthorized");
    failed_step(engine, &failed_parent, "workflow_call_child_failed");
    assert!(call_runs(engine, "denied").is_empty());
    let child = engine
        .workflow_call_state("budget", &format!("{failed_parent}:invoke"), "broken")
        .unwrap()
        .unwrap();
    assert_eq!(child.state, "failed");
    assert!(child.outputs.is_empty());
    assert_eq!(
        engine
            .run(&failed_parent)
            .unwrap()
            .unwrap()
            .item
            .failure_cause,
        Some(format!("child workflow run {} ended failed", child.run_id))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nested_call_refuses_the_sixth_link() {
    // Given seven approved workflows in a chain.
    let home = call_home();
    let engine = &home.engine;
    propose(engine, &callable_definition("w6", &["budget"], &[]), true).await;
    for depth in (0..6).rev() {
        propose(
            engine,
            &invoking(&format!("w{depth}"), &format!("w{}", depth + 1)),
            true,
        )
        .await;
    }
    // When the root runs, then the sixth link is refused and every admitted ancestor fails.
    let root = invoke(engine, "w0", "root").await;
    assert_eq!(engine.drive_call_runs().await.unwrap(), 6);
    assert!(call_runs(engine, "w6").is_empty());
    let last = call_runs(engine, "w5");
    assert_eq!(last.len(), 1);
    failed_step(engine, &last[0].0, "workflow_call_depth_exceeded");
    failed_step(engine, &root, "workflow_call_child_failed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nested_call_checks_current_pause_and_revocation() {
    // Given two approved callees, one paused and the other with a revoked grant.
    let home = call_home();
    let engine = &home.engine;
    for child in ["paused", "revoked"] {
        propose(engine, &callable_definition(child, &["budget"], &[]), true).await;
        propose(engine, &invoking(&format!("parent_{child}"), child), true).await;
    }
    engine
        .store
        .execute_batch_for_test(
            "INSERT INTO workflow_pause_control(workflow_id,paused) VALUES ('paused',1);
        UPDATE grant_right SET revoked_at=1 WHERE holder_kind='persona' AND holder_id='budget'
        AND target_kind='workflow' AND target_id='revoked' AND right_name='execute';"
                .into(),
        )
        .await;
    // When the parents try to call, then neither refusal creates a child identity, run or event.
    for (child, code) in [("paused", "workflow_paused"), ("revoked", "unauthorized")] {
        let parent = invoke(engine, &format!("parent_{child}"), child).await;
        assert_eq!(engine.drive_call_runs().await.unwrap(), 1);
        failed_step(engine, &parent, code);
        assert!(call_runs(engine, child).is_empty());
        assert!(
            engine
                .workflow_call_state("budget", &format!("{parent}:invoke"), child)
                .unwrap()
                .is_none()
        );
    }
    assert_eq!(
        text(engine, "SELECT CAST(count(*) AS TEXT) FROM event"),
        "2"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nested_call_refuses_a_cycle_through_an_older_pinned_version() {
    // Given a pinned old A that calls B, and new approved definitions where B calls A.
    let home = call_home();
    let engine = &home.engine;
    let plain_b = callable_definition("b", &["budget"], &[]);
    propose(engine, &plain_b, true).await;
    propose(engine, &invoking("a", "b"), true).await;
    let a = invoke(engine, "a", "root").await;
    let plain_a = callable_definition("a", &["coordinator", "budget"], &[]);
    propose(engine, &plain_a, true).await;
    propose(engine, &invoking("b", "a"), true).await;
    // When the pinned A runs, then B is admitted but cannot start a second A.
    assert_eq!(engine.drive_call_runs().await.unwrap(), 2);
    assert_eq!(call_runs(engine, "a"), vec![(a.clone(), "failed".into())]);
    let b = call_runs(engine, "b");
    assert_eq!(b.len(), 1);
    failed_step(engine, &b[0].0, "workflow_call_cycle");
    failed_step(engine, &a, "workflow_call_child_failed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nested_call_releases_worker_and_returns_the_child_output_after_restart() {
    // Given a callable child and a parent that forwards its typed result.
    let home = call_home();
    let engine = &home.engine;
    let mut child = callable_definition("child", &["budget"], &[]);
    child["steps"].as_array_mut().unwrap().insert(0, json!({"id":"ask_owner","ask":{
        "context":"event.payload.reference", "options":["keep"], "on_answer":{"keep":[]}, "on_refused":[]
    }}));
    propose(engine, &child, true).await;
    let mut parent = callable_definition("parent", &["coordinator"], &[]);
    parent["steps"] = json!([
        {"id":"invoke", "call":{"workflow":"child", "arguments":{"reference":"event.payload.reference"}}},
        {"id":"reply", "output":{"echo":"invoke.outputs.echo"}}
    ]);
    propose(engine, &parent, true).await;
    // When the parent runs, its first claim is released so the child can run.
    let WorkflowCall::Admitted { run_id } = engine
        .call_workflow(
            "coordinator",
            "nested",
            "parent",
            json!({"reference":"R-9"}),
        )
        .await
        .unwrap()
    else {
        panic!("expected admission")
    };
    assert_eq!(engine.drive_call_runs().await.unwrap(), 0);
    assert_eq!(
        call_runs(engine, "parent"),
        vec![(run_id.clone(), "waiting".into())]
    );
    let children = call_runs(engine, "child");
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].1, "waiting");
    let card = super::ask::pending_card(engine, &children[0].0).await;
    home.engine.close();
    let reopened = open(&home.dir.path().join("engine.db"), &home.clock);
    let engine = &reopened;
    assert_eq!(engine.drive_call_runs().await.unwrap(), 0);
    engine
        .answer_card(&card.id, &card.binding, "keep", Surface::Web)
        .await
        .unwrap();
    assert_eq!(engine.drive_call_runs().await.unwrap(), 2);
    assert_eq!(engine.drive_call_runs().await.unwrap(), 0);
    // Then there is exactly one successful child and the parent returns its declared output.
    assert_eq!(call_runs(engine, "child").len(), 1);
    assert_eq!(
        call_runs(engine, "child"),
        vec![(children[0].0.clone(), "succeeded".into())]
    );
    let state = engine
        .workflow_call_state("coordinator", "nested", "parent")
        .unwrap()
        .unwrap();
    assert_eq!(state.run_id, run_id);
    assert_eq!(state.state, "succeeded");
    assert_eq!(
        state.outputs,
        BTreeMap::from([("echo".into(), json!("R-9"))])
    );
}

// Given an approved callable workflow allowed for coordinator and budget
// When each persona calls it with the same request id and different typed arguments, then the
//   call runs, then an unallowed persona and malformed arguments call it
// Then each caller gets its own run and declared output, retrieval is scoped to its caller, and
//   the refused calls write nothing
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn callable_admits_two_personas_with_typed_arguments_and_returns_declared_outputs() {
    let home = call_home();
    let engine = &home.engine;
    propose(
        engine,
        &callable_definition("classeur", &["coordinator", "budget"], &["coordinator"]),
        true,
    )
    .await;
    let coordinator = engine
        .call_workflow(
            "coordinator",
            "req-1",
            "classeur",
            json!({"reference": "C-1"}),
        )
        .await
        .unwrap();
    let budget = engine
        .call_workflow("budget", "req-1", "classeur", json!({"reference": "B-1"}))
        .await
        .unwrap();
    let (run_c, run_b) = match (coordinator, budget) {
        (WorkflowCall::Admitted { run_id: run_c }, WorkflowCall::Admitted { run_id: run_b }) => {
            (run_c, run_b)
        }
        other => panic!("both callers are admitted: {other:?}"),
    };
    assert_ne!(
        run_c, run_b,
        "the same request id from two callers is two runs"
    );
    let pending: Option<WorkflowCallState> = engine
        .workflow_call_state("coordinator", "req-1", "classeur")
        .unwrap();
    let pending = pending.expect("the coordinator's call");
    assert_eq!(
        (
            pending.run_id.as_str(),
            pending.state.as_str(),
            pending.terminal
        ),
        (run_c.as_str(), "queued", false)
    );
    assert!(pending.outputs.is_empty());
    assert_eq!(
        engine
            .workflow_call_state("ops", "req-1", "classeur")
            .unwrap(),
        None
    );
    assert_eq!(
        engine
            .workflow_call_state("coordinator", "req-1", "autre")
            .unwrap(),
        None
    );
    assert_eq!(engine.drain_runs().await.unwrap(), 2);
    let coord_state = engine
        .workflow_call_state("coordinator", "req-1", "classeur")
        .unwrap()
        .unwrap();
    assert_eq!(
        (coord_state.state.as_str(), coord_state.terminal),
        ("succeeded", true)
    );
    assert_eq!(coord_state.outputs.get("echo"), Some(&json!("C-1")));
    assert_eq!(coord_state.outputs.len(), 1);
    let budget_state = engine
        .workflow_call_state("budget", "req-1", "classeur")
        .unwrap()
        .unwrap();
    assert_eq!(budget_state.run_id, run_b);
    assert_eq!(budget_state.outputs.get("echo"), Some(&json!("B-1")));
    let mut titles: Vec<String> = calls_tasks(engine)
        .into_iter()
        .map(|task| task.title)
        .collect();
    titles.sort();
    assert_eq!(titles, ["B-1", "C-1"]);

    let refused = engine
        .call_workflow("ops", "req-2", "classeur", json!({"reference": "O-1"}))
        .await
        .unwrap();
    assert_eq!(refused, WorkflowCall::Refused(crate::Refusal::Unauthorized));
    let invalid = engine
        .call_workflow("budget", "req-3", "classeur", json!({}))
        .await
        .unwrap();
    assert!(
        matches!(
            &invalid,
            WorkflowCall::Refused(crate::Refusal::InvalidInput(_))
        ),
        "{invalid:?}"
    );
    let extra = engine
        .call_workflow(
            "budget",
            "req-4",
            "classeur",
            json!({"reference": "E-1", "extra": true}),
        )
        .await
        .unwrap();
    assert!(
        matches!(
            &extra,
            WorkflowCall::Refused(crate::Refusal::InvalidInput(_))
        ),
        "{extra:?}"
    );
    assert_eq!(
        text(
            engine,
            "SELECT CAST(MAX(remaining_allowance_ms) AS TEXT) FROM run WHERE workflow_id='classeur'"
        ),
        "60000",
        "the pinned allowance_s of 60"
    );
    assert_eq!(
        text(
            engine,
            "SELECT CAST(COUNT(*) AS TEXT) FROM event WHERE source_id='workflow_call'"
        ),
        "2"
    );
    assert_eq!(
        text(
            engine,
            "SELECT CAST(COUNT(*) AS TEXT) FROM run WHERE workflow_id='classeur'"
        ),
        "2"
    );
}

// Given an approved callable workflow and a second callable workflow
// When the same caller sends two concurrent calls with one request id, then mismatched input and
//   workflow reuse that request id, then the engine restarts and sends the same call again
// Then one run and one task exist, the retry returns that run, mismatches are conflicts, and
//   neither drains nor reopening dispatches or charges a second time
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn callable_duplicate_request_is_idempotent_across_restart_and_concurrency() {
    let home = call_home();
    let dir = home.dir;
    let clock = home.clock;
    let engine = home.engine;
    propose(
        &engine,
        &callable_definition("classeur", &["coordinator"], &[]),
        true,
    )
    .await;
    propose(
        &engine,
        &callable_definition("autre", &["coordinator"], &[]),
        true,
    )
    .await;
    let args = json!({"reference": "D-1"});
    let (first, second) = tokio::join!(
        engine.call_workflow("coordinator", "req-dup", "classeur", args.clone()),
        engine.call_workflow("coordinator", "req-dup", "classeur", args.clone())
    );
    let run_id = match (first.unwrap(), second.unwrap()) {
        (WorkflowCall::Admitted { run_id }, WorkflowCall::Duplicate { run_id: same })
        | (WorkflowCall::Duplicate { run_id: same }, WorkflowCall::Admitted { run_id })
            if run_id == same =>
        {
            run_id
        }
        other => panic!("one admitted and one duplicate expected: {other:?}"),
    };
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    assert_eq!(
        engine
            .workflow_call_state("coordinator", "req-dup", "classeur")
            .unwrap()
            .unwrap()
            .outputs
            .get("echo"),
        Some(&json!("D-1"))
    );
    assert_eq!(
        text(
            &engine,
            "SELECT CAST(COUNT(*) AS TEXT) FROM run WHERE workflow_id='classeur'"
        ),
        "1"
    );
    assert_eq!(
        text(
            &engine,
            "SELECT CAST(COUNT(*) AS TEXT) FROM event WHERE source_id='workflow_call'"
        ),
        "1"
    );
    assert_eq!(
        text(
            &engine,
            "SELECT CAST(COUNT(*) AS TEXT) FROM task WHERE category='calls'"
        ),
        "1"
    );
    assert_eq!(
        engine
            .call_workflow(
                "coordinator",
                "req-dup",
                "classeur",
                json!({"reference": "D-2"})
            )
            .await
            .unwrap(),
        WorkflowCall::Conflict
    );
    assert_eq!(
        engine
            .call_workflow("coordinator", "req-dup", "autre", args.clone())
            .await
            .unwrap(),
        WorkflowCall::Conflict
    );
    assert_eq!(
        text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM run"),
        "1",
        "conflicts write no run"
    );
    assert_eq!(
        text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM event"),
        "1",
        "conflicts write no event"
    );

    engine.close();
    let engine = open(&dir.path().join("engine.db"), &clock);
    assert_eq!(
        engine
            .call_workflow("coordinator", "req-dup", "classeur", args)
            .await
            .unwrap(),
        WorkflowCall::Duplicate {
            run_id: run_id.clone()
        }
    );
    assert_eq!(
        engine
            .call_workflow(
                "coordinator",
                "req-dup",
                "classeur",
                json!({"reference": "D-3"})
            )
            .await
            .unwrap(),
        WorkflowCall::Conflict
    );
    assert_eq!(engine.drain_runs().await.unwrap(), 0);
    assert_eq!(
        text(
            &engine,
            "SELECT CAST(COUNT(*) AS TEXT) FROM task WHERE category='calls'"
        ),
        "1"
    );
    assert_eq!(
        text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM run"),
        "1",
        "the restarted engine still holds one run"
    );
    assert_eq!(
        text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM event"),
        "1",
        "the restarted engine still holds one event"
    );
    let state = engine
        .workflow_call_state("coordinator", "req-dup", "classeur")
        .unwrap()
        .unwrap();
    assert_eq!(state.run_id, run_id);
    assert_eq!(state.outputs.get("echo"), Some(&json!("D-1")));
}

// Given an approved callable workflow producing the reference from its input
// When one call is admitted, then a new version producing a constant is approved, then the first
//   run is drained and a second call is admitted under the new version
// Then the first run stays pinned to version 1 and returns the reference; the second call uses
//   version 2 and returns its constant
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn callable_call_pins_the_active_version_through_a_new_version() {
    let home = call_home();
    let engine = &home.engine;
    let first = callable_definition("classeur", &["coordinator"], &[]);
    propose(engine, &first, true).await;
    let call = engine
        .call_workflow(
            "coordinator",
            "req-pin",
            "classeur",
            json!({"reference": "old"}),
        )
        .await
        .unwrap();
    let WorkflowCall::Admitted { run_id: pinned_run } = call else {
        panic!("the call is admitted: {call:?}");
    };
    let mut second = callable_definition("classeur", &["coordinator"], &[]);
    second["steps"][1]["output"]["echo"] = json!("'v2'");
    propose(engine, &second, true).await;
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    let pinned = engine
        .workflow_call_state("coordinator", "req-pin", "classeur")
        .unwrap()
        .unwrap();
    assert_eq!(pinned.run_id, pinned_run);
    assert_eq!(pinned.outputs.get("echo"), Some(&json!("old")));
    assert_eq!(
        engine
            .run(&pinned_run)
            .unwrap()
            .unwrap()
            .item
            .definition_version,
        Some(1)
    );
    let next = engine
        .call_workflow(
            "coordinator",
            "req-pin-2",
            "classeur",
            json!({"reference": "new"}),
        )
        .await
        .unwrap();
    let WorkflowCall::Admitted { run_id: next_run } = next else {
        panic!("the second call is admitted: {next:?}");
    };
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    let latest = engine
        .workflow_call_state("coordinator", "req-pin-2", "classeur")
        .unwrap()
        .unwrap();
    assert_eq!(latest.run_id, next_run);
    assert_eq!(latest.outputs.get("echo"), Some(&json!("v2")));
    assert_eq!(
        engine
            .run(&next_run)
            .unwrap()
            .unwrap()
            .item
            .definition_version,
        Some(2)
    );
}

// Given an approved callable workflow allowed for coordinator and budget, a revoked grant, a
//   paused workflow, a paused persona, a disabled workflow, an event-only workflow and an
//   unknown workflow
// When each rejected call is attempted
// Then each is refused with its reason and no event, run, call identity or task is written
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn callable_rejections_revoked_wrong_paused_writes_nothing() {
    let home = call_home();
    let engine = &home.engine;
    propose(
        engine,
        &callable_definition("classeur", &["coordinator", "budget"], &[]),
        true,
    )
    .await;
    let event_only = json!({
        "lang": 1, "kind": "workflow", "id": "matin", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [], "subscribe": [],
        "limits": {"allowance_s": 60}, "outputs": {"ok": {"type": "boolean"}},
        "steps": [{"id": "ok", "output": {"ok": "True"}}]
    });
    propose(engine, &event_only, true).await;
    let call = |caller: &'static str, request: &'static str, workflow: &'static str| {
        let engine = engine.clone();
        async move {
            engine
                .call_workflow(caller, request, workflow, json!({"reference": "R-1"}))
                .await
                .unwrap()
        }
    };
    assert_eq!(
        call("ops", "r1", "classeur").await,
        WorkflowCall::Refused(crate::Refusal::Unauthorized)
    );
    engine
        .store
        .execute_batch_for_test(
            "UPDATE grant_right SET revoked_at=1
             WHERE holder_kind='persona' AND holder_id='budget' AND target_kind='workflow'
               AND target_id='classeur' AND right_name='execute';"
                .into(),
        )
        .await;
    assert_eq!(
        call("budget", "r2", "classeur").await,
        WorkflowCall::Refused(crate::Refusal::Unauthorized)
    );
    engine
        .store
        .execute_batch_for_test(
            "INSERT INTO workflow_pause_control(workflow_id,paused) VALUES ('classeur',1);".into(),
        )
        .await;
    assert_eq!(
        call("coordinator", "r3", "classeur").await,
        WorkflowCall::Refused(crate::Refusal::WorkflowPaused)
    );
    engine
        .store
        .execute_batch_for_test(
            "UPDATE workflow_pause_control SET paused=0 WHERE workflow_id='classeur';
             UPDATE persona SET state='paused' WHERE id='budget';"
                .into(),
        )
        .await;
    assert_eq!(
        call("coordinator", "r4", "classeur").await,
        WorkflowCall::Refused(crate::Refusal::PersonaPaused)
    );
    engine
        .store
        .execute_batch_for_test(
            "UPDATE persona SET state='enabled' WHERE id='budget';
             UPDATE workflow SET state='disabled' WHERE id='classeur';"
                .into(),
        )
        .await;
    assert_eq!(
        call("coordinator", "r5", "classeur").await,
        WorkflowCall::Refused(crate::Refusal::WorkflowNotEnabled)
    );
    engine
        .store
        .execute_batch_for_test("UPDATE workflow SET state='enabled' WHERE id='classeur';".into())
        .await;
    assert_eq!(
        call("coordinator", "r6", "matin").await,
        WorkflowCall::Refused(crate::Refusal::NotCallable)
    );
    assert_eq!(
        call("coordinator", "r7", "ghost").await,
        WorkflowCall::Refused(crate::Refusal::UnknownWorkflow)
    );
    for sql in [
        "SELECT CAST(COUNT(*) AS TEXT) FROM event",
        "SELECT CAST(COUNT(*) AS TEXT) FROM run",
        "SELECT CAST(COUNT(*) AS TEXT) FROM workflow_call",
        "SELECT CAST(COUNT(*) AS TEXT) FROM task",
    ] {
        assert_eq!(text(engine, sql), "0", "{sql}");
    }
}

// Given an approved callable workflow capped at one run per Paris day
// When one call is admitted, the same request is retried and a distinct request arrives
// Then the retry is a duplicate of the same run, the distinct request is refused at the cap, and
//   only one event, run and call identity exist
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn callable_daily_cap_counts_new_calls_once_and_refuses_more() {
    let home = call_home();
    let engine = &home.engine;
    let mut workflow = callable_definition("classeur", &["coordinator"], &[]);
    workflow["limits"]["runs_per_day"] = json!(1);
    propose(engine, &workflow, true).await;
    let first = engine
        .call_workflow(
            "coordinator",
            "cap-1",
            "classeur",
            json!({"reference": "C-1"}),
        )
        .await
        .unwrap();
    let WorkflowCall::Admitted { run_id } = first else {
        panic!("the first call is admitted: {first:?}");
    };
    assert_eq!(
        engine
            .call_workflow(
                "coordinator",
                "cap-1",
                "classeur",
                json!({"reference": "C-1"})
            )
            .await
            .unwrap(),
        WorkflowCall::Duplicate {
            run_id: run_id.clone()
        }
    );
    assert_eq!(
        engine
            .call_workflow(
                "coordinator",
                "cap-2",
                "classeur",
                json!({"reference": "C-2"})
            )
            .await
            .unwrap(),
        WorkflowCall::Refused(crate::Refusal::RunsPerDayReached)
    );
    for sql in [
        "SELECT CAST(COUNT(*) AS TEXT) FROM event WHERE source_id='workflow_call'",
        "SELECT CAST(COUNT(*) AS TEXT) FROM run WHERE workflow_id='classeur'",
        "SELECT CAST(COUNT(*) AS TEXT) FROM workflow_call",
    ] {
        assert_eq!(text(engine, sql), "1", "{sql}");
    }
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
}

// Given an event-only workflow subscribed to the owner's notes and an approved callable workflow
// When an owner's note runs, then the callable workflow is called and drained
// Then the note event, run and task are unchanged, the call creates only its own run and task
//   with a `workflow.call@1` event, and the unrelated workflow gains no run
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn callable_call_leaves_event_only_workflows_and_their_events_unchanged() {
    let home = call_home();
    let engine = &home.engine;
    engine.install_owner_note().await.unwrap();
    let notes = json!({
        "lang": 1, "kind": "workflow", "id": "veille", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"seen": {"type": "string"}},
        "steps": [
            {"id": "note_task", "task": {"create": {
                "assignee": "owner", "title": "event.payload.text", "category": "notes",
                "data": {"reference": "event.payload.reference"}
            }}},
            {"id": "record", "output": {"seen": "event.payload.text"}}
        ]
    });
    propose(engine, &notes, true).await;
    let started = engine
        .run_owner_note("veille", "N-1", "Rappeler le plombier", None)
        .await
        .unwrap();
    assert!(
        matches!(&started, NoteSubmitted::Started(run) if run.state.as_deref() == Some("succeeded")),
        "{started:?}"
    );
    let before = text(
        engine,
        "SELECT payload || '|' || content_hash FROM event
         WHERE source_id='owner' AND event_id='owner-note:veille:N-1'",
    );
    propose(
        engine,
        &callable_definition("classeur", &["coordinator"], &[]),
        true,
    )
    .await;
    let call = engine
        .call_workflow(
            "coordinator",
            "req-old",
            "classeur",
            json!({"reference": "C-1"}),
        )
        .await
        .unwrap();
    let WorkflowCall::Admitted { run_id } = call else {
        panic!("the call is admitted: {call:?}");
    };
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    let after = text(
        engine,
        "SELECT payload || '|' || content_hash FROM event
         WHERE source_id='owner' AND event_id='owner-note:veille:N-1'",
    );
    assert_eq!(after, before, "the old event is unchanged");
    assert_eq!(
        call_runs(engine, "veille"),
        [("event:1:veille".to_owned(), "succeeded".to_owned())]
    );
    assert_eq!(
        call_runs(engine, "classeur"),
        [(run_id.clone(), "succeeded".to_owned())]
    );
    let detail = engine.run(&run_id).unwrap().unwrap();
    assert_eq!(detail.item.event_kind.as_deref(), Some("workflow.call@1"));
    assert_eq!(
        text(
            engine,
            "SELECT CAST(COUNT(*) AS TEXT) FROM task WHERE category='notes'"
        ),
        "1"
    );
    assert_eq!(calls_tasks(engine).len(), 1);
}

// Given an approved callable workflow that also subscribes to the owner's notes
// When it is called with matching arguments, then runs from an owner's note, and a proposal
//   declares an incompatible callable input
// Then both the call and the event run read the typed event.payload, and the incompatible
//   proposal is refused at /callable/input with nothing stored
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn callable_mixed_workflow_reuses_typed_event_payload_for_call_and_event() {
    let home = call_home();
    let engine = &home.engine;
    engine.install_owner_note().await.unwrap();
    propose(engine, &mixed_definition(mixed_input()), true).await;
    let call = engine
        .call_workflow(
            "coordinator",
            "req-mix",
            "mix",
            json!({"reference": "C-1", "text": "bonjour"}),
        )
        .await
        .unwrap();
    let WorkflowCall::Admitted { run_id } = call else {
        panic!("the mixed call is admitted: {call:?}");
    };
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    let state = engine
        .workflow_call_state("coordinator", "req-mix", "mix")
        .unwrap()
        .unwrap();
    assert_eq!(state.run_id, run_id);
    assert_eq!(state.outputs.get("echo"), Some(&json!("bonjour")));
    let note = engine
        .run_owner_note("mix", "N-1", "salut", None)
        .await
        .unwrap();
    assert!(
        matches!(&note, NoteSubmitted::Started(run) if run.state.as_deref() == Some("succeeded")),
        "{note:?}"
    );
    let note_detail = engine
        .run(&match note {
            NoteSubmitted::Started(run) => run.run_id,
            _ => unreachable!(),
        })
        .unwrap()
        .unwrap();
    assert_eq!(note_detail.outputs[0].value, json!("salut"));
    let incompatible = mixed_definition(json!({
        "type": "object",
        "properties": {"reference": {"type": "integer"}, "text": {"type": "string"}},
        "required": ["reference", "text"]
    }));
    let before = text(engine, "SELECT CAST(COUNT(*) AS TEXT) FROM workflow");
    let Proposal::Invalid(errors) = engine
        .propose_workflow(serde_json::to_vec(&incompatible).unwrap())
        .await
        .unwrap()
    else {
        panic!("the incompatible mixed workflow was accepted");
    };
    assert!(
        errors
            .iter()
            .any(|error| error.code == "callable_input_event_mismatch"
                && error.path == "/callable/input"),
        "{errors:?}"
    );
    assert_eq!(
        text(engine, "SELECT CAST(COUNT(*) AS TEXT) FROM workflow"),
        before
    );
}

// Given an approved callable workflow whose input has a nested object, and one admitted call
// When the run finishes, an undeclared output row appears for it, the caller's grant is revoked,
//   and calls arrive with an unknown nested field, a new request id and the original request id
// Then readback returns only the declared output, the nested unknown field and the new request are
//   refused without writes, and the original request still returns its run as a duplicate
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn callable_revocation_keeps_earlier_calls_and_readback_hides_undeclared_outputs() {
    let home = call_home();
    let engine = &home.engine;
    let mut definition = callable_definition("classeur", &["coordinator"], &[]);
    definition["callable"]["input"]["properties"]["meta"] =
        json!({"type": "object", "properties": {"source": {"type": "string"}}});
    propose(engine, &definition, true).await;
    let arguments = json!({"reference": "R-1", "meta": {"source": "mail"}});
    let WorkflowCall::Admitted { run_id } = engine
        .call_workflow("coordinator", "first", "classeur", arguments.clone())
        .await
        .unwrap()
    else {
        panic!("the first call was not admitted");
    };
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    engine
        .store
        .execute_batch_for_test(
            "INSERT INTO output (run_id, workflow_id, name, triggering_time, admission_sequence,
                schema_version, value)
             SELECT run_id, workflow_id, 'undeclared', triggering_time, admission_sequence,
                schema_version, '\"hidden\"'
             FROM output WHERE workflow_id='classeur';"
                .into(),
        )
        .await;
    let state = engine
        .workflow_call_state("coordinator", "first", "classeur")
        .unwrap()
        .unwrap();
    assert_eq!(
        state.outputs,
        BTreeMap::from([("echo".to_owned(), json!("R-1"))])
    );
    let counts = || {
        [
            "SELECT CAST(COUNT(*) AS TEXT) FROM event",
            "SELECT CAST(COUNT(*) AS TEXT) FROM run",
            "SELECT CAST(COUNT(*) AS TEXT) FROM workflow_call",
        ]
        .map(|sql| text(engine, sql))
    };
    let before = counts();
    let nested = engine
        .call_workflow(
            "coordinator",
            "nested",
            "classeur",
            json!({"reference": "R-2", "meta": {"source": "mail", "extra": 1}}),
        )
        .await
        .unwrap();
    assert!(
        matches!(
            &nested,
            WorkflowCall::Refused(crate::Refusal::InvalidInput(_))
        ),
        "{nested:?}"
    );
    engine
        .store
        .execute_batch_for_test(
            "UPDATE grant_right SET revoked_at=1
             WHERE holder_id='coordinator' AND target_id='classeur' AND right_name='execute';"
                .into(),
        )
        .await;
    assert_eq!(
        engine
            .call_workflow("coordinator", "second", "classeur", arguments.clone())
            .await
            .unwrap(),
        WorkflowCall::Refused(crate::Refusal::Unauthorized)
    );
    assert_eq!(
        engine
            .call_workflow("coordinator", "first", "classeur", arguments)
            .await
            .unwrap(),
        WorkflowCall::Duplicate { run_id }
    );
    assert_eq!(counts(), before);
}

// Given an approved callable workflow and the host's event-run worker idle
// When a persona calls it and waits for the call, with no manual drain anywhere
// Then the worker drives the call run at once and the waiter returns its terminal state and
//   declared output
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn callable_call_run_is_driven_by_the_event_run_worker_and_waited_for() {
    let home = call_home();
    let engine = &home.engine;
    propose(
        engine,
        &callable_definition("classeur", &["budget"], &[]),
        true,
    )
    .await;
    let worker = tokio::spawn(engine.clone().run_event_runs());
    // Let the worker find nothing to do and go to sleep first: the call must wake it.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let admitted = engine
        .call_workflow("budget", "req-w", "classeur", json!({"reference": "W-1"}))
        .await
        .unwrap();
    assert!(
        matches!(admitted, WorkflowCall::Admitted { .. }),
        "{admitted:?}"
    );
    let state = tokio::time::timeout(
        Duration::from_secs(20),
        engine.wait_workflow_call("budget", "req-w", "classeur"),
    )
    .await
    .expect("the waiter returns once the worker has driven the run")
    .unwrap()
    .unwrap();
    worker.abort();
    assert_eq!(state.state, "succeeded", "{state:?}");
    assert!(state.terminal);
    assert_eq!(state.outputs["echo"], json!("W-1"));
}

// Given a call whose run nothing drives
// When its caller waits past the workflow's allowance on the engine clock
// Then the wait ends there with the run still pending, and the run is unchanged
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn callable_wait_ends_at_the_workflow_allowance_with_the_run_pending() {
    let home = call_home();
    let engine = home.engine.clone();
    propose(
        &engine,
        &callable_definition("classeur", &["budget"], &[]),
        true,
    )
    .await;
    engine
        .call_workflow("budget", "req-b", "classeur", json!({"reference": "B-1"}))
        .await
        .unwrap();
    let waiter = {
        let engine = engine.clone();
        tokio::spawn(async move {
            engine
                .wait_workflow_call("budget", "req-b", "classeur")
                .await
        })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        !waiter.is_finished(),
        "the wait holds while the run may still finish"
    );
    home.clock.advance(Duration::from_secs(61));
    let state = tokio::time::timeout(Duration::from_secs(20), waiter)
        .await
        .expect("the wait ends at the allowance")
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(!state.terminal, "{state:?}");
    assert_eq!(state.state, "queued");
}

// Given an admitted call and no event-run worker
// When the drives that follow notes and invoices run, and the event-run drive runs
// Then none of them takes the call run: only the call worker does
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn callable_call_runs_are_left_to_the_call_drive_not_the_event_drive() {
    let home = call_home();
    let engine = &home.engine;
    propose(
        engine,
        &callable_definition("classeur", &["budget"], &[]),
        true,
    )
    .await;
    engine
        .call_workflow("budget", "req-e", "classeur", json!({"reference": "E-1"}))
        .await
        .unwrap();
    assert_eq!(engine.drive_event_runs().await.unwrap(), 0);
    assert_eq!(call_runs(engine, "classeur")[0].1, "queued");
    assert_eq!(engine.drive_call_runs().await.unwrap(), 1);
    assert_eq!(call_runs(engine, "classeur")[0].1, "succeeded");
}
