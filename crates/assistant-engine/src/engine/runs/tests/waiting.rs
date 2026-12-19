//! Workflows that create a task in the `waiting` state with a structured `waiting_for` object.

use super::*;

use super::ask::{approved, pending_card, run_state, step_cards};
use super::branch::{fresh, reopen, started};
use crate::engine::{Edit, TaskEdit};
use std::collections::BTreeMap;

const WAIT_CATEGORY: &str = "attentes";
const ROUTED_CLOSE_ID: &str = "route-wait";

/// The workflow that opens a wait from a note: the note's text is what it waits for.
fn note_open_workflow() -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": "open-wait", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60}, "outputs": {},
        "steps": [{"id": "opened", "task": {"create": {
            "assignee": "owner", "title": "event.payload.text", "category": WAIT_CATEGORY,
            "data": {}, "waiting_for": {"reference": "event.payload.text"}
        }}}]
    })
}

/// The workflow that closes the one wait a note's text names, with the revision it read.
fn note_close_workflow() -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": "close-wait", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60}, "outputs": {},
        "steps": [
            {"id": "found", "task": {"find": {
                "category": format!("'{WAIT_CATEGORY}'"),
                "waiting_for": {"reference": "event.payload.text"}
            }}},
            {"id": "closed", "task": {
                "update": "found.task_id", "state": "'done'",
                "revision": "found.revision", "result": "'réglée'"
            }}
        ]
    })
}

/// A fresh home with both note workflows approved, and its database path.
async fn note_home() -> (
    tempfile::TempDir,
    ControlledClock,
    Engine,
    std::path::PathBuf,
) {
    let (dir, clock, engine) = fresh();
    propose(&engine, &note_open_workflow(), true).await;
    propose(&engine, &note_close_workflow(), true).await;
    let path = dir.path().join("engine.db");
    (dir, clock, engine, path)
}

/// The routed closing workflow: the same lookup as the closing note, with the three routes and a
/// step after them.
fn routed_close_workflow() -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": ROUTED_CLOSE_ID, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"route": {"type": "string"}, "after": {"type": "boolean"}},
        "steps": [
            {"id": "match", "find_tasks": {
                "category": format!("'{WAIT_CATEGORY}'"),
                "waiting_for": {"reference": "event.payload.text"},
                "none": [{"id": "none_out", "output": {"route": "'none'"}}],
                "one": [
                    {"id": "closed", "task": {
                        "update": "match.task_id", "state": "'done'",
                        "revision": "match.revision", "result": "'réglée'"
                    }},
                    {"id": "one_out", "output": {"route": "'one'"}}
                ],
                "several": [{"id": "several_out", "output": {"route": "'several'"}}]
            }},
            {"id": "after", "output": {"after": "True"}}
        ]
    })
}

async fn routed_home() -> (
    tempfile::TempDir,
    ControlledClock,
    Engine,
    std::path::PathBuf,
) {
    let (dir, clock, engine, path) = note_home().await;
    propose(&engine, &routed_close_workflow(), true).await;
    (dir, clock, engine, path)
}

/// The routed workflow whose `several` block asks the owner instead of guessing.
fn routed_ask_workflow() -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": "route-ask", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"route": {"type": "string"}},
        "steps": [{"id": "match", "find_tasks": {
            "category": format!("'{WAIT_CATEGORY}'"),
            "waiting_for": {"reference": "event.payload.text"},
            "none": [{"id": "none_out", "output": {"route": "'none'"}}],
            "one": [{"id": "one_out", "output": {"route": "'one'"}}],
            "several": [{"id": "choose", "ask": {
                "context": "event.payload.text",
                "options": ["keep", "drop"],
                "on_answer": {
                    "keep": [{"id": "kept", "output": {"route": "'kept'"}}],
                    "drop": [{"id": "dropped", "output": {"route": "'dropped'"}}]
                },
                "on_refused": [{"id": "refused", "output": {"route": "'refused'"}}]
            }}]
        }}]
    })
}

async fn routed_ask_home() -> (tempfile::TempDir, ControlledClock, Engine) {
    let (dir, clock, engine) = fresh();
    propose(&engine, &note_open_workflow(), true).await;
    approved(&engine, &routed_ask_workflow()).await;
    (dir, clock, engine)
}

/// A routed find that writes which block it took and stops there.
fn resume_find_tasks_workflow(id: &str) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"route": {"type": "string"}},
        "steps": [{"id": "match", "find_tasks": {
            "category": format!("'{WAIT_CATEGORY}'"),
            "waiting_for": {"reference": "event.payload.text"},
            "none": [{"id": "none_out", "output": {"route": "'none'"}}],
            "one": [{"id": "one_out", "output": {"route": "'one'"}}],
            "several": [{"id": "several_out", "output": {"route": "'several'"}}]
        }}]
    })
}

/// A routed workflow whose blocks are all empty, with a step after it.
fn routed_empty_workflow() -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": "route-empty", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"after": {"type": "boolean"}},
        "steps": [
            {"id": "match", "find_tasks": {
                "category": format!("'{WAIT_CATEGORY}'"),
                "waiting_for": {"reference": "'absent'"},
                "none": [], "one": [], "several": []
            }},
            {"id": "after", "output": {"after": "True"}}
        ]
    })
}

async fn open_wait(engine: &Engine, reference: &str, text: &str) -> NoteRun {
    started(
        engine
            .run_owner_note("open-wait", reference, text, None)
            .await
            .unwrap(),
    )
}

async fn close_wait(engine: &Engine, reference: &str, text: &str) -> NoteSubmitted {
    engine
        .run_owner_note("close-wait", reference, text, None)
        .await
        .unwrap()
}

/// The waiting index rows of one task, in key order, as `key=value` joined by commas.
fn task_key_rows(engine: &Engine, task_id: &str) -> String {
    let sql: &'static str = Box::leak(
        format!(
            "SELECT coalesce(group_concat(pair, ','), '') FROM (SELECT key || '=' || value AS pair FROM waiting_task_key WHERE task_id='{task_id}' ORDER BY key)"
        )
        .into_boxed_str(),
    );
    engine.store.text_for_test(sql).unwrap_or_default()
}

fn close_runs(engine: &Engine) -> Vec<(String, String)> {
    engine
        .runs(&RunQuery {
            workflow: Some("close-wait".into()),
            ..RunQuery::default()
        })
        .unwrap()
        .items
        .into_iter()
        .map(|run| (run.id, run.state))
        .collect()
}

/// A create step whose `waiting_for` is the given JSON expression object.
fn waiting_workflow(title: &str, waiting_for: Value) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": "tache-par-facture", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "demo.invoice@1"}], "limits": {"allowance_s": 60}, "outputs": {},
        "steps": [{"id": "created", "task": {"create": {
            "assignee": "owner", "title": title, "category": "attentes", "data": {},
            "waiting_for": waiting_for
        }}}]
    })
}

