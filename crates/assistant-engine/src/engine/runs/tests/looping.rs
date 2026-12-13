use super::branch::{fresh, started};
use super::*;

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
    assert!(sentence.contains("event.payload.items"));
    assert!(sentence.contains("maximum 3"));
    assert!(sentence.contains("tâche"));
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
