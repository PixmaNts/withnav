//! Workflows that remember keys across runs with a `seen` step, run through the owner's notes.

use super::branch::{fresh, reopen, route, started};
use super::*;
use crate::ports::transform::TransformReply;
use crate::test_support::ports::{ScriptedModels, ScriptedTransforms};

/// Admit an owner's note for `workflow` with optional items without driving its run.
async fn admit_note(
    engine: &Engine,
    clock: &ControlledClock,
    workflow: &str,
    reference: &str,
    text: &str,
    items: Option<&[String]>,
) {
    engine.install_owner_note().await.unwrap();
    let bytes =
        crate::notes::event(workflow, reference, text, items, "2026-12-09T09:00:00Z").unwrap();
    let event = ParsedEvent::parse(&bytes).unwrap();
    engine
        .store
        .admit_owner_note(event, workflow.to_owned(), Arc::new(clock.clone()))
        .await
        .unwrap();
}

fn task_count(engine: &Engine) -> usize {
    engine
        .tasks(&TaskQuery::default())
        .unwrap()
        .items
        .iter()
        .filter(|task| task.id.starts_with("run:"))
        .count()
}

// Given an approved workflow that checks a note's text in its set, then adds it
// When two notes carry the same text
// Then the first run reports seen false and added true, the second seen true and added false,
//   and the key is stored once
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn check_then_add_reports_unseen_once_and_seen_later() {
    let (_dir, _clock, engine) = fresh();
    let flow = json!({
        "lang": 1, "kind": "workflow", "id": "seen-notes", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"seen": {"type": "boolean"}, "added": {"type": "boolean"}},
        "steps": [
            {"id": "known", "seen": {"set": "offers", "key": "event.payload.text", "mode": "check"}},
            {"id": "record", "seen": {"set": "offers", "key": "event.payload.text", "mode": "add"}},
            {"id": "out", "output": {"seen": "known.seen", "added": "record.added"}}
        ]
    });
    propose(&engine, &flow, true).await;
    let first = started(
        engine
            .run_owner_note("seen-notes", "R-1", "https://a", None)
            .await
            .unwrap(),
    );
    assert_eq!(first.state.as_deref(), Some("succeeded"));
    let (_, mut outputs) = route(&engine, &first.run_id);
    outputs.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        outputs,
        [
            ("added".to_owned(), json!(true)),
            ("seen".to_owned(), json!(false))
        ]
    );
    let second = started(
        engine
            .run_owner_note("seen-notes", "R-2", "https://a", None)
            .await
            .unwrap(),
    );
    assert_eq!(second.state.as_deref(), Some("succeeded"));
    let (_, mut outputs) = route(&engine, &second.run_id);
    outputs.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        outputs,
        [
            ("added".to_owned(), json!(false)),
            ("seen".to_owned(), json!(true))
        ]
    );
    assert_eq!(
        engine
            .store
            .text_for_test(
                "SELECT count(*) || '' FROM seen_key WHERE workflow_id='seen-notes'
                   AND set_name='offers' AND key='https://a'"
            )
            .as_deref(),
        Some("1")
    );
}

// Given an approved loop workflow that checks each item, creates a task when unseen and adds it
// When a first note holds three items and a second holds those three and one new item
// Then the first run creates three tasks and the second only the new one's
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_loop_tasks_only_items_no_earlier_run_saw() {
    let (_dir, _clock, engine) = fresh();
    let flow = json!({
        "lang": 1, "kind": "workflow", "id": "seen-loop", "persona": "budget",
        "mode": "queued", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60}, "outputs": {},
        "steps": [{"id": "guard", "if": "is_set(event.payload.items)", "then": [
            {"id": "each", "loop": {
                "over": "event.payload.items", "max": 20, "as": "item", "do": [
                    {"id": "known", "seen": {"set": "offers", "key": "item", "mode": "check"}},
                    {"id": "fresh", "if": "not known.seen", "then": [
                        {"id": "made", "task": {"create": {
                            "assignee": "owner", "title": "item", "category": "notes", "data": {}
                        }}}
                    ], "else": []},
                    {"id": "remember", "seen": {"set": "offers", "key": "item", "mode": "add"}}
                ]
            }}
        ], "else": []}]
    });
    propose(&engine, &flow, true).await;
    let first_items = vec!["a".to_owned(), "b".to_owned(), "c".to_owned()];
    let first = started(
        engine
            .run_owner_note("seen-loop", "L-1", "note", Some(first_items.clone()))
            .await
            .unwrap(),
    );
    assert_eq!(first.state.as_deref(), Some("succeeded"));
    assert_eq!(first.task_ids.len(), 3);
    assert_eq!(task_count(&engine), 3);

    let mut second_items = first_items;
    second_items.push("d".into());
    let second = started(
        engine
            .run_owner_note("seen-loop", "L-2", "note", Some(second_items))
            .await
            .unwrap(),
    );
    assert_eq!(second.state.as_deref(), Some("succeeded"));
    assert_eq!(second.task_ids.len(), 1);
    assert_eq!(
        engine
            .task(&second.task_ids[0])
            .unwrap()
            .unwrap()
            .item
            .title,
        "d"
    );
    assert_eq!(task_count(&engine), 4);
}