fn wait_key_rows(engine: &Engine) -> String {
    engine
        .store
        .text_for_test(
            "SELECT coalesce(group_concat(pair, ','), '') FROM (SELECT key || '=' || value AS pair FROM waiting_task_key ORDER BY task_id, key)",
        )
        .unwrap_or_default()
}

// Given a workflow creating an owner task that waits on two named pairs evaluated from the event
// When the owner sends a sample invoice
// Then the task is waiting with the evaluated pairs stored, and the index holds one row per pair
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_create_step_with_waiting_for_creates_a_waiting_task_and_indexes_each_pair() {
    let home = demo_home(waiting_workflow(
        "event.payload.subject",
        json!({
            "reference": "event.payload.reference",
            "supplier": "event.payload.supplier"
        }),
    ))
    .await;
    let engine = &home.engine;
    engine
        .submit_demo_invoice(&invoice("F-2026-301", "EDF", 8200))
        .await
        .unwrap();
    assert_eq!(invoice_runs(engine)[0].1, "succeeded");
    let tasks = invoice_tasks(engine);
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].state, "waiting");
    let detail = engine.task(&tasks[0].id).unwrap().unwrap();
    assert_eq!(
        detail.waiting_for,
        Some(json!({"reference": "F-2026-301", "supplier": "EDF"}))
    );
    assert_eq!(wait_key_rows(engine), "reference=F-2026-301,supplier=EDF");
}

// Given a workflow whose waiting_for value is blank after trimming, or longer than 200 characters
// When the workflow runs
// Then the run fails at the create step under task_waiting_for_invalid and no task is created
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_invalid_waiting_for_value_fails_the_run_and_creates_nothing() {
    for value in ["'   '".to_owned(), format!("'{}'", "x".repeat(201))] {
        let home = demo_home(waiting_workflow(
            "event.payload.subject",
            json!({"reference": value}),
        ))
        .await;
        let engine = &home.engine;
        engine
            .submit_demo_invoice(&invoice("F-2026-302", "EDF", 8200))
            .await
            .unwrap();
        assert_eq!(invoice_runs(engine)[0].1, "failed");
        assert!(invoice_tasks(engine).is_empty());
        assert_eq!(wait_key_rows(engine), "");
        let detail = engine.run(&invoice_runs(engine)[0].0).unwrap().unwrap();
        assert_eq!(
            detail
                .path
                .iter()
                .map(|s| (s.node_id.as_str(), s.failure.as_deref()))
                .collect::<Vec<_>>(),
            [("created", Some("task_waiting_for_invalid"))]
        );
    }
}

// Given a workflow whose title and data are literals but whose waiting_for reads the event
// When the workflow runs
// Then the created task is shown as outside text
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_for_expression_reading_the_event_marks_the_task_outside_text() {
    let home = demo_home(waiting_workflow(
        "'Facture en attente'",
        json!({"reference": "event.payload.reference"}),
    ))
    .await;
    let engine = &home.engine;
    engine
        .submit_demo_invoice(&invoice("F-2026-303", "EDF", 8200))
        .await
        .unwrap();
    let tasks = invoice_tasks(engine);
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].state, "waiting");
    assert_eq!(tasks[0].provenance, Provenance::External);
}

// Given a workflow that creates a waiting task and then finds it by its structured wait
// When the owner sends a sample invoice
// Then the run succeeds and the find names the task it matched
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_find_step_matches_a_waiting_task_by_its_structured_wait() {
    let home = demo_home(steps_workflow(json!([
        {"id": "created", "task": {"create": {
            "assignee": "owner", "title": "event.payload.subject", "category": "attentes",
            "data": {}, "waiting_for": {"reference": "event.payload.reference"}
        }}},
        {"id": "found", "task": {"find": {
            "waiting_for": {"reference": "event.payload.reference"}
        }}}
    ])))
    .await;
    let engine = &home.engine;
    engine
        .submit_demo_invoice(&invoice("F-2026-401", "EDF", 8200))
        .await
        .unwrap();
    assert_eq!(invoice_runs(engine)[0].1, "succeeded");
    let tasks = invoice_tasks(engine);
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].state, "waiting");
    let result = engine
        .store
        .text_for_test("SELECT result FROM node_result WHERE node_id='found'")
        .unwrap();
    assert!(
        result.contains(&tasks[0].id),
        "the find names the matched task: {result}"
    );
}

// Given a waiting task and a find naming a pair value no task holds
// When the workflow runs
// Then it fails at the find step under task_not_found and no task changes
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_find_matching_nothing_fails_under_task_not_found() {
    let home = demo_home(steps_workflow(json!([
        {"id": "created", "task": {"create": {
            "assignee": "owner", "title": "event.payload.subject", "category": "attentes",
            "data": {}, "waiting_for": {"reference": "event.payload.reference"}
        }}},
        {"id": "found", "task": {"find": {
            "waiting_for": {"reference": "'F-absent'"}
        }}}
    ])))
    .await;
    let engine = &home.engine;
    engine
        .submit_demo_invoice(&invoice("F-2026-402", "EDF", 8200))
        .await
        .unwrap();
    assert_eq!(invoice_runs(engine)[0].1, "failed");
    let tasks = invoice_tasks(engine);
    assert_eq!(tasks.len(), 1);
    assert_eq!((tasks[0].state.as_str(), tasks[0].revision), ("waiting", 0));
    let detail = engine.run(&invoice_runs(engine)[0].0).unwrap().unwrap();
    assert_eq!(
        detail
            .path
            .iter()
            .map(|s| (s.node_id.as_str(), s.failure.as_deref()))
            .collect::<Vec<_>>(),
        [("created", None), ("found", Some("task_not_found"))]
    );
}

