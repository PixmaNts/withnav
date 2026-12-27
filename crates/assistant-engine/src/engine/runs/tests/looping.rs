use super::branch::{fresh, started};
use super::*;
use crate::ports::models::{Decision, ModelCall, Usage};
use crate::ports::transform::{TransformReply, TransformRequest, TransformRunner};
use crate::test_support::ports::{ScriptedModels, ScriptedTransforms};

fn workflow() -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": "loop-notes", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"count": {"type": "integer"}},
        "steps": [{"id": "guard", "if": "is_set(event.payload.items)",
            "then": [
                {"id": "each", "loop": {"over": "event.payload.items", "max": 3, "as": "item", "do": [
                    {"id": "created", "task": {"create": {"assignee": "owner", "title": "item", "category": "notes", "data": {}}}}
                ]}},
                {"id": "counted", "output": {"count": "len(created)"}}
            ],
            "else": [{"id": "none", "output": {"count": "0"}}]
        }]
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bounded_note_loop_creates_one_task_per_item() {
    let (_dir, _clock, engine) = fresh();
    let proposal = engine
        .propose_workflow(serde_json::to_vec(&workflow()).unwrap())
        .await
        .unwrap();
    let Proposal::Proposed { card, .. } = proposal else {
        panic!("{proposal:?}")
    };
    engine
        .answer_card(&card.id, &card.binding, "approve", Surface::Web)
        .await
        .unwrap();
    for (index, count) in [0, 1, 3, 5].into_iter().enumerate() {
        let items: Vec<String> = (0..count).map(|n| format!("item-{index}-{n}")).collect();
        let run = started(
            engine
                .run_owner_note(
                    "loop-notes",
                    &format!("L-{index}"),
                    "note",
                    Some(items.clone()),
                )
                .await
                .unwrap(),
        );
        assert_eq!(
            run.state.as_deref(),
            Some("succeeded"),
            "case {index}: {:?}",
            engine.run(&run.run_id).unwrap()
        );
        assert_eq!(run.task_ids.len(), count.min(3));
        for (n, id) in run.task_ids.iter().enumerate() {
            assert_eq!(id, &format!("run:{}:created:{n}", run.run_id));
            assert_eq!(engine.task(id).unwrap().unwrap().item.title, items[n]);
        }
        let (_, outputs) = super::branch::route(&engine, &run.run_id);
        assert_eq!(outputs, [("count".into(), json!(count.min(3)))]);
    }
    let omitted = started(
        engine
            .run_owner_note("loop-notes", "omitted", "note", None)
            .await
            .unwrap(),
    );
    assert_eq!(omitted.state.as_deref(), Some("succeeded"));
    assert!(omitted.task_ids.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn optional_loop_without_guard_is_refused() {
    let (_dir, _clock, engine) = fresh();
    let mut invalid = workflow();
    invalid["steps"] = json!([workflow()["steps"][0]["then"][0].clone(), {"id": "counted", "output": {"count": "len(created)"}}]);
    assert!(matches!(
        engine
            .propose_workflow(serde_json::to_vec(&invalid).unwrap())
            .await
            .unwrap(),
        Proposal::Invalid(_)
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_loop_shapes_and_bindings_are_refused() {
    let (_dir, _clock, engine) = fresh();
    let original = workflow();
    for variant in 0..9 {
        let mut doc = original.clone();
        let loop_def = &mut doc["steps"][0]["then"][0]["loop"];
        match variant {
            0 => loop_def["over"] = json!("event.payload.text"),
            1 => loop_def["max"] = json!(0),
            2 => loop_def["max"] = json!(101),
            3 => loop_def["max"] = json!("3"),
            4 => loop_def["as"] = json!("created"),
            5 => loop_def["as"] = json!("for"),
            6 => loop_def["do"] = json!([]),
            7 => {
                loop_def["do"] =
                    json!([{"id":"again", "loop":{"over":"item", "max":1, "as":"x", "do":[]}}])
            }
            _ => loop_def["do"] = json!([{"id":"bad", "output":{"count":"1"}}]),
        }
        assert!(
            matches!(
                engine
                    .propose_workflow(serde_json::to_vec(&doc).unwrap())
                    .await
                    .unwrap(),
                Proposal::Invalid(_)
            ),
            "variant {variant}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guard_only_narrows_the_matching_then_arm() {
    let (_dir, _clock, engine) = fresh();
    for condition in [
        "event.payload.items is None",
        "is_set(event.payload.text)",
        "not is_set(event.payload.items)",
    ] {
        let mut flow = workflow();
        flow["steps"][0]["if"] = json!(condition);
        assert!(
            matches!(
                engine
                    .propose_workflow(serde_json::to_vec(&flow).unwrap())
                    .await
                    .unwrap(),
                Proposal::Invalid(_)
            ),
            "{condition}"
        );
    }
    let mut flow = workflow();
    let body = flow["steps"][0]["then"].clone();
    flow["steps"][0]["then"] = json!([{"id":"empty", "output":{"count":"0"}}]);
    flow["steps"][0]["else"] = body;
    assert!(matches!(
        engine
            .propose_workflow(serde_json::to_vec(&flow).unwrap())
            .await
            .unwrap(),
        Proposal::Invalid(_)
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn loop_results_are_lists_and_can_be_indexed_in_the_same_arm() {
    let (_dir, _clock, engine) = fresh();
    let mut flow = workflow();
    flow["outputs"] = json!({"first": {"type":"string"}});
    flow["steps"][0]["then"][1]["output"] = json!({"first":"created[0].task_id"});
    flow["steps"][0]["else"][0]["output"] = json!({"first":"'none'"});
    propose(&engine, &flow, true).await;
    let run = started(
        engine
            .run_owner_note(
                "loop-notes",
                "list",
                "note",
                Some(vec!["a".into(), "b".into()]),
            )
            .await
            .unwrap(),
    );
    assert_eq!(run.state.as_deref(), Some("succeeded"));
    let (_, outputs) = super::branch::route(&engine, &run.run_id);
    assert_eq!(
        outputs,
        [(
            "first".into(),
            json!(format!("run:{}:created:0", run.run_id))
        )]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn iteration_results_are_not_visible_in_the_next_iteration() {
    let (_dir, _clock, engine) = fresh();
    let mut flow = workflow();
    flow["steps"][0]["then"][0]["loop"]["do"].as_array_mut().unwrap().push(json!({
        "id":"follow", "task":{"create":{"assignee":"owner", "title":"created.task_id", "category":"notes", "data":{}}}
    }));
    propose(&engine, &flow, true).await;
    let run = started(
        engine
            .run_owner_note(
                "loop-notes",
                "scope",
                "note",
                Some(vec!["a".into(), "b".into()]),
            )
            .await
            .unwrap(),
    );
    assert_eq!(run.state.as_deref(), Some("succeeded"));
    for n in 0..2 {
        let id = format!("run:{}:follow:{n}", run.run_id);
        assert_eq!(
            engine.task(&id).unwrap().unwrap().item.title,
            format!("run:{}:created:{n}", run.run_id)
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn loop_approval_sentence_names_bound_and_body() {
    let (_dir, _clock, engine) = fresh();
    let proposal = engine
        .propose_workflow(serde_json::to_vec(&workflow()).unwrap())
        .await
        .unwrap();
    let Proposal::Proposed { card, .. } = proposal else {
        panic!("{proposal:?}")
    };
    let sentence = &card.change.as_ref().unwrap().sentence;
    assert!(
        sentence.contains("pour chaque élément (3 au plus) : vous crée la tâche"),
        "{sentence}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resumed_loop_uses_checkpointed_items_and_does_not_duplicate_tasks() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    for stop_at in ["second", "boundary"] {
        let (dir, clock, engine) = fresh();
        let mut flow = workflow();
        let second = json!({"id":"follow", "task":{"create":{"assignee":"owner", "title":"created.task_id", "category":"notes", "data":{}}}});
        flow["steps"][0]["then"][0]["loop"]["do"]
            .as_array_mut()
            .unwrap()
            .push(second);
        propose(&engine, &flow, true).await;
        let items = vec!["one".to_owned(), "two".to_owned()];
        let bytes = crate::notes::event(
            "loop-notes",
            "resume",
            "note",
            Some(&items),
            "2026-12-09T09:00:00Z",
        )
        .unwrap();
        engine
            .store
            .admit_owner_note(
                ParsedEvent::parse(&bytes).unwrap(),
                "loop-notes".into(),
                Arc::new(clock.clone()),
            )
            .await
            .unwrap();
        let visits = AtomicUsize::new(0);
        let stop = move |_: &str, node: &str| {
            if stop_at == "second" {
                node != "follow"
            } else if node == "created" {
                visits.fetch_add(1, Ordering::SeqCst) == 0
            } else {
                true
            }
        };
        assert_eq!(engine.drain_stopping(&stop).await.unwrap(), 0);
        let run = engine.runs(&RunQuery::default()).unwrap().items.remove(0);
        engine.store.execute_batch_for_test("UPDATE event SET payload=json_set(payload, '$.items', json('[\"changed\"]')) WHERE event_id='owner-note:loop-notes:resume'".into()).await;
        engine.close();
        clock.advance(Duration::from_secs(90));
        let engine = super::branch::reopen(&dir.path().join("engine.db"), &clock).await;
        assert_eq!(engine.drain_runs().await.unwrap(), 1);
        assert_eq!(
            engine.run(&run.id).unwrap().unwrap().item.state,
            "succeeded"
        );
        let tasks = engine.tasks(&TaskQuery::default()).unwrap().items;
        assert_eq!(tasks.len(), 4);
        for (n, title) in items.iter().enumerate() {
            let id = format!("run:{}:created:{n}", run.id);
            assert_eq!(engine.task(&id).unwrap().unwrap().item.title, *title);
            let follow = format!("run:{}:follow:{n}", run.id);
            assert_eq!(engine.task(&follow).unwrap().unwrap().item.title, id);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn loop_renews_lease_at_iteration_boundary() {
    let (_dir, clock, engine) = fresh();
    let mut flow = workflow();
    flow["limits"]["allowance_s"] = json!(180);
    propose(&engine, &flow, true).await;
    let items = vec!["one".into(), "two".into()];
    let bytes = crate::notes::event(
        "loop-notes",
        "lease",
        "note",
        Some(&items),
        "2026-12-09T09:00:00Z",
    )
    .unwrap();
    engine
        .store
        .admit_owner_note(
            ParsedEvent::parse(&bytes).unwrap(),
            "loop-notes".into(),
            Arc::new(clock.clone()),
        )
        .await
        .unwrap();
    let task_clock = clock.clone();
    let hook = move |_: &str, node: &str| {
        if node == "created" {
            task_clock.advance(Duration::from_secs(30));
        }
        true
    };
    assert_eq!(engine.drain_stopping(&hook).await.unwrap(), 1);
    let run = engine.runs(&RunQuery::default()).unwrap().items.remove(0);
    assert_eq!(run.state, "succeeded");
    assert_eq!(engine.tasks(&TaskQuery::default()).unwrap().items.len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_expired_claim_stops_the_loop_before_any_further_task() {
    let (_dir, clock, engine) = fresh();
    let mut flow = workflow();
    flow["limits"]["allowance_s"] = json!(180);
    propose(&engine, &flow, true).await;
    let items = vec!["one".into(), "two".into()];
    let bytes = crate::notes::event(
        "loop-notes",
        "lost",
        "note",
        Some(&items),
        "2026-12-09T09:00:00Z",
    )
    .unwrap();
    engine
        .store
        .admit_owner_note(
            ParsedEvent::parse(&bytes).unwrap(),
            "loop-notes".into(),
            Arc::new(clock.clone()),
        )
        .await
        .unwrap();
    let step_clock = clock.clone();
    let hook = move |_: &str, node: &str| {
        if node == "created" {
            step_clock.advance(Duration::from_secs(61));
        }
        true
    };
    assert_eq!(engine.drain_stopping(&hook).await.unwrap(), 0);
    assert!(
        engine
            .tasks(&TaskQuery::default())
            .unwrap()
            .items
            .is_empty()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exhausted_allowance_prevents_the_next_local_step() {
    let (_dir, clock, engine) = fresh();
    let mut flow = workflow();
    flow["limits"]["allowance_s"] = json!(5);
    propose(&engine, &flow, true).await;
    let items = vec!["one".into(), "two".into()];
    let bytes = crate::notes::event(
        "loop-notes",
        "budget",
        "note",
        Some(&items),
        "2026-12-09T09:00:00Z",
    )
    .unwrap();
    engine
        .store
        .admit_owner_note(
            ParsedEvent::parse(&bytes).unwrap(),
            "loop-notes".into(),
            Arc::new(clock.clone()),
        )
        .await
        .unwrap();
    let task_clock = clock.clone();
    let hook = move |_: &str, node: &str| {
        if node == "created" {
            task_clock.advance(Duration::from_secs(5));
        }
        true
    };
    assert_eq!(engine.drain_stopping(&hook).await.unwrap(), 1);
    let run = engine.runs(&RunQuery::default()).unwrap().items.remove(0);
    assert_eq!(run.state, "timed_out");
    assert_eq!(engine.tasks(&TaskQuery::default()).unwrap().items.len(), 0);
}

async fn admit_items(
    engine: &Engine,
    clock: &ControlledClock,
    workflow: &str,
    reference: &str,
    items: Vec<String>,
) {
    let bytes = crate::notes::event(
        workflow,
        reference,
        "note",
        Some(&items),
        "2026-12-09T09:00:00Z",
    )
    .unwrap();
    engine
        .store
        .admit_owner_note(
            ParsedEvent::parse(&bytes).unwrap(),
            workflow.to_owned(),
            Arc::new(clock.clone()),
        )
        .await
        .unwrap();
}

fn output_of(outputs: &[(String, Value)], name: &str) -> Option<Value> {
    outputs
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.clone())
}

// Given an approved workflow looping over three note items
// When an `if` in the body checks each item and creates a task in its `then` branch
// Then only the matching items create a task and after the loop the `if`'s conditions are the
//   list of the three values
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_if_in_a_loop_body_creates_tasks_only_for_matching_items_and_exposes_conditions_as_a_list()
 {
    let (_dir, _clock, engine) = fresh();
    let flow = json!({
        "lang": 1, "kind": "workflow", "id": "loop-if", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"first": {"type": "boolean"}, "second": {"type": "boolean"}, "third": {"type": "boolean"}},
        "steps": [
            {"id": "guard", "if": "is_set(event.payload.items)",
             "then": [
                {"id": "each", "loop": {"over": "event.payload.items", "max": 3, "as": "item", "do": [
                    {"id": "check", "if": "item.startswith('urgent')",
                     "then": [{"id": "made", "task": {"create": {
                         "assignee": "owner", "title": "item", "category": "notes", "data": {}}}}],
                     "else": []}
                ]}},
                {"id": "report", "output": {
                    "first": "check[0].condition", "second": "check[1].condition", "third": "check[2].condition"
                }}
             ],
             "else": [{"id": "none", "output": {
                 "first": "False", "second": "False", "third": "False"
             }}]}
        ]
    });
    propose(&engine, &flow, true).await;
    let run = started(
        engine
            .run_owner_note(
                "loop-if",
                "r1",
                "note",
                Some(vec![
                    "urgent one".into(),
                    "calm".into(),
                    "urgent two".into(),
                ]),
            )
            .await
            .unwrap(),
    );
    assert_eq!(
        run.state.as_deref(),
        Some("succeeded"),
        "{:?}",
        engine.run(&run.run_id).unwrap()
    );
    let (_, outputs) = super::branch::route(&engine, &run.run_id);
    assert_eq!(output_of(&outputs, "first"), Some(json!(true)));
    assert_eq!(output_of(&outputs, "second"), Some(json!(false)));
    assert_eq!(output_of(&outputs, "third"), Some(json!(true)));
    let tasks = engine.tasks(&TaskQuery::default()).unwrap().items;
    let mut ids: Vec<String> = tasks.into_iter().map(|task| task.id).collect();
    ids.sort();
    assert_eq!(
        ids,
        [
            format!("run:{}:made:0", run.run_id),
            format!("run:{}:made:2", run.run_id),
        ]
    );
    assert_eq!(
        engine
            .task(&format!("run:{}:made:0", run.run_id))
            .unwrap()
            .unwrap()
            .item
            .title,
        "urgent one"
    );
    assert_eq!(
        engine
            .task(&format!("run:{}:made:2", run.run_id))
            .unwrap()
            .unwrap()
            .item
            .title,
        "urgent two"
    );
}

// Given an approved workflow whose loop body ends with an `if` whose taken branch ends with a
//   `task`
// When the workflow runs over three items
// Then each iteration starts again at the body's first step, only matching items create a task,
//   the loop ends after the last item, and the step after the loop runs once
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_if_branch_ending_the_loop_body_advances_to_the_next_iteration_and_ends_the_loop() {
    let (_dir, _clock, engine) = fresh();
    let flow = json!({
        "lang": 1, "kind": "workflow", "id": "loop-branch-end", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"done": {"type": "boolean"}},
        "steps": [
            {"id": "guard", "if": "is_set(event.payload.items)",
             "then": [
                {"id": "each", "loop": {"over": "event.payload.items", "max": 3, "as": "item", "do": [
                    {"id": "gate", "if": "item.startswith('go')",
                     "then": [{"id": "made", "task": {"create": {
                         "assignee": "owner", "title": "item", "category": "notes", "data": {}}}}],
                     "else": []}
                ]}},
                {"id": "after", "output": {"done": "True"}}
             ],
             "else": [{"id": "none", "output": {"done": "True"}}]}
        ]
    });
    propose(&engine, &flow, true).await;
    let run = started(
        engine
            .run_owner_note(
                "loop-branch-end",
                "r1",
                "note",
                Some(vec!["go-1".into(), "go-2".into(), "stop".into()]),
            )
            .await
            .unwrap(),
    );
    assert_eq!(
        run.state.as_deref(),
        Some("succeeded"),
        "{:?}",
        engine.run(&run.run_id).unwrap()
    );
    let (path, outputs) = super::branch::route(&engine, &run.run_id);
    assert_eq!(output_of(&outputs, "done"), Some(json!(true)));
    assert_eq!(path.iter().filter(|node| *node == "gate").count(), 3);
    assert_eq!(path.iter().filter(|node| *node == "made").count(), 2);
    assert_eq!(path.iter().filter(|node| *node == "after").count(), 1);
    assert_eq!(path.last().map(String::as_str), Some("after"));
    let tasks = engine.tasks(&TaskQuery::default()).unwrap().items;
    assert_eq!(tasks.len(), 2);
    for (iteration, title) in [(0, "go-1"), (1, "go-2")] {
        let task = engine
            .task(&format!("run:{}:made:{iteration}", run.run_id))
            .unwrap()
            .unwrap();
        assert_eq!(task.item.title, title);
    }
}

// Given a scripted transform worker answering one result per item
// When a transform in the loop body runs over three items
// Then the worker is called once per item with that item as `source`, and after the loop the
//   transform's field is the list of the three results
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_transform_in_a_loop_body_receives_each_item_once_and_exposes_results_as_a_list() {
    let (_dir, _clock, engine) = fresh();
    let transforms = Arc::new(ScriptedTransforms::default());
    engine.set_transform_runner(transforms.clone());
    for n in [1, 2, 3] {
        transforms.push_reply(TransformReply::Result(json!({"n": n})));
    }
    let flow = json!({
        "lang": 1, "kind": "workflow", "id": "loop-transform", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"a": {"type": "integer"}, "b": {"type": "integer"}, "c": {"type": "integer"}},
        "steps": [
            {"id": "guard", "if": "is_set(event.payload.items)",
             "then": [
                {"id": "each", "loop": {"over": "event.payload.items", "max": 3, "as": "item", "do": [
                    {"id": "shape", "transform": {
                        "program": "{'n': 1}",
                        "arguments": {"text": "item"},
                        "result": {"n": {"type": "integer"}}
                    }}
                ]}},
                {"id": "report", "output": {"a": "shape[0].n", "b": "shape[1].n", "c": "shape[2].n"}}
             ],
             "else": [{"id": "none", "output": {"a": "0", "b": "0", "c": "0"}}]}
        ]
    });
    propose(&engine, &flow, true).await;
    let run = started(
        engine
            .run_owner_note(
                "loop-transform",
                "r1",
                "note",
                Some(vec!["one".into(), "two".into(), "three".into()]),
            )
            .await
            .unwrap(),
    );
    assert_eq!(
        run.state.as_deref(),
        Some("succeeded"),
        "{:?}",
        engine.run(&run.run_id).unwrap()
    );
    let (_, outputs) = super::branch::route(&engine, &run.run_id);
    assert_eq!(output_of(&outputs, "a"), Some(json!(1)));
    assert_eq!(output_of(&outputs, "b"), Some(json!(2)));
    assert_eq!(output_of(&outputs, "c"), Some(json!(3)));
    assert_eq!(transforms.calls(), 3);
    let sources: Vec<Value> = transforms
        .requests()
        .into_iter()
        .map(|request| request.source)
        .collect();
    assert_eq!(
        sources,
        [
            json!({"text": "one"}),
            json!({"text": "two"}),
            json!({"text": "three"}),
        ]
    );
}

// Given a scripted decision port answering once per item
// When a decide step in the loop body runs over three items
// Then each item is decided once, the taken branch creates its task only for matching items, and
//   after the loop the decision is the list of the three answers
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_decide_in_a_loop_body_answers_per_item_and_exposes_decisions_as_a_list() {
    let (_dir, _clock, engine) = fresh();
    let models = Arc::new(ScriptedModels::default());
    for answer in [
        Decision::Answer(0),
        Decision::Answer(1),
        Decision::Answer(0),
    ] {
        models.push_decision(ModelCall {
            result: Ok(answer),
            usage: Usage::default(),
            elapsed: Duration::ZERO,
        });
    }
    engine.set_models(models.clone());
    let body = json!([{
        "id": "pick", "decide": {
            "question": "Keep it?",
            "arguments": {"text": "item"},
            "answers": {
                "a": [{"id": "chosen", "task": {"create": {
                    "assignee": "owner", "title": "item", "category": "notes", "data": {}}}}],
                "b": [],
                "unsure": []
            }
        }
    }]);
    let flow = json!({
        "lang": 1, "kind": "workflow", "id": "loop-decide", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"a": {"type": "string"}, "b": {"type": "string"}, "c": {"type": "string"}},
        "steps": [
            {"id": "guard", "if": "is_set(event.payload.items)",
             "then": [
                {"id": "each", "loop": {"over": "event.payload.items", "max": 3, "as": "item", "do": body}},
                {"id": "report", "output": {
                    "a": "pick[0].decision", "b": "pick[1].decision", "c": "pick[2].decision"
                }}
             ],
             "else": [{"id": "none", "output": {"a": "''", "b": "''", "c": "''"}}]}
        ]
    });
    propose(&engine, &flow, true).await;
    let run = started(
        engine
            .run_owner_note(
                "loop-decide",
                "r1",
                "note",
                Some(vec!["one".into(), "two".into(), "three".into()]),
            )
            .await
            .unwrap(),
    );
    assert_eq!(
        run.state.as_deref(),
        Some("succeeded"),
        "{:?}",
        engine.run(&run.run_id).unwrap()
    );
    let (_, outputs) = super::branch::route(&engine, &run.run_id);
    assert_eq!(output_of(&outputs, "a"), Some(json!("a")));
    assert_eq!(output_of(&outputs, "b"), Some(json!("b")));
    assert_eq!(output_of(&outputs, "c"), Some(json!("a")));
    assert_eq!(models.counts().0, 3);
    let states: Vec<String> = models
        .decision_requests()
        .into_iter()
        .map(|request| request.state)
        .collect();
    assert_eq!(
        states,
        [
            r#"{"text":"one"}"#.to_owned(),
            r#"{"text":"two"}"#.to_owned(),
            r#"{"text":"three"}"#.to_owned(),
        ]
    );
    let tasks = engine.tasks(&TaskQuery::default()).unwrap().items;
    let mut ids: Vec<String> = tasks.into_iter().map(|task| task.id).collect();
    ids.sort();
    assert_eq!(
        ids,
        [
            format!("run:{}:chosen:0", run.run_id),
            format!("run:{}:chosen:2", run.run_id),
        ]
    );
    assert_eq!(
        engine
            .task(&format!("run:{}:chosen:0", run.run_id))
            .unwrap()
            .unwrap()
            .item
            .title,
        "one"
    );
    assert_eq!(
        engine
            .task(&format!("run:{}:chosen:2", run.run_id))
            .unwrap()
            .unwrap()
            .item
            .title,
        "three"
    );
}

// Given a loop body running a transform then a decide per item, stopped after the transform
//   committed for item 2 and reopened on the same file
// When the run is driven to the end
// Then no step of item 1 or of item 2's first step runs again, each transform and decision is
//   called once per item, and each item creates its task once
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_loop_body_resumes_mid_iteration_without_repeating_committed_steps() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (dir, clock, engine) = fresh();
    let transforms = Arc::new(ScriptedTransforms::default());
    for n in [1, 2, 3] {
        transforms.push_reply(TransformReply::Result(json!({"n": n})));
    }
    engine.set_transform_runner(transforms.clone());
    let models = Arc::new(ScriptedModels::default());
    for _ in 0..3 {
        models.push_decision(ModelCall {
            result: Ok(Decision::Answer(0)),
            usage: Usage::default(),
            elapsed: Duration::ZERO,
        });
    }
    engine.set_models(models.clone());
    let body = json!([
        {"id": "shape", "transform": {
            "program": "{'n': 1}",
            "arguments": {"text": "item"},
            "result": {"n": {"type": "integer"}}
        }},
        {"id": "pick", "decide": {
            "question": "Keep it?",
            "arguments": {"text": "item"},
            "answers": {
                "a": [{"id": "chosen", "task": {"create": {
                    "assignee": "owner", "title": "str(shape.n)", "category": "notes", "data": {}}}}],
                "b": [],
                "unsure": []
            }
        }}
    ]);
    let flow = json!({
        "lang": 1, "kind": "workflow", "id": "loop-resume", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"first": {"type": "string"}},
        "steps": [
            {"id": "guard", "if": "is_set(event.payload.items)",
             "then": [
                {"id": "each", "loop": {"over": "event.payload.items", "max": 3, "as": "item", "do": body}},
                {"id": "report", "output": {"first": "pick[0].decision"}}
             ],
             "else": [{"id": "none", "output": {"first": "''"}}]}
        ]
    });
    propose(&engine, &flow, true).await;
    admit_items(
        &engine,
        &clock,
        "loop-resume",
        "r1",
        vec!["one".into(), "two".into(), "three".into()],
    )
    .await;
    let pick_visits = AtomicUsize::new(0);
    let stop = move |_: &str, node: &str| {
        if node == "pick" {
            pick_visits.fetch_add(1, Ordering::SeqCst) == 0
        } else {
            true
        }
    };
    assert_eq!(engine.drain_stopping(&stop).await.unwrap(), 0);
    let [run] = <[_; 1]>::try_from(engine.runs(&RunQuery::default()).unwrap().items).unwrap();
    assert_eq!(run.state, "running");
    assert_eq!(transforms.calls(), 2);
    assert_eq!(models.counts().0, 1);
    assert_eq!(engine.tasks(&TaskQuery::default()).unwrap().items.len(), 1);

    engine.close();
    clock.advance(Duration::from_secs(90));
    let engine = super::branch::reopen(&dir.path().join("engine.db"), &clock).await;
    engine.set_transform_runner(transforms.clone());
    engine.set_models(models.clone());
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    assert_eq!(
        engine.run(&run.id).unwrap().unwrap().item.state,
        "succeeded"
    );
    assert_eq!(transforms.calls(), 3);
    let sources: Vec<Value> = transforms
        .requests()
        .into_iter()
        .map(|request| request.source)
        .collect();
    assert_eq!(
        sources,
        [
            json!({"text": "one"}),
            json!({"text": "two"}),
            json!({"text": "three"}),
        ]
    );
    assert_eq!(models.counts().0, 3);
    let states: Vec<String> = models
        .decision_requests()
        .into_iter()
        .map(|request| request.state)
        .collect();
    assert_eq!(
        states,
        [
            r#"{"text":"one"}"#.to_owned(),
            r#"{"text":"two"}"#.to_owned(),
            r#"{"text":"three"}"#.to_owned(),
        ]
    );
    let (_, outputs) = super::branch::route(&engine, &run.id);
    assert_eq!(output_of(&outputs, "first"), Some(json!("a")));
    let tasks = engine.tasks(&TaskQuery::default()).unwrap().items;
    assert_eq!(tasks.len(), 3);
    for (iteration, title) in [(0, "1"), (1, "2"), (2, "3")] {
        let task = engine
            .task(&format!("run:{}:chosen:{iteration}", run.id))
            .unwrap()
            .unwrap();
        assert_eq!(task.item.title, title);
    }
}

/// A transform worker that advances the controlled clock while it "runs".
struct AdvancingTransforms {
    clock: ControlledClock,
    advance: Duration,
}

impl TransformRunner for AdvancingTransforms {
    fn available(&self) -> Result<(), String> {
        Ok(())
    }

    fn run(&self, _: TransformRequest) -> TransformReply {
        self.clock.advance(self.advance);
        TransformReply::Result(json!({"n": 1}))
    }
}

// Given a loop body of two transform steps, the first taking 35 seconds of the claim's 60-second
//   lease (past the 30-second renewal estimate) and the second another 35
// When the run is driven
// Then the claim is renewed before the second step and the run succeeds; without the renewal the
//   claim expires before that step's checkpoint and the run is lost
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_claim_is_renewed_before_a_later_step_of_a_loop_body() {
    let (_dir, clock, engine) = fresh();
    engine.set_transform_runner(Arc::new(AdvancingTransforms {
        clock: clock.clone(),
        advance: Duration::from_secs(35),
    }));
    let flow = json!({
        "lang": 1, "kind": "workflow", "id": "loop-lease", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 600},
        "outputs": {"done": {"type": "boolean"}},
        "steps": [
            {"id": "guard", "if": "is_set(event.payload.items)",
             "then": [
                {"id": "each", "loop": {"over": "event.payload.items", "max": 1, "as": "item", "do": [
                    {"id": "first", "transform": {
                        "program": "{'n': 1}",
                        "arguments": {"text": "item"},
                        "result": {"n": {"type": "integer"}}
                    }},
                    {"id": "second", "transform": {
                        "program": "{'n': 2}",
                        "arguments": {"text": "item"},
                        "result": {"n": {"type": "integer"}}
                    }}
                ]}},
                {"id": "report", "output": {"done": "True"}}
             ],
             "else": [{"id": "none", "output": {"done": "True"}}]}
        ]
    });
    propose(&engine, &flow, true).await;
    admit_items(&engine, &clock, "loop-lease", "r1", vec!["one".into()]).await;
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    let [run] = <[_; 1]>::try_from(engine.runs(&RunQuery::default()).unwrap().items).unwrap();
    assert_eq!(run.state, "succeeded");
    let (_, outputs) = super::branch::route(&engine, &run.id);
    assert_eq!(output_of(&outputs, "done"), Some(json!(true)));
}

/// The `ask` step used in a loop body: each option and the refusal create a task naming the item.
fn loop_ask_step() -> Value {
    json!({"id": "which", "ask": {
        "context": "item",
        "options": ["keep", "drop"],
        "on_answer": {
            "keep": [{"id": "kept", "task": {"create": {
                "assignee": "owner", "title": "item", "category": "keep", "data": {}}}}],
            "drop": [{"id": "dropped", "task": {"create": {
                "assignee": "owner", "title": "item", "category": "drop", "data": {}}}}]
        },
        "on_refused": [{"id": "refused", "task": {"create": {
            "assignee": "owner", "title": "item", "category": "refused", "data": {}}}}]
    }})
}

fn ask_loop_workflow(id: &str, body: Value) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 600},
        "outputs": {},
        "steps": [{"id": "guard", "if": "is_set(event.payload.items)",
            "then": [{"id": "each", "loop": {
                "over": "event.payload.items", "max": 3, "as": "item", "do": body
            }}],
            "else": []}]
    })
}

fn step_task(engine: &Engine, run_id: &str, node: &str, iteration: i64) -> TaskItem {
    engine
        .task(&format!("run:{run_id}:{node}:{iteration}"))
        .unwrap()
        .unwrap()
        .item
}

// Given an approved workflow whose loop body asks the owner on every item
// When a note with three items runs and the owner answers each card in turn
// Then the run waits on one pending card per iteration, answering resumes it to the next
//   iteration's card, and the three tasks match the answers given
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ask_in_a_loop_body_waits_on_each_iteration_card_in_order() {
    let (_dir, _clock, engine) = fresh();
    let id = super::ask::approved(
        &engine,
        &ask_loop_workflow("loop-ask", json!([loop_ask_step()])),
    )
    .await;
    let run = started(
        engine
            .run_owner_note(
                &id,
                "r1",
                "note",
                Some(vec!["one".into(), "two".into(), "three".into()]),
            )
            .await
            .unwrap(),
    );
    assert_eq!(run.state.as_deref(), Some("waiting"));
    let card = super::ask::pending_card(&engine, &run.run_id).await;
    assert_eq!(
        card.subject,
        assistant_api::web::CardSubject::Step {
            run_id: run.run_id.clone(),
            node_id: "which".into(),
            iteration: 0,
        }
    );
    assert_eq!(card.request["context"], "one");
    assert_eq!(super::ask::step_cards(&engine), 1);

    for (iteration, option, expected_node, expected_title) in [
        (0, "keep", "kept", "one"),
        (1, "drop", "dropped", "two"),
        (2, "keep", "kept", "three"),
    ] {
        let card = super::ask::pending_card(&engine, &run.run_id).await;
        assert_eq!(
            card.subject,
            assistant_api::web::CardSubject::Step {
                run_id: run.run_id.clone(),
                node_id: "which".into(),
                iteration: iteration as u64,
            }
        );
        assert_eq!(card.request["context"], expected_title);
        let answered = engine
            .answer_card(&card.id, &card.binding, option, Surface::Web)
            .await
            .unwrap();
        assert!(
            matches!(answered, crate::CardAnswered::Answered(_)),
            "{answered:?}"
        );
        let finished = engine.drain_runs().await.unwrap();
        assert_eq!(finished, u64::from(iteration == 2), "iteration {iteration}");
        let task = step_task(&engine, &run.run_id, expected_node, iteration);
        assert_eq!(task.title, expected_title);
        assert_eq!(
            super::ask::step_cards(&engine),
            (iteration as usize + 2).min(3)
        );
        if iteration < 2 {
            assert_eq!(super::ask::run_state(&engine, &run.run_id), "waiting");
        }
    }
    assert_eq!(super::ask::run_state(&engine, &run.run_id), "succeeded");
    assert_eq!(engine.tasks(&TaskQuery::default()).unwrap().items.len(), 3);
    assert_eq!(step_task(&engine, &run.run_id, "kept", 0).category, "keep");
    assert_eq!(
        step_task(&engine, &run.run_id, "dropped", 1).category,
        "drop"
    );
    assert_eq!(step_task(&engine, &run.run_id, "kept", 2).category, "keep");
}

// Given a loop body asking on every item, a run waiting on iteration 1's card and the engine
//   closed and reopened on the same file
// When the card is read and answered after the reopen
// Then the same card is the only pending one, no iteration 0 step ran again, and answering it
//   continues at iteration 1
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_loop_ask_waiting_on_an_iteration_card_survives_a_reopen() {
    let (dir, clock, engine) = fresh();
    let id = super::ask::approved(
        &engine,
        &ask_loop_workflow("loop-ask", json!([loop_ask_step()])),
    )
    .await;
    let run = started(
        engine
            .run_owner_note(
                &id,
                "r1",
                "note",
                Some(vec!["one".into(), "two".into(), "three".into()]),
            )
            .await
            .unwrap(),
    );
    let card0 = super::ask::pending_card(&engine, &run.run_id).await;
    engine
        .answer_card(&card0.id, &card0.binding, "keep", Surface::Web)
        .await
        .unwrap();
    assert_eq!(engine.drain_runs().await.unwrap(), 0);
    let card1 = super::ask::pending_card(&engine, &run.run_id).await;
    assert_eq!(
        card1.subject,
        assistant_api::web::CardSubject::Step {
            run_id: run.run_id.clone(),
            node_id: "which".into(),
            iteration: 1,
        }
    );
    assert_eq!(engine.tasks(&TaskQuery::default()).unwrap().items.len(), 1);
    engine.close();

    let engine = super::open(&dir.path().join("engine.db"), &clock);
    let same = super::ask::pending_card(&engine, &run.run_id).await;
    assert_eq!(same.id, card1.id);
    assert_eq!(same.subject, card1.subject);
    assert_eq!(super::ask::step_cards(&engine), 2);
    assert_eq!(engine.tasks(&TaskQuery::default()).unwrap().items.len(), 1);
    assert_eq!(step_task(&engine, &run.run_id, "kept", 0).title, "one");

    engine
        .answer_card(&same.id, &same.binding, "drop", Surface::Web)
        .await
        .unwrap();
    assert_eq!(engine.drain_runs().await.unwrap(), 0);
    let card2 = super::ask::pending_card(&engine, &run.run_id).await;
    assert_eq!(
        card2.subject,
        assistant_api::web::CardSubject::Step {
            run_id: run.run_id.clone(),
            node_id: "which".into(),
            iteration: 2,
        }
    );
    assert_eq!(step_task(&engine, &run.run_id, "dropped", 1).title, "two");
    engine
        .answer_card(&card2.id, &card2.binding, "keep", Surface::Web)
        .await
        .unwrap();
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    assert_eq!(super::ask::run_state(&engine, &run.run_id), "succeeded");
    assert_eq!(engine.tasks(&TaskQuery::default()).unwrap().items.len(), 3);
}

// Given a run waiting on iteration 1's card after iteration 0's card was answered
// When an answer is submitted again with iteration 0's card id and binding
// Then it is refused as already answered, iteration 1's card is still the only pending one, and
//   its own answer continues the loop
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_to_an_older_card_never_answers_the_next_iteration() {
    let (_dir, _clock, engine) = fresh();
    let id = super::ask::approved(
        &engine,
        &ask_loop_workflow("loop-ask", json!([loop_ask_step()])),
    )
    .await;
    let run = started(
        engine
            .run_owner_note(
                &id,
                "r1",
                "note",
                Some(vec!["one".into(), "two".into(), "three".into()]),
            )
            .await
            .unwrap(),
    );
    let card0 = super::ask::pending_card(&engine, &run.run_id).await;
    engine
        .answer_card(&card0.id, &card0.binding, "keep", Surface::Web)
        .await
        .unwrap();
    assert_eq!(engine.drain_runs().await.unwrap(), 0);
    let card1 = super::ask::pending_card(&engine, &run.run_id).await;
    assert_eq!(
        card1.subject,
        assistant_api::web::CardSubject::Step {
            run_id: run.run_id.clone(),
            node_id: "which".into(),
            iteration: 1,
        }
    );
    let stale = engine
        .answer_card(&card0.id, &card0.binding, "drop", Surface::Web)
        .await
        .unwrap();
    assert!(
        matches!(stale, crate::CardAnswered::NotPending(_)),
        "{stale:?}"
    );
    let still = super::ask::pending_card(&engine, &run.run_id).await;
    assert_eq!(still.id, card1.id);
    assert_eq!(still.subject, card1.subject);
    assert_eq!(super::ask::step_cards(&engine), 2);
    assert_eq!(engine.tasks(&TaskQuery::default()).unwrap().items.len(), 1);
    assert_eq!(engine.drain_runs().await.unwrap(), 0);
    let still = super::ask::pending_card(&engine, &run.run_id).await;
    assert_eq!(still.id, card1.id);
    assert_eq!(super::ask::run_state(&engine, &run.run_id), "waiting");

    engine
        .answer_card(&card1.id, &card1.binding, "drop", Surface::Web)
        .await
        .unwrap();
    assert_eq!(engine.drain_runs().await.unwrap(), 0);
    let card2 = super::ask::pending_card(&engine, &run.run_id).await;
    engine
        .answer_card(&card2.id, &card2.binding, "keep", Surface::Web)
        .await
        .unwrap();
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    assert_eq!(super::ask::run_state(&engine, &run.run_id), "succeeded");
    assert_eq!(step_task(&engine, &run.run_id, "kept", 0).title, "one");
    assert_eq!(step_task(&engine, &run.run_id, "dropped", 1).title, "two");
    assert_eq!(step_task(&engine, &run.run_id, "kept", 2).title, "three");
    assert_eq!(engine.tasks(&TaskQuery::default()).unwrap().items.len(), 3);
}

// Given a run waiting on iteration 1's card of a loop over three items
// When iteration 1's card is refused
// Then its item takes the `on_refused` branch alone and the loop goes on to iteration 2's card
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refusing_a_loop_iterations_card_takes_on_refused_and_continues_the_loop() {
    let (_dir, _clock, engine) = fresh();
    let id = super::ask::approved(
        &engine,
        &ask_loop_workflow("loop-ask", json!([loop_ask_step()])),
    )
    .await;
    let run = started(
        engine
            .run_owner_note(
                &id,
                "r1",
                "note",
                Some(vec!["one".into(), "two".into(), "three".into()]),
            )
            .await
            .unwrap(),
    );
    let card0 = super::ask::pending_card(&engine, &run.run_id).await;
    engine
        .answer_card(&card0.id, &card0.binding, "keep", Surface::Web)
        .await
        .unwrap();
    assert_eq!(engine.drain_runs().await.unwrap(), 0);
    let card1 = super::ask::pending_card(&engine, &run.run_id).await;
    let refused = engine
        .answer_card(&card1.id, &card1.binding, "refuse", Surface::Web)
        .await
        .unwrap();
    assert!(
        matches!(refused, crate::CardAnswered::Answered(_)),
        "{refused:?}"
    );
    assert_eq!(engine.drain_runs().await.unwrap(), 0);
    let card2 = super::ask::pending_card(&engine, &run.run_id).await;
    assert_eq!(
        card2.subject,
        assistant_api::web::CardSubject::Step {
            run_id: run.run_id.clone(),
            node_id: "which".into(),
            iteration: 2,
        }
    );
    assert_eq!(engine.tasks(&TaskQuery::default()).unwrap().items.len(), 2);
    assert_eq!(step_task(&engine, &run.run_id, "kept", 0).title, "one");
    assert_eq!(step_task(&engine, &run.run_id, "refused", 1).title, "two");
    engine
        .answer_card(&card2.id, &card2.binding, "keep", Surface::Web)
        .await
        .unwrap();
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    assert_eq!(super::ask::run_state(&engine, &run.run_id), "succeeded");
    assert_eq!(engine.tasks(&TaskQuery::default()).unwrap().items.len(), 3);
    assert_eq!(step_task(&engine, &run.run_id, "kept", 2).title, "three");
}

// Given a run waiting on iteration 1's card of a loop over three items
// When iteration 1's card expires on the controlled clock and the engine drains
// Then its item takes the `on_refused` branch alone and the loop goes on to iteration 2's card
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_expired_loop_iterations_card_takes_on_refused_and_continues_the_loop() {
    let (_dir, clock, engine) = fresh();
    let id = super::ask::approved(
        &engine,
        &ask_loop_workflow("loop-ask", json!([loop_ask_step()])),
    )
    .await;
    let run = started(
        engine
            .run_owner_note(
                &id,
                "r1",
                "note",
                Some(vec!["one".into(), "two".into(), "three".into()]),
            )
            .await
            .unwrap(),
    );
    let card0 = super::ask::pending_card(&engine, &run.run_id).await;
    engine
        .answer_card(&card0.id, &card0.binding, "keep", Surface::Web)
        .await
        .unwrap();
    assert_eq!(engine.drain_runs().await.unwrap(), 0);
    let card1 = super::ask::pending_card(&engine, &run.run_id).await;
    clock.advance(crate::cards::CARD_LIFETIME + Duration::from_secs(1));
    assert_eq!(engine.drain_runs().await.unwrap(), 0);
    assert_eq!(engine.card(&card1.id).unwrap().unwrap().state, "expired");
    let card2 = super::ask::pending_card(&engine, &run.run_id).await;
    assert_ne!(card2.id, card1.id);
    assert_eq!(
        card2.subject,
        assistant_api::web::CardSubject::Step {
            run_id: run.run_id.clone(),
            node_id: "which".into(),
            iteration: 2,
        }
    );
    assert_eq!(engine.tasks(&TaskQuery::default()).unwrap().items.len(), 2);
    assert_eq!(step_task(&engine, &run.run_id, "kept", 0).title, "one");
    assert_eq!(step_task(&engine, &run.run_id, "refused", 1).title, "two");
    engine
        .answer_card(&card2.id, &card2.binding, "keep", Surface::Web)
        .await
        .unwrap();
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    assert_eq!(super::ask::run_state(&engine, &run.run_id), "succeeded");
    assert_eq!(engine.tasks(&TaskQuery::default()).unwrap().items.len(), 3);
    assert_eq!(step_task(&engine, &run.run_id, "kept", 2).title, "three");
}

// Given a loop body whose `ask` sits in an `if` branch reached only when the item says `ask`
// When a run sends mixed items and another run sends none matching
// Then only the matching item's iteration asks (one card for iteration 1) and creates its task,
//   and the second run finishes without asking
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ask_inside_an_if_branch_of_a_loop_body_is_reached_only_for_matching_items() {
    let (_dir, _clock, engine) = fresh();
    let body = json!([{
        "id": "gate", "if": "item == 'ask'",
        "then": [loop_ask_step()], "else": []
    }]);
    let id = super::ask::approved(&engine, &ask_loop_workflow("loop-ask-if", body)).await;
    let run = started(
        engine
            .run_owner_note(
                &id,
                "r1",
                "note",
                Some(vec!["no-one".into(), "ask".into(), "no-two".into()]),
            )
            .await
            .unwrap(),
    );
    assert_eq!(run.state.as_deref(), Some("waiting"));
    let card = super::ask::pending_card(&engine, &run.run_id).await;
    assert_eq!(card.request["context"], "ask");
    assert_eq!(
        card.subject,
        assistant_api::web::CardSubject::Step {
            run_id: run.run_id.clone(),
            node_id: "which".into(),
            iteration: 1,
        }
    );
    assert_eq!(super::ask::step_cards(&engine), 1);
    engine
        .answer_card(&card.id, &card.binding, "keep", Surface::Web)
        .await
        .unwrap();
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    assert_eq!(super::ask::run_state(&engine, &run.run_id), "succeeded");
    assert_eq!(engine.tasks(&TaskQuery::default()).unwrap().items.len(), 1);
    assert_eq!(step_task(&engine, &run.run_id, "kept", 1).title, "ask");

    let quiet = started(
        engine
            .run_owner_note(
                &id,
                "r2",
                "note",
                Some(vec!["a".into(), "b".into(), "c".into()]),
            )
            .await
            .unwrap(),
    );
    assert_eq!(quiet.state.as_deref(), Some("succeeded"));
    assert_eq!(super::ask::step_cards(&engine), 1);
    assert_eq!(engine.tasks(&TaskQuery::default()).unwrap().items.len(), 1);
}