// Given an approved workflow that adds a note's text to its set and writes the `added` result
// When the process stops after the add's checkpoint and the claim expires before the restart
// Then the resumed run succeeds, its output reports added true from the committed result, the
//   add step is on the path once, and the key is stored once
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resumed_run_reads_the_committed_added_result_and_does_not_add_again() {
    let (dir, clock, engine) = fresh();
    let flow = json!({
        "lang": 1, "kind": "workflow", "id": "seen-restart", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"added": {"type": "boolean"}},
        "steps": [
            {"id": "add", "seen": {"set": "offers", "key": "event.payload.text", "mode": "add"}},
            {"id": "out", "output": {"added": "add.added"}}
        ]
    });
    propose(&engine, &flow, true).await;
    admit_note(&engine, &clock, "seen-restart", "R-1", "https://a", None).await;
    let stop = |_: &str, node: &str| node != "out";
    assert_eq!(engine.drain_stopping(&stop).await.unwrap(), 0);
    let runs = engine.runs(&RunQuery::default()).unwrap().items;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].state, "running");
    assert_eq!(
        engine
            .store
            .text_for_test("SELECT result FROM node_result WHERE node_id='add'")
            .as_deref(),
        Some(r#"{"added":true}"#)
    );
    engine.close();
    clock.advance(Duration::from_secs(90));
    let engine = reopen(&dir.path().join("engine.db"), &clock).await;
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    let detail = engine.run(&runs[0].id).unwrap().unwrap();
    assert_eq!(detail.item.state, "succeeded");
    assert_eq!(
        detail
            .outputs
            .iter()
            .find(|o| o.name == "added")
            .map(|o| o.value.clone()),
        Some(json!(true))
    );
    assert_eq!(detail.path.iter().filter(|s| s.node_id == "add").count(), 1);
    assert_eq!(
        engine
            .store
            .text_for_test("SELECT count(*) || '' FROM node_result WHERE node_id='add'")
            .as_deref(),
        Some("1")
    );
    assert_eq!(
        engine
            .store
            .text_for_test("SELECT count(*) || '' FROM seen_key WHERE workflow_id='seen-restart'")
            .as_deref(),
        Some("1")
    );
}

// Given an approved parallel workflow with two queued runs adding the same literal key
// When the engine drains both runs
// Then both succeed and exactly one reports added true
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_parallel_runs_adding_the_same_key_get_added_true_once() {
    let (_dir, clock, engine) = fresh();
    let flow = json!({
        "lang": 1, "kind": "workflow", "id": "seen-parallel", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"added": {"type": "boolean"}},
        "steps": [
            {"id": "add", "seen": {"set": "offers", "key": "'same'", "mode": "add"}},
            {"id": "out", "output": {"added": "add.added"}}
        ]
    });
    propose(&engine, &flow, true).await;
    admit_note(&engine, &clock, "seen-parallel", "P-1", "first", None).await;
    admit_note(&engine, &clock, "seen-parallel", "P-2", "second", None).await;
    assert_eq!(engine.drain_runs().await.unwrap(), 2);
    let mut added = Vec::new();
    for run in engine.runs(&RunQuery::default()).unwrap().items {
        assert_eq!(run.state, "succeeded");
        let detail = engine.run(&run.id).unwrap().unwrap();
        added.push(
            detail
                .outputs
                .iter()
                .find(|o| o.name == "added")
                .unwrap()
                .value
                .clone(),
        );
    }
    assert_eq!(
        added.iter().filter(|value| **value == json!(true)).count(),
        1,
        "{added:?}"
    );
    assert_eq!(
        added.iter().filter(|value| **value == json!(false)).count(),
        1,
        "{added:?}"
    );
}