// Given two waiting tasks holding the same pair and a find naming it
// When the workflow runs
// Then it fails at the find step under task_ambiguous listing both candidates, and neither task
//   changes
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_find_matching_several_fails_and_lists_them() {
    let pair = json!({"reference": "event.payload.reference"});
    let home = demo_home(steps_workflow(json!([
        {"id": "first", "task": {"create": {
            "assignee": "owner", "title": "event.payload.subject", "category": "attentes",
            "data": {}, "waiting_for": pair.clone()
        }}},
        {"id": "second", "task": {"create": {
            "assignee": "owner", "title": "event.payload.subject", "category": "attentes",
            "data": {}, "waiting_for": pair.clone()
        }}},
        {"id": "found", "task": {"find": {"waiting_for": pair}}}
    ])))
    .await;
    let engine = &home.engine;
    engine
        .submit_demo_invoice(&invoice("F-2026-403", "EDF", 8200))
        .await
        .unwrap();
    assert_eq!(invoice_runs(engine)[0].1, "failed");
    let tasks = invoice_tasks(engine);
    assert_eq!(tasks.len(), 2);
    assert!(
        tasks
            .iter()
            .all(|task| task.state == "waiting" && task.revision == 0)
    );
    let result = engine
        .store
        .text_for_test("SELECT result FROM node_result WHERE node_id='found'")
        .unwrap();
    assert!(result.contains("task_ambiguous"), "{result}");
    for task in &tasks {
        assert!(
            result.contains(&task.id),
            "the candidates are listed: {result}"
        );
        let detail = engine.task(&task.id).unwrap().unwrap();
        assert_eq!(detail.result, None);
        assert_eq!(task_key_rows(engine, &task.id), "reference=F-2026-403");
    }
    let detail = engine.run(&invoice_runs(engine)[0].0).unwrap().unwrap();
    assert_eq!(
        detail
            .path
            .iter()
            .map(|s| (s.node_id.as_str(), s.failure.as_deref()))
            .collect::<Vec<_>>(),
        [
            ("first", None),
            ("second", None),
            ("found", Some("task_ambiguous"))
        ]
    );
}

// Given a find whose waiting_for value is blank after trimming or longer than 200 characters
// When the workflow runs
// Then it fails at the find step under task_waiting_for_invalid and no task changes
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_find_with_an_invalid_value_fails_and_changes_nothing() {
    for value in ["'   '".to_owned(), format!("'{}'", "x".repeat(201))] {
        let home = demo_home(steps_workflow(json!([
            {"id": "created", "task": {"create": {
                "assignee": "owner", "title": "event.payload.subject", "category": "attentes",
                "data": {}, "waiting_for": {"reference": "event.payload.reference"}
            }}},
            {"id": "found", "task": {"find": {
                "waiting_for": {"reference": value}
            }}}
        ])))
        .await;
        let engine = &home.engine;
        engine
            .submit_demo_invoice(&invoice("F-2026-404", "EDF", 8200))
            .await
            .unwrap();
        assert_eq!(invoice_runs(engine)[0].1, "failed");
        let tasks = invoice_tasks(engine);
        assert_eq!(tasks.len(), 1);
        assert_eq!((tasks[0].state.as_str(), tasks[0].revision), ("waiting", 0));
        assert_eq!(wait_key_rows(engine), "reference=F-2026-404");
        let detail = engine.run(&invoice_runs(engine)[0].0).unwrap().unwrap();
        assert_eq!(
            detail
                .path
                .iter()
                .map(|s| (s.node_id.as_str(), s.failure.as_deref()))
                .collect::<Vec<_>>(),
            [
                ("created", None),
                ("found", Some("task_waiting_for_invalid"))
            ]
        );
    }
}

// Given a workflow creating a todo task and finding it by category only
// When the workflow runs
// Then the find succeeds and names that task
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_category_only_find_is_unchanged() {
    let home = demo_home(steps_workflow(json!([
        create_step("created", "plain-cat"),
        {"id": "found", "task": {"find": {"category": "'plain-cat'"}}}
    ])))
    .await;
    let engine = &home.engine;
    engine
        .submit_demo_invoice(&invoice("F-2026-405", "EDF", 8200))
        .await
        .unwrap();
    assert_eq!(invoice_runs(engine)[0].1, "succeeded");
    let tasks = invoice_tasks(engine);
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].state, "todo");
    let result = engine
        .store
        .text_for_test("SELECT result FROM node_result WHERE node_id='found'")
        .unwrap();
    assert!(result.contains(&tasks[0].id), "{result}");
}

// Given two waits opened by notes and a closing note naming only the first task's text
// When the closing note runs
// Then the first task is done at revision 1 with its result and its index rows gone; the second
//   stays waiting at revision 0 with its result unset and its index row intact
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn closing_a_note_wait_closes_only_the_named_task_and_drops_its_index_rows() {
    let (_dir, _clock, engine, _path) = note_home().await;
    let opened_a = open_wait(&engine, "open-a", "Facture A").await;
    let opened_b = open_wait(&engine, "open-b", "Facture B").await;
    assert_eq!(opened_a.state.as_deref(), Some("succeeded"));
    assert_eq!(opened_b.state.as_deref(), Some("succeeded"));
    let [id_a] = <[_; 1]>::try_from(opened_a.task_ids).unwrap();
    let [id_b] = <[_; 1]>::try_from(opened_b.task_ids).unwrap();
    assert_eq!(task_key_rows(&engine, &id_a), "reference=Facture A");
    assert_eq!(task_key_rows(&engine, &id_b), "reference=Facture B");

    let closed = started(close_wait(&engine, "close-a", "Facture A").await);
    assert_eq!(closed.state.as_deref(), Some("succeeded"));
    let run = engine.run(&closed.run_id).unwrap().unwrap();
    assert_eq!(run.item.failure_cause, None);
    assert_eq!(
        run.path
            .iter()
            .map(|step| step.node_id.as_str())
            .collect::<Vec<_>>(),
        ["found", "closed"]
    );

    let task_a = engine.task(&id_a).unwrap().unwrap();
    assert_eq!(task_a.item.state, "done");
    assert_eq!(task_a.item.revision, 1);
    assert_eq!(task_a.result, Some(json!("réglée")));
    assert_eq!(task_key_rows(&engine, &id_a), "");

    let task_b = engine.task(&id_b).unwrap().unwrap();
    assert_eq!(task_b.item.state, "waiting");
    assert_eq!(task_b.item.revision, 0);
    assert_eq!(task_b.result, None);
    assert_eq!(task_key_rows(&engine, &id_b), "reference=Facture B");
}

// Given a waiting task opened before the engine stops
// When the engine starts again on the same database file and a closing note arrives
// Then the task is still waiting with its index row, and the closing note finds and closes it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_note_wait_survives_a_restart_and_is_closed_after_it() {
    let (_dir, clock, engine, path) = note_home().await;
    let opened = open_wait(&engine, "open-restart", "Facture R").await;
    assert_eq!(opened.state.as_deref(), Some("succeeded"));
    let [id] = <[_; 1]>::try_from(opened.task_ids).unwrap();
    engine.close();

    let engine = reopen(&path, &clock).await;
    let before = engine.task(&id).unwrap().unwrap();
    assert_eq!(before.item.state, "waiting");
    assert_eq!(before.item.revision, 0);
    assert_eq!(task_key_rows(&engine, &id), "reference=Facture R");

    let closed = started(close_wait(&engine, "close-restart", "Facture R").await);
    assert_eq!(closed.state.as_deref(), Some("succeeded"));
    let run = engine.run(&closed.run_id).unwrap().unwrap();
    assert_eq!(run.item.failure_cause, None);
    let task = engine.task(&id).unwrap().unwrap();
    assert_eq!(task.item.state, "done");
    assert_eq!(task.item.revision, 1);
    assert_eq!(task.result, Some(json!("réglée")));
    assert_eq!(task_key_rows(&engine, &id), "");
}

