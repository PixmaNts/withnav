//! Workflows that branch on an `if` step, run through the owner's notes.

use super::*;

/// A workflow `id` on the owner's notes: both arms write the declared bool `matched`; only the
/// true arm first creates an owner task; after the join, one common step writes `reference`.
fn triage_workflow(id: &str, condition: &str) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"matched": {"type": "boolean"}, "reference": {"type": "string"}},
        "steps": [
            {"id": "triage", "if": condition,
             "then": [
                {"id": "urgent_task", "task": {"create": {
                    "assignee": "owner", "title": "event.payload.text", "category": "notes",
                    "data": {"reference": "event.payload.reference"}}}},
                {"id": "mark_matched", "output": {"matched": "True"}}
             ],
             "else": [{"id": "mark_unmatched", "output": {"matched": "False"}}]},
            {"id": "record", "output": {"reference": "event.payload.reference"}}
        ]
    })
}

const URGENT: &str = "'urgent' in event.payload.text.lower()";

pub(super) fn fresh() -> (tempfile::TempDir, ControlledClock, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine = open(&dir.path().join("engine.db"), &clock);
    (dir, clock, engine)
}

pub(super) fn started(submitted: NoteSubmitted) -> NoteRun {
    match submitted {
        NoteSubmitted::Started(run) => run,
        other => panic!("not started: {other:?}"),
    }
}