// Given an approved workflow whose seen key trims to nothing
// When a note runs
// Then the run fails at the seen step under `seen_key_invalid` and stores no key
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_empty_key_fails_with_seen_key_invalid() {
    let (_dir, _clock, engine) = fresh();
    let flow = json!({
        "lang": 1, "kind": "workflow", "id": "seen-empty", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60}, "outputs": {},
        "steps": [
            {"id": "add", "seen": {"set": "offers", "key": "'   '", "mode": "add"}}
        ]
    });
    propose(&engine, &flow, true).await;
    let run = started(
        engine
            .run_owner_note("seen-empty", "R-1", "note", None)
            .await
            .unwrap(),
    );
    assert_eq!(run.state.as_deref(), Some("failed"));
    let detail = engine.run(&run.run_id).unwrap().unwrap();
    let failed = detail
        .path
        .iter()
        .find(|step| step.failure.is_some())
        .unwrap();
    assert_eq!(
        (failed.node_id.as_str(), failed.failure.as_deref()),
        ("add", Some("seen_key_invalid"))
    );
    assert_eq!(
        engine
            .store
            .text_for_test("SELECT count(*) || '' FROM seen_key")
            .as_deref(),
        Some("0")
    );
}

// Given an approved workflow whose transform produces a 201-character key for its seen step
// When a note runs
// Then the run fails at the seen step under `seen_key_invalid` and stores no key
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_over_200_characters_fails_with_seen_key_invalid() {
    let (_dir, _clock, engine) = fresh();
    let transforms = Arc::new(ScriptedTransforms::default());
    engine.set_transform_runner(transforms.clone());
    transforms.push_reply(TransformReply::Result(json!({"long": "x".repeat(201)})));
    let flow = json!({
        "lang": 1, "kind": "workflow", "id": "seen-long", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60}, "outputs": {},
        "steps": [
            {"id": "shape", "transform": {
                "program": "{'long': 'x' * 201}",
                "arguments": {},
                "result": {"long": {"type": "string"}}
            }},
            {"id": "add", "seen": {"set": "offers", "key": "shape.long", "mode": "add"}}
        ]
    });
    propose(&engine, &flow, true).await;
    let run = started(
        engine
            .run_owner_note("seen-long", "R-1", "note", None)
            .await
            .unwrap(),
    );
    assert_eq!(run.state.as_deref(), Some("failed"));
    let detail = engine.run(&run.run_id).unwrap().unwrap();
    let failed = detail
        .path
        .iter()
        .find(|step| step.failure.is_some())
        .unwrap();
    assert_eq!(
        (failed.node_id.as_str(), failed.failure.as_deref()),
        ("add", Some("seen_key_invalid"))
    );
    assert_eq!(
        engine
            .store
            .text_for_test("SELECT count(*) || '' FROM seen_key")
            .as_deref(),
        Some("0")
    );
}

// Given two approved workflows using the same set name and key text, the first adding it
// When the first runs, then the second checks it
// Then the second sees false: keys belong to the workflow that added them
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn keys_of_one_workflow_are_invisible_to_another() {
    let (_dir, _clock, engine) = fresh();
    let writer = json!({
        "lang": 1, "kind": "workflow", "id": "seen-a", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60}, "outputs": {},
        "steps": [
            {"id": "add", "seen": {"set": "offers", "key": "'shared'", "mode": "add"}}
        ]
    });
    let reader = json!({
        "lang": 1, "kind": "workflow", "id": "seen-b", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"present": {"type": "boolean"}},
        "steps": [
            {"id": "known", "seen": {"set": "offers", "key": "'shared'", "mode": "check"}},
            {"id": "out", "output": {"present": "known.seen"}}
        ]
    });
    propose(&engine, &writer, true).await;
    propose(&engine, &reader, true).await;
    let first = started(
        engine
            .run_owner_note("seen-a", "A-1", "note", None)
            .await
            .unwrap(),
    );
    assert_eq!(first.state.as_deref(), Some("succeeded"));
    let second = started(
        engine
            .run_owner_note("seen-b", "B-1", "note", None)
            .await
            .unwrap(),
    );
    assert_eq!(second.state.as_deref(), Some("succeeded"));
    let (_, outputs) = route(&engine, &second.run_id);
    assert_eq!(outputs, [("present".to_owned(), json!(false))]);
}

/// A search server answering, for every call, the results it holds now: the owner's SearXNG as
/// the `workflow-steps` skill names it, for the Budget persona.
#[derive(Default)]
struct Search {
    results: std::sync::Mutex<Vec<Value>>,
    calls: std::sync::Mutex<usize>,
}

impl crate::ports::actuator::Actuator for Search {
    type Request = crate::ports::tools::ToolRequest;
    type Response = crate::ports::tools::ToolAnswer;
    type Error = crate::ports::tools::ToolFailure;

    fn effect_class(&self, _: &Self::Request) -> crate::ports::actuator::EffectClass {
        crate::ports::actuator::EffectClass::NonIdempotent
    }