// Given a closing note delivered twice with the same workflow and reference
// When both deliveries are made
// Then admission deduplicates the second: one closing run exists and the task moved once
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_same_closing_note_delivered_twice_closes_once() {
    let (_dir, _clock, engine, _path) = note_home().await;
    let opened = open_wait(&engine, "open-dup", "Facture D").await;
    let [id] = <[_; 1]>::try_from(opened.task_ids).unwrap();
    let first = started(close_wait(&engine, "close-dup", "Facture D").await);
    assert_eq!(first.state.as_deref(), Some("succeeded"));
    let first_detail = engine.run(&first.run_id).unwrap().unwrap();
    assert_eq!(first_detail.item.failure_cause, None);
    assert_eq!(
        first_detail
            .path
            .iter()
            .map(|step| step.node_id.as_str())
            .collect::<Vec<_>>(),
        ["found", "closed"]
    );

    let NoteSubmitted::Duplicate(second) = close_wait(&engine, "close-dup", "Facture D").await
    else {
        panic!("the repeated closing note was admitted again");
    };
    assert_eq!(second.run_id, first.run_id);
    assert_eq!(second.state.as_deref(), Some("succeeded"));
    assert_eq!(
        close_runs(&engine),
        [(first.run_id.clone(), "succeeded".into())]
    );

    let task = engine.task(&id).unwrap().unwrap();
    assert_eq!(task.item.state, "done");
    assert_eq!(task.item.revision, 1);
    assert_eq!(task.result, Some(json!("réglée")));
    assert_eq!(task_key_rows(&engine, &id), "");
    assert_eq!(
        engine
            .store
            .text_for_test("SELECT CAST(COUNT(*) AS TEXT) FROM node_result WHERE node_id='closed'")
            .as_deref(),
        Some("1")
    );
}

// Given a wait already closed by one note
// When a second closing note with another reference but the same text arrives
// Then its run fails at the find step under task_not_found and the closed task is unchanged
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_closing_note_finds_nothing_and_leaves_the_closed_task_alone() {
    let (_dir, _clock, engine, _path) = note_home().await;
    let opened = open_wait(&engine, "open-second", "Facture E").await;
    let [id] = <[_; 1]>::try_from(opened.task_ids).unwrap();
    let first = started(close_wait(&engine, "close-first", "Facture E").await);
    assert_eq!(first.state.as_deref(), Some("succeeded"));

    let second = started(close_wait(&engine, "close-second", "Facture E").await);
    assert_ne!(second.run_id, first.run_id);
    assert_eq!(second.state.as_deref(), Some("failed"));
    let detail = engine.run(&second.run_id).unwrap().unwrap();
    assert_eq!(detail.item.failure_cause.as_deref(), Some("failure"));
    assert_eq!(
        detail
            .path
            .iter()
            .map(|step| (step.node_id.as_str(), step.failure.as_deref()))
            .collect::<Vec<_>>(),
        [("found", Some("task_not_found"))]
    );
    assert_eq!(close_runs(&engine).len(), 2);

    let task = engine.task(&id).unwrap().unwrap();
    assert_eq!(task.item.state, "done");
    assert_eq!(task.item.revision, 1);
    assert_eq!(task.result, Some(json!("réglée")));
    assert_eq!(task_key_rows(&engine, &id), "");
}

// Given a closing run paused after the find step and a concurrent change to the found task
// When the run resumes at its update step with the revision it read
// Then it fails under task_revision_changed and the task keeps the concurrent change
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stale_revision_between_find_and_update_is_refused() {
    let (_dir, clock, engine, path) = note_home().await;
    let opened = open_wait(&engine, "open-stale", "Facture S").await;
    let [id] = <[_; 1]>::try_from(opened.task_ids).unwrap();
    let bytes = crate::notes::event(
        "close-wait",
        "close-stale",
        "Facture S",
        None,
        "2026-12-09T09:00:00Z",
    )
    .unwrap();
    engine
        .store
        .admit_owner_note(
            ParsedEvent::parse(&bytes).unwrap(),
            "close-wait".into(),
            Arc::new(clock.clone()),
        )
        .await
        .unwrap();
    let task_id = id.clone();
    let race_path = path.clone();
    let race = move |_: &str, step: &str| {
        if step == "closed" {
            let sql = format!(
                "UPDATE task SET state='todo', revision=revision+1, title='Modifiée ailleurs' WHERE id='{task_id}'; DELETE FROM waiting_task_key WHERE task_id='{task_id}';"
            );
            crate::store::execute_beside_for_test(&race_path, &sql);
        }
        true
    };
    assert_eq!(engine.drain_stopping(&race).await.unwrap(), 1);
    let runs = close_runs(&engine);
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].1, "failed");
    let detail = engine.run(&runs[0].0).unwrap().unwrap();
    assert_eq!(detail.item.failure_cause.as_deref(), Some("failure"));
    assert_eq!(
        detail
            .path
            .iter()
            .map(|step| (step.node_id.as_str(), step.failure.as_deref()))
            .collect::<Vec<_>>(),
        [("found", None), ("closed", Some("task_revision_changed"))]
    );
    let task = engine.task(&id).unwrap().unwrap();
    assert_eq!(task.item.state, "todo");
    assert_eq!(task.item.revision, 1);
    assert_eq!(task.item.title, "Modifiée ailleurs");
    assert_eq!(task.result, None);
    assert_eq!(task_key_rows(&engine, &id), "");
}

// Given an opened wait and a routed closing workflow whose find matches it once
// When the closing note runs
// Then the `one` block updates the found task to done at revision 1, its index rows are gone,
//   and the run's path is the find, the one block's steps, then the step after
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_find_tasks_one_route_closes_the_matched_wait_and_joins_the_next_step() {
    let (_dir, _clock, engine, _path) = routed_home().await;
    let opened = open_wait(&engine, "open-routed-one", "Facture R1").await;
    let [id] = <[_; 1]>::try_from(opened.task_ids).unwrap();
    let run = started(
        engine
            .run_owner_note(ROUTED_CLOSE_ID, "close-routed-one", "Facture R1", None)
            .await
            .unwrap(),
    );
    assert_eq!(run.state.as_deref(), Some("succeeded"));
    let detail = engine.run(&run.run_id).unwrap().unwrap();
    assert_eq!(detail.item.failure_cause, None);
    assert_eq!(
        detail
            .path
            .iter()
            .map(|step| step.node_id.as_str())
            .collect::<Vec<_>>(),
        ["match", "closed", "one_out", "after"]
    );
    let output = |name: &str| {
        detail
            .outputs
            .iter()
            .find(|output| output.name == name)
            .unwrap()
            .value
            .clone()
    };
    assert_eq!(output("route"), json!("one"));
    assert_eq!(output("after"), json!(true));
    let result: Value = serde_json::from_str(
        &engine
            .store
            .text_for_test("SELECT result FROM node_result WHERE node_id='match'")
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        result,
        json!({"outcome": "one", "task_id": id, "revision": 0})
    );
    let task = engine.task(&id).unwrap().unwrap();
    assert_eq!(task.item.state, "done");
    assert_eq!(task.item.revision, 1);
    assert_eq!(task.result, Some(json!("réglée")));
    assert_eq!(task_key_rows(&engine, &id), "");
}

