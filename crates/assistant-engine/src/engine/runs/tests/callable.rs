//! Real call admission of callable workflows: authenticated caller scoping, typed arguments,
//! request deduplication and declared outputs.

use std::collections::BTreeMap;

use super::*;
use crate::{WorkflowCall, WorkflowCallState};
use assistant_api::web::{RunQuery, TaskQuery};

fn callable_definition(id: &str, allow: &[&str], pin: &[&str]) -> Value {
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
    assert_eq!(refused, WorkflowCall::Refused("unauthorized".into()));
    let invalid = engine
        .call_workflow("budget", "req-3", "classeur", json!({}))
        .await
        .unwrap();
    assert!(
        matches!(&invalid, WorkflowCall::Refused(message) if message.starts_with("invalid_input")),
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
        matches!(&extra, WorkflowCall::Refused(message) if message.starts_with("invalid_input")),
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
        WorkflowCall::Refused("unauthorized".into())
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
        WorkflowCall::Refused("unauthorized".into())
    );
    engine
        .store
        .execute_batch_for_test(
            "INSERT INTO workflow_pause_control(workflow_id,paused) VALUES ('classeur',1);".into(),
        )
        .await;
    assert_eq!(
        call("coordinator", "r3", "classeur").await,
        WorkflowCall::Refused("workflow_paused".into())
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
        WorkflowCall::Refused("persona_paused".into())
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
        WorkflowCall::Refused("workflow_not_enabled".into())
    );
    engine
        .store
        .execute_batch_for_test("UPDATE workflow SET state='enabled' WHERE id='classeur';".into())
        .await;
    assert_eq!(
        call("coordinator", "r6", "matin").await,
        WorkflowCall::Refused("not_callable".into())
    );
    assert_eq!(
        call("coordinator", "r7", "ghost").await,
        WorkflowCall::Refused("unknown_workflow".into())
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
        WorkflowCall::Refused("runs_per_day_reached".into())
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
        matches!(&nested, WorkflowCall::Refused(message) if message.starts_with("invalid_input")),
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
        WorkflowCall::Refused("unauthorized".into())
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