    fn perform(
        &self,
        _permit: crate::Permit,
        _request: Self::Request,
    ) -> crate::ports::actuator::ActuatorFuture<'_, Self::Response, Self::Error> {
        Box::pin(async move {
            *self.calls.lock().unwrap() += 1;
            let results = self.results.lock().unwrap().clone();
            crate::ports::actuator::EffectOutcome::Succeeded(crate::ports::tools::ToolAnswer {
                structured: Some(json!({"query": "lampe", "results": results})),
                is_error: false,
            })
        })
    }
}

impl crate::ports::tools::PersonaTools for Search {
    fn describe(
        &self,
        persona: &str,
        server: &str,
        name: &str,
    ) -> Option<crate::ports::tools::ToolDescription> {
        (persona == "budget" && server == "searxng" && name == "searxng_web_search")
            .then_some(crate::ports::tools::ToolDescription { input_schema: None })
    }
}

fn offer(n: u32) -> Value {
    json!({"title": format!("lampe {n}"), "url": format!("https://shop.example/{n}"),
        "content": "annonce", "score": 1})
}

// The workflow-steps skill documents this definition under "Remember what earlier runs saw"
// (crates/assistant/assets/skills/workflow-steps/SKILL.md): the two must be changed together.
// Given the documented morning search, approved, and a search answering three offers
// When the first 8 o'clock occurrence runs, the engine restarts, the search then answers the same
//   three offers plus a fourth, and the next morning runs
// Then Jev is asked about the three offers on the first morning and only about the fourth on the
//   second; a task exists for each offer Jev kept; the set holds four keys
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_documented_morning_search_asks_jev_only_about_new_offers() {
    use crate::ports::models::{Decision, ModelCall, Usage};
    let skill = include_str!("../../../../../assistant/assets/skills/workflow-steps/SKILL.md");
    let section = &skill[skill
        .find("## Remember what earlier runs saw")
        .expect("the skill documents seen keys")..];
    let start = section
        .find("```json\n")
        .expect("the section holds a definition")
        + 8;
    let end = start + section[start..].find("```").expect("the definition ends");
    let flow: Value = serde_json::from_str(&section[start..end]).expect("documented JSON parses");

    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(
        time::OffsetDateTime::parse(
            "2026-12-09T06:55:00Z",
            &time::format_description::well_known::Rfc3339,
        )
        .unwrap()
        .into(),
    );
    let db = dir.path().join("engine.db");
    let engine = open(&db, &clock);
    let search = Arc::new(Search::default());
    *search.results.lock().unwrap() = vec![offer(1), offer(2), offer(3)];
    engine.set_tools(search.clone());
    let models = Arc::new(ScriptedModels::default());
    let decide = |models: &ScriptedModels, answers: &[usize]| {
        for &answer in answers {
            models.push_decision(ModelCall {
                result: Ok(Decision::Answer(answer)),
                usage: Usage::default(),
                elapsed: Duration::ZERO,
            });
        }
    };
    // A decision's answers are offered sorted by name, `unsure` apart: "no" is 0, "yes" is 1.
    decide(&models, &[1, 0, 0]);
    engine.set_models(models.clone());
    propose(&engine, &flow, true).await;

    clock.advance(Duration::from_secs(10 * 60));
    engine.wake_due_crons().await.unwrap();
    engine.drain_runs().await.unwrap();
    let titles = |models: &ScriptedModels| -> Vec<String> {
        models
            .decision_requests()
            .into_iter()
            .map(|request| {
                serde_json::from_str::<Value>(&request.state).unwrap()["title"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    };
    assert_eq!(titles(&models), ["lampe 1", "lampe 2", "lampe 3"]);
    assert_eq!(task_count(&engine), 1);
    engine.close();

    let engine = reopen(&db, &clock).await;
    engine.set_tools(search.clone());
    let models = Arc::new(ScriptedModels::default());
    decide(&models, &[1]);
    engine.set_models(models.clone());
    *search.results.lock().unwrap() = vec![offer(1), offer(2), offer(3), offer(4)];
    clock.advance(Duration::from_secs(24 * 3600));
    engine.wake_due_crons().await.unwrap();
    engine.drain_runs().await.unwrap();
    assert_eq!(titles(&models), ["lampe 4"]);
    assert_eq!(*search.calls.lock().unwrap(), 2);
    assert_eq!(task_count(&engine), 2);
    let summary = engine.store.seen_summary("new-offers".to_owned()).unwrap();
    assert_eq!(summary.len(), 1);
    assert_eq!(summary[0].count, 4);
}