// Given no matching task and a routed find
// When the closing note runs
// Then its `none` block runs, succeeds, writes no task and joins the step after
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_find_tasks_none_route_runs_its_block_and_succeeds() {
    let (_dir, _clock, engine, _path) = routed_home().await;
    let run = started(
        engine
            .run_owner_note(
                ROUTED_CLOSE_ID,
                "close-routed-none",
                "Facture absente",
                None,
            )
            .await
            .unwrap(),
    );
    assert_eq!(run.state.as_deref(), Some("succeeded"));
    let detail = engine.run(&run.run_id).unwrap().unwrap();
    assert_eq!(detail.item.failure_cause, None);
    assert_eq!(
        detail
            .path
            .iter()
            .map(|step| step.node_id.as_str())
            .collect::<Vec<_>>(),
        ["match", "none_out", "after"]
    );
    let output = |name: &str| {
        detail
            .outputs
            .iter()
            .find(|output| output.name == name)
            .unwrap()
            .value
            .clone()
    };
    assert_eq!(output("route"), json!("none"));
    assert_eq!(output("after"), json!(true));
    let result: Value = serde_json::from_str(
        &engine
            .store
            .text_for_test("SELECT result FROM node_result WHERE node_id='match'")
            .unwrap(),
    )
    .unwrap();
    assert_eq!(result, json!({"outcome": "none"}));
    assert!(
        engine
            .tasks(&TaskQuery::default())
            .unwrap()
            .items
            .is_empty()
    );
    assert_eq!(wait_key_rows(&engine), "");
}

// Given two waiting tasks holding the same pair and a routed find naming it
// When the closing note runs
// Then its `several` block runs, succeeds, and neither task changes
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_find_tasks_several_route_runs_its_block_and_changes_no_task() {
    let (_dir, _clock, engine, _path) = routed_home().await;
    let first = open_wait(&engine, "open-routed-many-a", "Facture M").await;
    let second = open_wait(&engine, "open-routed-many-b", "Facture M").await;
    let [id_a] = <[_; 1]>::try_from(first.task_ids).unwrap();
    let [id_b] = <[_; 1]>::try_from(second.task_ids).unwrap();
    let run = started(
        engine
            .run_owner_note(ROUTED_CLOSE_ID, "close-routed-many", "Facture M", None)
            .await
            .unwrap(),
    );
    assert_eq!(run.state.as_deref(), Some("succeeded"));
    let detail = engine.run(&run.run_id).unwrap().unwrap();
    assert_eq!(detail.item.failure_cause, None);
    assert_eq!(
        detail
            .path
            .iter()
            .map(|step| step.node_id.as_str())
            .collect::<Vec<_>>(),
        ["match", "several_out", "after"]
    );
    let output = |name: &str| {
        detail
            .outputs
            .iter()
            .find(|output| output.name == name)
            .unwrap()
            .value
            .clone()
    };
    assert_eq!(output("route"), json!("several"));
    assert_eq!(output("after"), json!(true));
    assert_eq!(
        serde_json::from_str::<Value>(
            &engine
                .store
                .text_for_test("SELECT result FROM node_result WHERE node_id='match'")
                .unwrap()
        )
        .unwrap(),
        json!({"outcome": "several"})
    );
    for id in [&id_a, &id_b] {
        let task = engine.task(id).unwrap().unwrap();
        assert_eq!(
            (task.item.state.as_str(), task.item.revision),
            ("waiting", 0)
        );
        assert_eq!(task.result, None);
        assert_eq!(task_key_rows(&engine, id), "reference=Facture M");
    }
    assert_eq!(engine.tasks(&TaskQuery::default()).unwrap().items.len(), 2);
}

// Given two waiting tasks holding the same pair and a routed find whose `several` block asks
// When the note runs, the owner answers an option or refuses, and the engine drains
// Then the run waits behind one card, resumes into the chosen or refused branch, and no task
//   changes
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_find_tasks_several_route_can_ask_the_owner_and_resume() {
    for (option, branch, expected) in [
        ("keep", "kept", "kept"),
        ("drop", "dropped", "dropped"),
        ("refuse", "refused", "refused"),
    ] {
        let (_dir, _clock, engine) = routed_ask_home().await;
        let first = open_wait(&engine, &format!("open-routed-ask-{option}-a"), "Facture A").await;
        let second = open_wait(&engine, &format!("open-routed-ask-{option}-b"), "Facture A").await;
        let [id_a] = <[_; 1]>::try_from(first.task_ids).unwrap();
        let [id_b] = <[_; 1]>::try_from(second.task_ids).unwrap();
        let run = started(
            engine
                .run_owner_note(
                    "route-ask",
                    &format!("close-routed-ask-{option}"),
                    "Facture A",
                    None,
                )
                .await
                .unwrap(),
        );
        assert_eq!(run.state.as_deref(), Some("waiting"));
        let card = pending_card(&engine, &run.run_id).await;
        assert_eq!(card.options, ["keep", "drop"]);
        assert_eq!(
            card.subject,
            assistant_api::web::CardSubject::Step {
                run_id: run.run_id.clone(),
                node_id: "choose".into(),
                iteration: 0,
            }
        );
        engine
            .answer_card(&card.id, &card.binding, option, Surface::Web)
            .await
            .unwrap();
        assert_eq!(engine.drain_runs().await.unwrap(), 1);
        assert_eq!(step_cards(&engine), 1);
        assert_eq!(run_state(&engine, &run.run_id), "succeeded");
        let detail = engine.run(&run.run_id).unwrap().unwrap();
        assert_eq!(
            detail
                .path
                .iter()
                .map(|step| step.node_id.as_str())
                .collect::<Vec<_>>(),
            ["match", "choose", branch]
        );
        assert_eq!(detail.outputs[0].name, "route");
        assert_eq!(detail.outputs[0].value, json!(expected));
        for id in [&id_a, &id_b] {
            let task = engine.task(id).unwrap().unwrap();
            assert_eq!(
                (task.item.state.as_str(), task.item.revision),
                ("waiting", 0)
            );
            assert_eq!(task.result, None);
            assert_eq!(task_key_rows(&engine, id), "reference=Facture A");
        }
        assert_eq!(engine.tasks(&TaskQuery::default()).unwrap().items.len(), 2);
    }
}

