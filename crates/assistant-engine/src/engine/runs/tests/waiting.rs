//! Workflows that create a task in the `waiting` state with a structured `waiting_for` object.

use super::*;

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