// Given an owner in Tokyo, where it is 18:00 when it is 10:00 in Paris
// When a condition reads the hour
// Then it reads the owner's clock, not Paris's
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_condition_reads_the_time_in_the_owners_zone() {
    let (_dir, _clock, engine) = fresh();
    engine.set_owner_zone("Asia/Tokyo").await.unwrap();
    propose(
        &engine,
        &triage_workflow("evening", "dates.hour(now) == 18"),
        true,
    )
    .await;
    let run = started(
        engine
            .run_owner_note("evening", "ref", "note", None)
            .await
            .unwrap(),
    );
    let (path, _) = route(&engine, &run.run_id);
    assert_eq!(path, ["triage", "urgent_task", "mark_matched", "record"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn is_set_step_result_and_is_set_function_coexist() {
    let (_dir, _clock, engine) = fresh();
    let flow = json!({
        "lang": 1, "kind": "workflow", "id": "legacy-is-set", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"task_id": {"type":"string"}, "present": {"type":"boolean"}},
        "steps": [
            {"id":"is_set", "task":{"create":{"assignee":"owner", "title":"event.payload.text", "category":"notes", "data":{}}}},
            {"id":"record", "output":{"task_id":"is_set.task_id", "present":"is_set(event.payload.items)"}}
        ]
    });
    propose(&engine, &flow, true).await;
    let run = started(
        engine
            .run_owner_note("legacy-is-set", "ref", "note", Some(vec!["x".into()]))
            .await
            .unwrap(),
    );
    assert_eq!(run.state.as_deref(), Some("succeeded"));
    let (_, outputs) = route(&engine, &run.run_id);
    assert!(outputs.contains(&(
        "task_id".into(),
        json!(format!("run:{}:is_set:0", run.run_id))
    )));
    assert!(outputs.contains(&("present".into(), json!(true))));
}

/// The run's committed path and its outputs, by name.
pub(super) fn route(engine: &Engine, run_id: &str) -> (Vec<String>, Vec<(String, Value)>) {
    let detail = engine.run(run_id).unwrap().unwrap();
    (
        detail.path.into_iter().map(|s| s.node_id).collect(),
        detail
            .outputs
            .into_iter()
            .map(|o| (o.name, o.value))
            .collect(),
    )
}

fn owner_tasks(engine: &Engine) -> Vec<TaskItem> {
    engine.tasks(&TaskQuery::default()).unwrap().items
}

// Given an approved workflow that branches on whether a note says « urgent »
// When an urgent note and a routine note are sent
// Then the urgent one runs the `then` arm alone: one owner task, then matched = true; the routine
//   one runs the `else` arm alone: no task and matched = false; both go on after the join and
//   write the note's reference once; each run's path shows the branch it took and the question sentence names both arms
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_note_runs_exactly_the_branch_its_condition_selects() {
    let (_dir, _clock, engine) = fresh();
    let Proposal::Proposed { proposal, .. } = engine
        .propose_workflow(serde_json::to_vec(&triage_workflow("tri", URGENT)).unwrap())
        .await
        .unwrap()
    else {
        panic!("the branching workflow is refused");
    };
    let sentence = &engine
        .proposed_definition(&proposal)
        .unwrap()
        .unwrap()
        .change
        .sentence;
    assert!(
        sentence.contains("si ") && sentence.contains("sinon"),
        "{sentence}"
    );
    engine
        .accept_definition(&proposal, Vec::new())
        .await
        .unwrap()
        .unwrap();

    let urgent = started(
        engine
            .run_owner_note("tri", "N-1", "URGENT : fuite d'eau", None)
            .await
            .unwrap(),
    );
    assert_eq!(urgent.state.as_deref(), Some("succeeded"));
    assert_eq!(urgent.task_ids.len(), 1);
    let (path, outputs) = route(&engine, &urgent.run_id);
    assert_eq!(path, ["triage", "urgent_task", "mark_matched", "record"]);
    assert_eq!(
        outputs,
        [
            ("matched".to_owned(), json!(true)),
            ("reference".to_owned(), json!("N-1"))
        ]
    );
    let task = engine.task(&urgent.task_ids[0]).unwrap().unwrap();
    assert_eq!(task.item.title, "URGENT : fuite d'eau");
    assert_eq!(task.data, Some(json!({"reference": "N-1"})));

    let routine = started(
        engine
            .run_owner_note("tri", "N-2", "Acheter du pain", None)
            .await
            .unwrap(),
    );
    assert_eq!(routine.state.as_deref(), Some("succeeded"));
    assert!(routine.task_ids.is_empty());
    let (path, outputs) = route(&engine, &routine.run_id);
    assert_eq!(path, ["triage", "mark_unmatched", "record"]);
    assert_eq!(
        outputs,
        [
            ("matched".to_owned(), json!(false)),
            ("reference".to_owned(), json!("N-2"))
        ]
    );
    assert_eq!(
        owner_tasks(&engine).len(),
        1,
        "the else arm creates nothing"
    );
}

// Given an approved workflow whose condition is valid but divides by zero for a one-character
//   reference
// When such a note is sent, then a note with a longer reference
// Then the first run fails at the `if` step: nothing of either arm ran, no task, no output, and
//   nothing after the branch; the second runs normally
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_condition_that_fails_at_run_time_fails_the_run_instead_of_reading_false() {
    let (_dir, _clock, engine) = fresh();
    let condition = "1 // (len(event.payload.reference) - 1) >= 0";
    propose(&engine, &triage_workflow("tri", condition), true).await;
    let failed = started(
        engine
            .run_owner_note("tri", "R", "urgent ou pas", None)
            .await
            .unwrap(),
    );
    assert_eq!(failed.state.as_deref(), Some("failed"));
    let detail = engine.run(&failed.run_id).unwrap().unwrap();
    assert_eq!(detail.item.failure_cause.as_deref(), Some("failure"));
    assert!(detail.path.is_empty(), "{:?}", detail.path);
    assert!(detail.outputs.is_empty());
    assert!(owner_tasks(&engine).is_empty());

    let fine = started(
        engine
            .run_owner_note("tri", "R-2", "urgent ou pas", None)
            .await
            .unwrap(),
    );
    assert_eq!(fine.state.as_deref(), Some("succeeded"));
    assert_eq!(route(&engine, &fine.run_id).0.len(), 4);
}

/// Admit an owner's note for `workflow` without driving its run.
async fn admit(engine: &Engine, clock: &ControlledClock, workflow: &str, reference: &str) {
    engine.install_owner_note().await.unwrap();
    let bytes = crate::notes::event(
        workflow,
        reference,
        "Urgent : rappeler",
        None,
        "2026-12-09T09:00:00Z",
    )
    .unwrap();
    let event = ParsedEvent::parse(&bytes).unwrap();
    engine
        .store
        .admit_owner_note(event, workflow.to_owned(), Arc::new(clock.clone()))
        .await
        .unwrap();
}

/// Reopen the engine at `path` once the previous one has released it.
pub(super) async fn reopen(path: &Path, clock: &ControlledClock) -> Engine {
    let mut reopened = Engine::open_with_clock(path, Arc::new(clock.clone()));
    for _ in 0..100 {
        if !matches!(reopened, Err(EngineError::InUse(_))) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        reopened = Engine::open_with_clock(path, Arc::new(clock.clone()));
    }
    let engine = reopened.unwrap();
    engine.set_personas(["bosco", "budget", "ops", "shopper"]);
    engine
}

// Given an approved branching workflow and an urgent note admitted, and a process that stops
//   just before `stop_at`: the first step of the `then` arm (the branch is committed), or the
//   step after the arm's task (the task is committed too, the arm is not finished)
// When the engine is closed, reopened after the claim's lease expired, and drains again
// Then the same run resumes inside the committed arm at that step: the condition is not
//   evaluated again, the task exists once, the path goes through the join exactly once and holds
//   no step of the other arm, and the run succeeds with both outputs
async fn a_run_stopped_in_a_branch_resumes_there(stop_at: &'static str, committed: &[&str]) {
    let (dir, clock, engine) = fresh();
    propose(&engine, &triage_workflow("tri", URGENT), true).await;
    admit(&engine, &clock, "tri", "C-1").await;
    let stop = move |_: &str, step: &str| step != stop_at;
    assert_eq!(engine.drain_stopping(&stop).await.unwrap(), 0);
    let [run] = <[_; 1]>::try_from(engine.runs(&RunQuery::default()).unwrap().items).unwrap();
    assert_eq!(run.state, "running");
    let (path, outputs) = route(&engine, &run.id);
    assert_eq!(path, committed, "the process stopped after these");
    assert!(outputs.is_empty());
    let tasks = owner_tasks(&engine).len();
    assert_eq!(tasks, usize::from(committed.contains(&"urgent_task")));
    engine.close();

    clock.advance(Duration::from_secs(90));
    let engine = reopen(&dir.path().join("engine.db"), &clock).await;
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    let (path, outputs) = route(&engine, &run.id);
    assert_eq!(path, ["triage", "urgent_task", "mark_matched", "record"]);
    assert_eq!(
        outputs,
        [
            ("matched".to_owned(), json!(true)),
            ("reference".to_owned(), json!("C-1"))
        ]
    );
    assert_eq!(
        engine.run(&run.id).unwrap().unwrap().item.state,
        "succeeded"
    );
    let [task] = <[_; 1]>::try_from(owner_tasks(&engine)).unwrap();
    assert_eq!(task.id, format!("run:{}:urgent_task:0", run.id));
    assert_eq!(engine.runs(&RunQuery::default()).unwrap().items.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_stopped_after_its_branch_resumes_in_that_branch() {
    a_run_stopped_in_a_branch_resumes_there("urgent_task", &["triage"]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_stopped_after_its_branch_task_resumes_within_the_branch_without_a_second_task() {
    a_run_stopped_in_a_branch_resumes_there("mark_matched", &["triage", "urgent_task"]).await;
}

// Given a fresh home
// When a branching workflow puts its task in an arm while reading a kind without a server-built
//   payload, nests a step the schema does not support, has a condition that is not a bool, or
//   omits `else`
// Then each is refused with its code before any question, and nothing is stored
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unsupported_branch_is_refused_before_any_proposal() {
    let (_dir, _clock, engine) = fresh();
    engine
        .store
        .execute_batch_for_test(
            "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition) VALUES ('event_kind','demo.reading',1,'kind','{}');"
                .into(),
        )
        .await;
    engine.install_owner_note().await.unwrap();
    // A task that reads nothing of the event runs on a trigger without a payload schema; the
    // same shape reading `event.payload` is still refused by the validator.
    let mut nested_task = triage_workflow("a", "True");
    nested_task["subscribe"] = json!([{"event": "demo.reading@1"}]);
    nested_task["steps"][0]["then"][0]["task"]["create"]["title"] = json!("'Relevé'");
    nested_task["steps"][0]["then"][0]["task"]["create"]["data"] = json!({});
    nested_task["steps"][1]["output"]["reference"] = json!("'R'");
    let Proposal::Proposed { .. } = engine
        .propose_workflow(serde_json::to_vec(&nested_task).unwrap())
        .await
        .unwrap()
    else {
        panic!("a literal task on demo.reading must be accepted");
    };
    let mut nested_reading = triage_workflow("e", "event.payload.text == 'x'");
    nested_reading["subscribe"] = json!([{"event": "demo.reading@1"}]);
    let mut nested_find = triage_workflow("b", URGENT);
    nested_find["steps"][0]["else"] = json!([{"id": "a", "schedule": {}}]);
    let not_bool = triage_workflow("c", "event.payload.text");
    let mut no_else = triage_workflow("d", URGENT);
    no_else["steps"][0].as_object_mut().unwrap().remove("else");
    for (workflow, code) in [
        (nested_reading, "event_schema_unavailable"),
        (nested_find, "schema"),
        (not_bool, "n0."),
        (no_else, "schema"),
    ] {
        let Proposal::Invalid(errors) = engine
            .propose_workflow(serde_json::to_vec(&workflow).unwrap())
            .await
            .unwrap()
        else {
            panic!("{code}: accepted");
        };
        assert!(
            errors.iter().any(|e| e.code.starts_with(code)),
            "{code}: {errors:?}"
        );
    }
    assert!(
        engine
            .workflows(&bosco_core::api::web::WorkflowQuery::default())
            .unwrap()
            .items
            .is_empty()
    );
}

/// A workflow `id` on the owner's notes that creates a task, then reads its committed id: an `if`
/// tests it and both arms write it (or nothing) to `task_ref`; after the join `confirmed` reads
/// the condition the `if` committed.
fn reuse_workflow(id: &str) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"task_ref": {"type": "string"}, "confirmed": {"type": "boolean"}},
        "steps": [
            {"id": "created", "task": {"create": {
                "assignee": "owner", "title": "event.payload.text", "category": "notes",
                "data": {"reference": "event.payload.reference"}}}},
            {"id": "check", "if": "created.task_id.startswith('run:')",
             "then": [{"id": "record", "output": {"task_ref": "created.task_id"}}],
             "else": [{"id": "none", "output": {"task_ref": "''"}}]},
            {"id": "confirm", "output": {"confirmed": "check.condition"}}
        ]
    })
}

// Given an approved workflow whose `if` and outputs read the id of the task its first step created
// When a note is sent
// Then the condition is true on the real id, `task_ref` is exactly the created task's id and
//   `confirmed` the committed condition
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn later_steps_read_the_committed_task_id() {
    let (_dir, _clock, engine) = fresh();
    propose(&engine, &reuse_workflow("suivi"), true).await;
    let run = started(
        engine
            .run_owner_note("suivi", "S-1", "Relancer le devis", None)
            .await
            .unwrap(),
    );
    assert_eq!(run.state.as_deref(), Some("succeeded"));
    let [task] = <[_; 1]>::try_from(owner_tasks(&engine)).unwrap();
    assert_eq!(task.id, format!("run:{}:created:0", run.run_id));
    let (path, outputs) = route(&engine, &run.run_id);
    assert_eq!(path, ["created", "check", "record", "confirm"]);
    assert_eq!(
        outputs,
        [
            ("task_ref".to_owned(), json!(task.id)),
            ("confirmed".to_owned(), json!(true))
        ]
    );
}

// Given the same workflow and a note admitted, and a process that stops after the task step
//   committed, before the `if` that reads its id
// When the engine is closed and reopened after the claim's lease expired, and drains again
// Then the same run reads the id from the committed result: one task, never created again, and
//   `task_ref` is that task's id
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resumed_run_reads_the_task_id_its_committed_step_recorded() {
    let (dir, clock, engine) = fresh();
    propose(&engine, &reuse_workflow("suivi"), true).await;
    admit(&engine, &clock, "suivi", "S-2").await;
    let stop = |_: &str, step: &str| step != "check";
    assert_eq!(engine.drain_stopping(&stop).await.unwrap(), 0);
    let [run] = <[_; 1]>::try_from(engine.runs(&RunQuery::default()).unwrap().items).unwrap();
    assert_eq!(route(&engine, &run.id).0, ["created"]);
    let [task] = <[_; 1]>::try_from(owner_tasks(&engine)).unwrap();
    engine.close();

    clock.advance(Duration::from_secs(90));
    let engine = reopen(&dir.path().join("engine.db"), &clock).await;
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    assert_eq!(
        engine.run(&run.id).unwrap().unwrap().item.state,
        "succeeded"
    );
    let (path, outputs) = route(&engine, &run.id);
    assert_eq!(path, ["created", "check", "record", "confirm"]);
    assert_eq!(outputs[0], ("task_ref".to_owned(), json!(task.id)));
    assert_eq!(owner_tasks(&engine).len(), 1, "the task was created once");
}

// Given a fresh home
// When a note workflow reads a step's result before it runs, from inside itself, from the other
//   arm, after the join from inside an arm, a field the result does not have, or with the wrong
//   type
// Then each is refused before any question
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_result_read_out_of_scope_or_with_a_wrong_field_is_refused() {
    let (_dir, _clock, engine) = fresh();
    engine.install_owner_note().await.unwrap();
    let edit = |pointer: &str, value: Value| {
        let mut workflow = reuse_workflow("w");
        *workflow.pointer_mut(pointer).unwrap() = value;
        workflow
    };
    for workflow in [
        edit("/steps/0/task/create/title", json!("check.condition")),
        edit("/steps/1/if", json!("check.condition")),
        edit("/steps/1/else/0/output/task_ref", json!("record.task_ref")),
        edit("/steps/2/output/confirmed", json!("record.task_ref == ''")),
        edit("/steps/1/if", json!("created.id == 'x'")),
        edit("/steps/2/output/confirmed", json!("created.task_id")),
    ] {
        let Proposal::Invalid(errors) = engine
            .propose_workflow(serde_json::to_vec(&workflow).unwrap())
            .await
            .unwrap()
        else {
            panic!("accepted: {workflow}");
        };
        assert!(
            errors.iter().any(|e| e.code.starts_with("n0.")
                || e.code == "output_type_mismatch"
                || e.code == "task_title_type"),
            "{errors:?}"
        );
    }
    assert!(
        engine
            .workflows(&bosco_core::api::web::WorkflowQuery::default())
            .unwrap()
            .items
            .is_empty()
    );
}

/// A workflow `id` on the owner's notes whose first output step computes a number beyond 2^63
/// and a bool, and whose next step reads both from that step's committed result.
fn large_number_workflow(id: &str) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"big": {"type": "number"}, "ok": {"type": "boolean"},
                    "copy": {"type": "number"}, "confirmed": {"type": "boolean"}},
        "steps": [
            {"id": "record", "output": {"big": "10000000000 / 1 * 10000000000", "ok": "True"}},
            {"id": "confirm", "output": {"confirmed": "record.ok", "copy": "record.big"}}
        ]
    })
}