// Given a run stopped after its `find_tasks` step committed and before its `one` block runs
// When the engine is reopened on the same database file and the run finishes
// Then its update still uses the task id and revision the find committed
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_find_tasks_result_survives_a_restart_before_the_one_block_runs() {
    let (_dir, clock, engine, path) = routed_home().await;
    let opened = open_wait(&engine, "open-routed-restart", "Facture R2").await;
    let [id] = <[_; 1]>::try_from(opened.task_ids).unwrap();
    let bytes = crate::notes::event(
        ROUTED_CLOSE_ID,
        "close-routed-restart",
        "Facture R2",
        None,
        "2026-12-09T09:00:00Z",
    )
    .unwrap();
    engine
        .store
        .admit_owner_note(
            ParsedEvent::parse(&bytes).unwrap(),
            ROUTED_CLOSE_ID.into(),
            Arc::new(clock.clone()),
        )
        .await
        .unwrap();
    let stop = |_: &str, node: &str| node != "closed";
    assert_eq!(engine.drain_stopping(&stop).await.unwrap(), 0);
    let runs = engine
        .runs(&RunQuery {
            workflow: Some(ROUTED_CLOSE_ID.into()),
            ..RunQuery::default()
        })
        .unwrap()
        .items;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].state, "running");
    let result: Value = serde_json::from_str(
        &engine
            .store
            .text_for_test("SELECT result FROM node_result WHERE node_id='match'")
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        result,
        json!({"outcome": "one", "task_id": id, "revision": 0})
    );
    let before = engine.task(&id).unwrap().unwrap();
    assert_eq!(
        (before.item.state.as_str(), before.item.revision),
        ("waiting", 0)
    );
    engine.close();
    clock.advance(Duration::from_secs(90));

    let engine = reopen(&path, &clock).await;
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    let detail = engine.run(&runs[0].id).unwrap().unwrap();
    assert_eq!(detail.item.state, "succeeded");
    assert_eq!(
        detail
            .path
            .iter()
            .map(|step| step.node_id.as_str())
            .collect::<Vec<_>>(),
        ["match", "closed", "one_out", "after"]
    );
    let task = engine.task(&id).unwrap().unwrap();
    assert_eq!(task.item.state, "done");
    assert_eq!(task.item.revision, 1);
    assert_eq!(task.result, Some(json!("réglée")));
    assert_eq!(task_key_rows(&engine, &id), "");
}

// Given a routed find whose waiting_for value is blank after trimming
// When the run reaches the find
// Then it fails under task_waiting_for_invalid and no task is written
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_find_tasks_invalid_waiting_value_fails_under_its_code() {
    let (_dir, _clock, engine) = fresh();
    let workflow = json!({
        "lang": 1, "kind": "workflow", "id": "route-invalid", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"after": {"type": "boolean"}},
        "steps": [
            {"id": "match", "find_tasks": {
                "category": format!("'{WAIT_CATEGORY}'"),
                "waiting_for": {"reference": "'   '"},
                "none": [], "one": [], "several": []
            }},
            {"id": "after", "output": {"after": "True"}}
        ]
    });
    propose(&engine, &workflow, true).await;
    let run = started(
        engine
            .run_owner_note("route-invalid", "close-routed-invalid", "Facture I", None)
            .await
            .unwrap(),
    );
    assert_eq!(run.state.as_deref(), Some("failed"));
    let detail = engine.run(&run.run_id).unwrap().unwrap();
    assert_eq!(detail.item.failure_cause.as_deref(), Some("failure"));
    assert_eq!(
        detail
            .path
            .iter()
            .map(|step| (step.node_id.as_str(), step.failure.as_deref()))
            .collect::<Vec<_>>(),
        [("match", Some("task_waiting_for_invalid"))]
    );
    assert!(
        engine
            .tasks(&TaskQuery::default())
            .unwrap()
            .items
            .is_empty()
    );
}

// Given a routed find whose `none` block is empty and one step after it
// When the find matches no task
// Then the run goes straight to the step after and succeeds
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_find_tasks_empty_block_goes_to_the_step_after() {
    let (_dir, _clock, engine) = fresh();
    propose(&engine, &routed_empty_workflow(), true).await;
    let run = started(
        engine
            .run_owner_note("route-empty", "close-routed-empty", "Facture V", None)
            .await
            .unwrap(),
    );
    assert_eq!(run.state.as_deref(), Some("succeeded"));
    let detail = engine.run(&run.run_id).unwrap().unwrap();
    assert_eq!(
        detail
            .path
            .iter()
            .map(|step| step.node_id.as_str())
            .collect::<Vec<_>>(),
        ["match", "after"]
    );
    assert_eq!(detail.outputs.len(), 1);
    assert_eq!(detail.outputs[0].name, "after");
    assert_eq!(detail.outputs[0].value, json!(true));
    assert_eq!(
        serde_json::from_str::<Value>(
            &engine
                .store
                .text_for_test("SELECT result FROM node_result WHERE node_id='match'")
                .unwrap()
        )
        .unwrap(),
        json!({"outcome": "none"})
    );
    assert!(
        engine
            .tasks(&TaskQuery::default())
            .unwrap()
            .items
            .is_empty()
    );
}

// Given a workflow-created waiting task
// When the task list is read while it waits and again after it is closed
// Then the waiting item lists its structured pairs and no wait reason, and the done item lists
//   neither
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_task_lists_its_structured_pairs_and_loses_them_once_closed() {
    let (_dir, _clock, engine, _path) = note_home().await;
    let opened = open_wait(&engine, "open-view", "Facture V").await;
    let [id] = <[_; 1]>::try_from(opened.task_ids).unwrap();
    let waiting = engine
        .tasks(&TaskQuery::default())
        .unwrap()
        .items
        .into_iter()
        .find(|task| task.id == id)
        .unwrap();
    assert_eq!(waiting.state, "waiting");
    assert_eq!(
        waiting.waiting_pairs,
        Some(BTreeMap::from([(
            "reference".to_owned(),
            "Facture V".to_owned()
        )]))
    );
    assert_eq!(waiting.wait_reason, None);

    let closed = started(close_wait(&engine, "close-view", "Facture V").await);
    assert_eq!(closed.state.as_deref(), Some("succeeded"));
    let done = engine
        .tasks(&TaskQuery::default())
        .unwrap()
        .items
        .into_iter()
        .find(|task| task.id == id)
        .unwrap();
    assert_eq!(done.state, "done");
    assert_eq!(done.waiting_pairs, None);
    assert_eq!(done.wait_reason, None);
}

// Given a wait opened by a workflow
// When the owner moves it to done and a closing workflow later runs for the same pair
// Then the closing run finds nothing and the task stays done
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_closed_by_the_owner_is_not_found_by_a_closing_run() {
    let (_dir, _clock, engine, _path) = note_home().await;
    let opened = open_wait(&engine, "open-owner-closed", "Facture O").await;
    let [id] = <[_; 1]>::try_from(opened.task_ids).unwrap();
    assert_eq!(task_key_rows(&engine, &id), "reference=Facture O");
    let Edit::Edited(closed) = engine
        .edit_task_as_owner(
            &id,
            0,
            TaskEdit {
                state: Some("done".into()),
                ..TaskEdit::default()
            },
            morning(),
        )
        .await
        .unwrap()
    else {
        panic!("the owner could not close the wait");
    };
    assert_eq!(closed.item.state, "done");
    assert_eq!(closed.item.revision, 1);
    assert_eq!(closed.item.waiting_pairs, None);
    assert_eq!(closed.item.wait_reason, None);
    assert_eq!(task_key_rows(&engine, &id), "");

    let run = started(close_wait(&engine, "close-owner-closed", "Facture O").await);
    assert_eq!(run.state.as_deref(), Some("failed"));
    let detail = engine.run(&run.run_id).unwrap().unwrap();
    assert_eq!(
        detail
            .path
            .iter()
            .map(|step| (step.node_id.as_str(), step.failure.as_deref()))
            .collect::<Vec<_>>(),
        [("found", Some("task_not_found"))]
    );
    let task = engine.task(&id).unwrap().unwrap();
    assert_eq!(task.item.state, "done");
    assert_eq!(task.item.revision, 1);
    assert_eq!(task.result, None);
    assert_eq!(task.item.waiting_pairs, None);
    assert_eq!(task_key_rows(&engine, &id), "");
}

// The workflow-tasks skill documents these two definitions under "Open a wait in one run, close
// it in another"; the JSON here and the two blocks in
// crates/assistant/assets/skills/workflow-tasks/SKILL.md must be changed together.
// When the opening note creates the wait and the closing note repeats its reference
// Then both runs succeed and the waiting task ends done.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_documented_open_and_close_wait_workflows_close_the_wait() {
    const OPEN: &str = r#"{
  "lang": 1, "kind": "workflow", "id": "ouvre-attente", "persona": "coordinator",
  "mode": "parallel", "sensitivity": "private", "inputs": [],
  "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60}, "outputs": {},
  "steps": [{"id": "wait", "task": {"create": {
    "assignee": "owner", "title": "event.payload.text", "category": "attentes",
    "data": {"reference": "event.payload.reference"},
    "waiting_for": {"reference": "event.payload.reference"}
  }}}]
}"#;
    const CLOSE: &str = r#"{
  "lang": 1, "kind": "workflow", "id": "cloture-attente", "persona": "coordinator",
  "mode": "parallel", "sensitivity": "private", "inputs": [],
  "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
  "outputs": {"resultat": {"type": "string"}},
  "steps": [{"id": "match", "find_tasks": {
    "category": "'attentes'", "waiting_for": {"reference": "event.payload.reference"},
    "none": [{"id": "none_out", "output": {"resultat": "'aucune tâche en attente'"}}],
    "one": [
      {"id": "close", "task": {"update": "match.task_id", "state": "'done'", "revision": "match.revision", "result": "'réglée'"}},
      {"id": "one_out", "output": {"resultat": "'tâche close'"}}
    ],
    "several": [{"id": "choose", "ask": {
      "context": "event.payload.reference", "options": ["attendre", "ignorer"],
      "on_answer": {
        "attendre": [{"id": "kept", "output": {"resultat": "'plusieurs tâches : attente conservée'"}}],
        "ignorer": [{"id": "ignored", "output": {"resultat": "'plusieurs tâches : ignoré'"}}]
      },
      "on_refused": [{"id": "refused", "output": {"resultat": "'plusieurs tâches : refusé'"}}]
    }}]
  }}]
}"#;
    let (_dir, _clock, engine) = fresh();
    for definition in [OPEN, CLOSE] {
        let value: Value = serde_json::from_str(definition).unwrap();
        propose(&engine, &value, true).await;
    }
    let opened = started(
        engine
            .run_owner_note("ouvre-attente", "F-2026-118", "Facture EDF", None)
            .await
            .unwrap(),
    );
    assert_eq!(opened.state.as_deref(), Some("succeeded"));
    let [id] = <[_; 1]>::try_from(opened.task_ids).unwrap();
    let waiting = engine.task(&id).unwrap().unwrap();
    assert_eq!(waiting.item.state, "waiting");
    let closed = started(
        engine
            .run_owner_note("cloture-attente", "F-2026-118", "Reçu reçu", None)
            .await
            .unwrap(),
    );
    assert_eq!(closed.state.as_deref(), Some("succeeded"));
    let task = engine.task(&id).unwrap().unwrap();
    assert_eq!(task.item.state, "done");
    assert_eq!(task.item.revision, 1);
    assert_eq!(task.result, Some(json!("réglée")));
}

// Given a routed find that is the last step of an if's then arm with an empty chosen block
// When the workflow runs
// Then it continues at the step after the enclosing if and succeeds
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_find_tasks_last_in_an_arm_continues_after_the_enclosing_if() {
    let (_dir, _clock, engine) = fresh();
    let workflow = json!({
        "lang": 1, "kind": "workflow", "id": "find-last-in-arm", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"after": {"type": "boolean"}},
        "steps": [
            {"id": "gate", "if": "True", "then": [
                {"id": "match", "find_tasks": {
                    "category": format!("'{WAIT_CATEGORY}'"),
                    "waiting_for": {"reference": "'absent'"},
                    "none": [], "one": [], "several": []
                }}
            ], "else": []},
            {"id": "after", "output": {"after": "True"}}
        ]
    });
    propose(&engine, &workflow, true).await;
    let run = started(
        engine
            .run_owner_note("find-last-in-arm", "last-arm", "note", None)
            .await
            .unwrap(),
    );
    assert_eq!(run.state.as_deref(), Some("succeeded"));
    let detail = engine.run(&run.run_id).unwrap().unwrap();
    assert_eq!(
        detail
            .path
            .iter()
            .map(|step| step.node_id.as_str())
            .collect::<Vec<_>>(),
        ["gate", "match", "after"]
    );
    assert_eq!(detail.outputs.len(), 1);
    assert_eq!(detail.outputs[0].name, "after");
    assert_eq!(detail.outputs[0].value, json!(true));
    assert!(
        engine
            .tasks(&TaskQuery::default())
            .unwrap()
            .items
            .is_empty()
    );
}