fn output(outputs: &[(String, Value)], name: &str) -> Value {
    outputs
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.clone())
        .unwrap_or_else(|| panic!("no output {name}: {outputs:?}"))
}

// Given an approved workflow whose output step commits the finite float 1e20 and True
// When a note runs it straight through, and another run stops before the step that reads that
//   result and resumes after a reopening (the result is read back from its stored text)
// Then both runs succeed, read True and copy exactly 1e20: a large number the engine computed is
//   never refused as if it were outside integer text
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_committed_large_float_is_read_by_the_next_step() {
    let (dir, clock, engine) = fresh();
    propose(&engine, &large_number_workflow("grand"), true).await;
    let run = started(
        engine
            .run_owner_note("grand", "G-1", "Calculer", None)
            .await
            .unwrap(),
    );
    assert_eq!(run.state.as_deref(), Some("succeeded"));
    let (path, outputs) = route(&engine, &run.run_id);
    assert_eq!(path, ["record", "confirm"]);
    assert_eq!(output(&outputs, "big"), json!(1e20));
    assert_eq!(output(&outputs, "confirmed"), json!(true));
    assert_eq!(output(&outputs, "copy"), json!(1e20));

    admit(&engine, &clock, "grand", "G-2").await;
    let stop = |_: &str, step: &str| step != "confirm";
    assert_eq!(engine.drain_stopping(&stop).await.unwrap(), 0);
    let resumed = engine
        .runs(&RunQuery::default())
        .unwrap()
        .items
        .into_iter()
        .find(|r| r.state == "running")
        .unwrap();
    engine.close();
    clock.advance(Duration::from_secs(90));
    let engine = reopen(&dir.path().join("engine.db"), &clock).await;
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    assert_eq!(
        engine.run(&resumed.id).unwrap().unwrap().item.state,
        "succeeded"
    );
    let (path, outputs) = route(&engine, &resumed.id);
    assert_eq!(path, ["record", "confirm"]);
    assert_eq!(output(&outputs, "confirmed"), json!(true));
    assert_eq!(output(&outputs, "copy"), json!(1e20));
}