// Given a run stopped right after its routed find committed none and a matching waiting task
//   then appears
// When the engine reopens on the same file and drains
// Then the run resumes into the none block and succeeds
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_committed_find_tasks_none_resumes_into_none_after_the_board_changes() {
    let (_dir, clock, engine, path) = note_home().await;
    propose(
        &engine,
        &resume_find_tasks_workflow("route-resume-none"),
        true,
    )
    .await;
    engine.install_owner_note().await.unwrap();
    let bytes = crate::notes::event(
        "route-resume-none",
        "resume-none",
        "Facture R",
        None,
        "2026-12-09T09:00:00Z",
    )
    .unwrap();
    engine
        .store
        .admit_owner_note(
            ParsedEvent::parse(&bytes).unwrap(),
            "route-resume-none".into(),
            Arc::new(clock.clone()),
        )
        .await
        .unwrap();
    let stop = |_: &str, node: &str| node != "none_out";
    assert_eq!(engine.drain_stopping(&stop).await.unwrap(), 0);
    let runs = engine
        .runs(&RunQuery {
            workflow: Some("route-resume-none".into()),
            ..RunQuery::default()
        })
        .unwrap()
        .items;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].state, "running");
    let result: Value = serde_json::from_str(
        &engine
            .store
            .text_for_test("SELECT result FROM node_result WHERE node_id='match'")
            .unwrap(),
    )
    .unwrap();
    assert_eq!(result, json!({"outcome": "none"}));

    let opened = open_wait(&engine, "open-resume-none", "Facture R").await;
    assert_eq!(opened.state.as_deref(), Some("succeeded"));
    let [task_id] = <[_; 1]>::try_from(opened.task_ids).unwrap();
    engine.close();
    clock.advance(Duration::from_secs(90));
    let engine = reopen(&path, &clock).await;
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    let detail = engine.run(&runs[0].id).unwrap().unwrap();
    assert_eq!(detail.item.state, "succeeded");
    assert_eq!(
        detail
            .path
            .iter()
            .map(|step| step.node_id.as_str())
            .collect::<Vec<_>>(),
        ["match", "none_out"]
    );
    let output = |name: &str| {
        detail
            .outputs
            .iter()
            .find(|output| output.name == name)
            .unwrap()
            .value
            .clone()
    };
    assert_eq!(output("route"), json!("none"));
    let task = engine.task(&task_id).unwrap().unwrap();
    assert_eq!(task.item.state, "waiting");
    assert_eq!(
        task.item.waiting_pairs,
        Some(BTreeMap::from([(
            "reference".to_owned(),
            "Facture R".to_owned()
        )]))
    );
}

// Given a run stopped right after its routed find committed several and one of the two waiting
//   tasks is then closed by the owner
// When the engine reopens on the same file and drains
// Then the run resumes into the several block and succeeds
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_committed_find_tasks_several_resumes_into_several_after_a_wait_closes() {
    let (_dir, clock, engine, path) = note_home().await;
    propose(
        &engine,
        &resume_find_tasks_workflow("route-resume-several"),
        true,
    )
    .await;
    let first = open_wait(&engine, "open-resume-sev-a", "Facture S").await;
    let second = open_wait(&engine, "open-resume-sev-b", "Facture S").await;
    let [id_a] = <[_; 1]>::try_from(first.task_ids).unwrap();
    let [id_b] = <[_; 1]>::try_from(second.task_ids).unwrap();
    engine.install_owner_note().await.unwrap();
    let bytes = crate::notes::event(
        "route-resume-several",
        "resume-several",
        "Facture S",
        None,
        "2026-12-09T09:00:00Z",
    )
    .unwrap();
    engine
        .store
        .admit_owner_note(
            ParsedEvent::parse(&bytes).unwrap(),
            "route-resume-several".into(),
            Arc::new(clock.clone()),
        )
        .await
        .unwrap();
    let stop = |_: &str, node: &str| node != "several_out";
    assert_eq!(engine.drain_stopping(&stop).await.unwrap(), 0);
    let runs = engine
        .runs(&RunQuery {
            workflow: Some("route-resume-several".into()),
            ..RunQuery::default()
        })
        .unwrap()
        .items;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].state, "running");
    let result: Value = serde_json::from_str(
        &engine
            .store
            .text_for_test("SELECT result FROM node_result WHERE node_id='match'")
            .unwrap(),
    )
    .unwrap();
    assert_eq!(result, json!({"outcome": "several"}));

    let Edit::Edited(closed) = engine
        .edit_task_as_owner(
            &id_a,
            0,
            TaskEdit {
                state: Some("done".into()),
                ..TaskEdit::default()
            },
            morning(),
        )
        .await
        .unwrap()
    else {
        panic!("the owner could not close one of the waits");
    };
    assert_eq!(closed.item.state, "done");
    assert_eq!(closed.item.revision, 1);
    engine.close();
    clock.advance(Duration::from_secs(90));
    let engine = reopen(&path, &clock).await;
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    let detail = engine.run(&runs[0].id).unwrap().unwrap();
    assert_eq!(detail.item.state, "succeeded");
    assert_eq!(
        detail
            .path
            .iter()
            .map(|step| step.node_id.as_str())
            .collect::<Vec<_>>(),
        ["match", "several_out"]
    );
    let output = |name: &str| {
        detail
            .outputs
            .iter()
            .find(|output| output.name == name)
            .unwrap()
            .value
            .clone()
    };
    assert_eq!(output("route"), json!("several"));
    let kept = engine.task(&id_b).unwrap().unwrap();
    assert_eq!(kept.item.state, "waiting");
    assert_eq!(kept.item.revision, 0);
    assert_eq!(
        kept.item.waiting_pairs,
        Some(BTreeMap::from([(
            "reference".to_owned(),
            "Facture S".to_owned()
        )]))
    );
    let closed = engine.task(&id_a).unwrap().unwrap();
    assert_eq!(closed.item.state, "done");
    assert_eq!(closed.item.revision, 1);
    assert_eq!(closed.item.waiting_pairs, None);
}

// Given a workflow creating a task with no waiting_for
// When the workflow runs
// Then the task stays in todo, stores no waiting_for, has no index row, and the step result is
//   the task id and revision it always returned
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_create_step_without_waiting_for_is_unchanged() {
    let home = demo_home(steps_workflow(json!([create_step(
        "created",
        "simple-cat"
    )])))
    .await;
    let engine = &home.engine;
    engine
        .submit_demo_invoice(&invoice("F-2026-304", "EDF", 8200))
        .await
        .unwrap();
    assert_eq!(invoice_runs(engine)[0].1, "succeeded");
    let tasks = invoice_tasks(engine);
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].state, "todo");
    let detail = engine.task(&tasks[0].id).unwrap().unwrap();
    assert_eq!(detail.waiting_for, None);
    assert_eq!(wait_key_rows(engine), "");
    let result = engine
        .store
        .text_for_test("SELECT result FROM node_result WHERE node_id='created'")
        .unwrap();
    assert!(
        result.contains(&tasks[0].id) && result.contains("\"revision\":0"),
        "{result}"
    );
}
