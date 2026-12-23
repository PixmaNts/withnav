//! Workflows that call an MCP tool through the host's port, run through the owner's notes.

use std::sync::Mutex;

use super::branch::{fresh, reopen, route, started};
use super::*;
use crate::Permit;
use crate::ports::actuator::{Actuator, ActuatorFuture, EffectClass, EffectOutcome};
use crate::ports::tools::{PersonaTools, ToolAnswer, ToolDescription, ToolFailure, ToolRequest};

/// A host offering the Budget persona one tool, `catalogue/stock`, whose answer depends on the
/// `item` it is asked about: `lampe` is in stock, `table` is not, `refuse` is withheld by the
/// host before any call (no allow rule), `outage` finds the server unreachable, `doubt` leaves
/// the outcome unknown. Every request is recorded; only
/// the ones a server would have received count as sent.
#[derive(Default)]
struct Catalogue {
    requests: Mutex<Vec<ToolRequest>>,
    sent: Mutex<usize>,
    clock: Option<ControlledClock>,
}

impl Actuator for Catalogue {
    type Request = ToolRequest;
    type Response = ToolAnswer;
    type Error = ToolFailure;

    fn effect_class(&self, _: &ToolRequest) -> EffectClass {
        EffectClass::NonIdempotent
    }

    fn perform(
        &self,
        _permit: Permit,
        request: ToolRequest,
    ) -> ActuatorFuture<'_, ToolAnswer, ToolFailure> {
        Box::pin(async move {
            let item = request
                .arguments
                .get("item")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let is_search = request.name == "search";
            self.requests.lock().unwrap().push(request);
            if let Some(clock) = &self.clock {
                clock.advance(Duration::from_secs(35));
            }
            if item == "refuse" {
                return EffectOutcome::Failed(ToolFailure::Refused("no allow rule".into()));
            }
            if item == "outage" {
                return EffectOutcome::Failed(ToolFailure::Unavailable(
                    "the MCP server is not connected".into(),
                ));
            }
            *self.sent.lock().unwrap() += 1;
            let structured = if is_search {
                json!({"offers": [
                    {"title": "lampe", "url": "https://shop/lampe", "price": 12.5, "token": "tok-1"},
                    {"title": "table", "url": "https://shop/table", "price": 24, "token": "tok-2"},
                    {"title": "chaise", "url": "https://shop/chaise", "price": 40, "token": "tok-3"}
                ]})
            } else {
                match item.as_str() {
                    "doubt" => return EffectOutcome::InDoubt,
                    "lampe" => json!({"in_stock": true, "label": "Lampe en stock", "extra": "x"}),
                    "carton" => json!({"in_stock": "yes", "label": "?"}),
                    "offers" => json!({"offers": [
                        {"title": "Lampe", "url": "https://shop/lampe", "price": 12.5, "token": "tok-1"},
                        {"title": "Table", "url": "https://shop/table", "price": 99,
                         "note": "deux places", "token": "tok-2"}
                    ]}),
                    "optional" => json!({"offers": [
                        {"title": "Chaise", "url": "https://shop/chaise", "price": 40}
                    ]}),
                    "missing" => {
                        json!({"offers": [{"title": "Lampe", "url": "https://shop/lampe"}]})
                    }
                    "wronglist" => json!({"offers": "not a list"}),
                    "wrongtitle" => json!({"offers": [
                        {"title": {"nested": true}, "url": "https://shop/lampe", "price": 12.5}
                    ]}),
                    "big" => json!({"offers": [
                        {"title": "x".repeat(70_000), "url": "https://shop/big", "price": 1}
                    ]}),
                    "bigextra" => json!({"offers": [
                        {"title": "Lampe", "url": "https://shop/lampe", "price": 12.5,
                         "token": "x".repeat(70_000)}
                    ]}),
                    _ => json!({"in_stock": false, "label": "Rupture"}),
                }
            };
            EffectOutcome::Succeeded(ToolAnswer {
                structured: Some(structured),
                is_error: false,
            })
        })
    }
}

impl PersonaTools for Catalogue {
    fn describe(&self, persona: &str, server: &str, name: &str) -> Option<ToolDescription> {
        (persona == "budget"
            && server == "catalogue"
            && (name == "stock" || name == "notify" || name == "search"))
            .then(|| ToolDescription {
                input_schema: (name == "stock").then(|| {
                    json!({
                        "type": "object", "properties": {"item": {"type": "string"}},
                        "required": ["item"], "additionalProperties": false
                    })
                }),
            })
    }
}

impl Catalogue {
    fn sent(&self) -> usize {
        *self.sent.lock().unwrap()
    }

    fn items(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.arguments["item"].as_str().unwrap().to_owned())
            .collect()
    }

    /// The `item` argument of every request sent to `name`, in order.
    fn calls_to(&self, name: &str) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.name == name)
            .map(|r| r.arguments["item"].as_str().unwrap().to_owned())
            .collect()
    }
}

/// A workflow on the owner's notes that asks the catalogue about the note's text, branches on
/// the answer and writes its label.
fn stock_workflow(id: &str) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"available": {"type": "boolean"}, "label": {"type": "string"}},
        "steps": [
            {"id": "stock", "tool": {"server": "catalogue", "name": "stock",
                "arguments": {"item": "event.payload.text"},
                "result": {"in_stock": {"type": "boolean"}, "label": {"type": "string"}}}},
            {"id": "check", "if": "stock.in_stock",
             "then": [{"id": "yes", "output": {"available": "True"}}],
             "else": [{"id": "no", "output": {"available": "False"}}]},
            {"id": "say", "output": {"label": "stock.label"}}
        ]
    })
}

fn with_tools(engine: &Engine) -> Arc<Catalogue> {
    let tools = Arc::new(Catalogue::default());
    engine.set_tools(tools.clone());
    tools
}

fn with_slow_tools(engine: &Engine, clock: &ControlledClock) -> Arc<Catalogue> {
    let tools = Arc::new(Catalogue {
        clock: Some(clock.clone()),
        ..Catalogue::default()
    });
    engine.set_tools(tools.clone());
    tools
}

/// A loop over the note's items whose body is the single catalogue `stock` call.
fn loop_tool_workflow(id: &str, max: u64) -> Value {
    let body = json!([loop_stock_step("stock")]);
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 600},
        "outputs": {},
        "steps": [{"id": "guard", "if": "is_set(event.payload.items)",
            "then": [{"id": "each", "loop": {
                "over": "event.payload.items", "max": max, "as": "item", "do": body
            }}],
            "else": []}]
    })
}

/// Admit an owner's note with `items` for `workflow` without driving its run.
async fn admit_items(
    engine: &Engine,
    clock: &ControlledClock,
    workflow: &str,
    reference: &str,
    items: &[&str],
) {
    engine.install_owner_note().await.unwrap();
    let items: Vec<String> = items.iter().map(|item| (*item).to_owned()).collect();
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

fn text(engine: &Engine, sql: &'static str) -> String {
    engine.store.text_for_test(sql).unwrap_or_default()
}

/// One catalogue `stock` call in a loop body, its `item` argument bound to the loop variable.
fn loop_stock_step(id: &str) -> Value {
    json!({"id": id, "tool": {"server": "catalogue", "name": "stock",
        "arguments": {"item": "item"},
        "result": {"in_stock": {"type": "boolean"}, "label": {"type": "string"}}}})
}

fn output_of(outputs: &[(String, Value)], name: &str) -> Option<Value> {
    outputs
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.clone())
}

// Given the catalogue tool granted to Budget, and its workflow proposed
// When the card is read, then approved, and notes about a lamp and a table are sent
// Then the card's rights add the tool's right and its sentence calls it; approval grants that version
//   the call; each note calls the tool once with the note as its argument, and the real answer
//   picks the branch and the label: the lamp is available, the table is not; only the declared
//   fields of the answer are stored
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tool_answer_picks_the_branch_and_the_output() {
    let (_dir, _clock, engine) = fresh();
    let tools = with_tools(&engine);
    let Proposal::Proposed { card, .. } = engine
        .propose_workflow(serde_json::to_vec(&stock_workflow("stock")).unwrap())
        .await
        .unwrap()
    else {
        panic!("the tool workflow is refused");
    };
    let change = card.change.as_ref().unwrap();
    assert_eq!(
        change.rights_delta,
        json!({"added": ["mcp:catalogue/stock"], "removed": []})
    );
    assert!(
        change
            .sentence
            .contains("appelle l’outil stock de catalogue"),
        "{}",
        change.sentence
    );
    engine
        .answer_card(&card.id, &card.binding, "approve", Surface::Web)
        .await
        .unwrap();
    assert_eq!(
        text(
            &engine,
            "SELECT target_id || ' ' || right_name || ' v' || definition_version FROM grant_right WHERE holder_id='stock' AND revoked_at IS NULL"
        ),
        "catalogue/stock call v1"
    );
    for (reference, item, available, label, branch) in [
        ("S-1", "lampe", true, "Lampe en stock", "yes"),
        ("S-2", "table", false, "Rupture", "no"),
    ] {
        let run = started(
            engine
                .run_owner_note("stock", reference, item, None)
                .await
                .unwrap(),
        );
        assert_eq!(run.state.as_deref(), Some("succeeded"), "{item}");
        let (path, outputs) = route(&engine, &run.run_id);
        assert_eq!(path, ["stock", "check", branch, "say"]);
        assert_eq!(
            outputs,
            [
                ("available".to_owned(), json!(available)),
                ("label".to_owned(), json!(label))
            ]
        );
    }
    assert_eq!(tools.items(), ["lampe", "table"]);
    assert_eq!(tools.sent(), 2);
    let first = tools.requests.lock().unwrap()[0].clone();
    assert_eq!(
        (
            first.persona.as_str(),
            first.server.as_str(),
            first.name.as_str()
        ),
        ("budget", "catalogue", "stock")
    );
    assert!(first.requester.starts_with("event:") && !first.timeout.is_zero());
    assert_eq!(
        text(
            &engine,
            "SELECT result FROM node_result WHERE node_id='stock' ORDER BY rowid LIMIT 1"
        ),
        r#"{"in_stock":true,"label":"Lampe en stock"}"#
    );
    assert_eq!(
        text(
            &engine,
            "SELECT group_concat(state || '/' || effect_class) FROM effect"
        ),
        "sent/non_idempotent,sent/non_idempotent"
    );
}

// Given a home whose host gives no tools, or describes no such tool, or an argument whose type
//   is not the tool's
// When the workflow is proposed
// Then it is refused before any card, with nothing stored
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tool_the_persona_cannot_call_is_refused_before_any_card() {
    let (_dir, _clock, engine) = fresh();
    engine.install_owner_note().await.unwrap();
    let codes = |proposal: Proposal| match proposal {
        Proposal::Invalid(errors) => errors.into_iter().map(|e| e.code).collect::<Vec<_>>(),
        other => panic!("accepted: {other:?}"),
    };
    let propose = |workflow: Value| {
        let engine = engine.clone();
        async move {
            codes(
                engine
                    .propose_workflow(serde_json::to_vec(&workflow).unwrap())
                    .await
                    .unwrap(),
            )
        }
    };
    assert!(
        propose(stock_workflow("a"))
            .await
            .contains(&"unavailable_tool".to_owned())
    );
    with_tools(&engine);
    let mut other = stock_workflow("b");
    other["steps"][0]["tool"]["name"] = json!("prices");
    assert!(
        propose(other)
            .await
            .contains(&"unavailable_tool".to_owned())
    );
    let mut typed = stock_workflow("c");
    typed["steps"][0]["tool"]["arguments"]["item"] = json!("len(event.payload.text)");
    assert!(
        propose(typed)
            .await
            .contains(&"tool_argument_type".to_owned())
    );
    let mut extra = stock_workflow("d");
    extra["steps"][0]["tool"]["arguments"]["colour"] = json!("'red'");
    assert!(
        propose(extra)
            .await
            .contains(&"unknown_tool_argument".to_owned())
    );
    assert_eq!(
        text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM card"),
        "0"
    );
}

// Given the approved catalogue workflow
// When the host refuses a call, the answer lacks the declared result, and the version's right
//   to call the tool is revoked before a third note
// Then each run fails at the tool step with nothing stored for it: the refusal and the bad
//   answer are recorded on their effects; the revoked right stops the run before the host is
//   asked, with no effect at all
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_or_unusable_call_fails_the_run_visibly() {
    let (_dir, _clock, engine) = fresh();
    let tools = with_tools(&engine);
    propose(&engine, &stock_workflow("stock"), true).await;
    for (reference, item) in [("R-1", "refuse"), ("R-2", "carton")] {
        let run = started(
            engine
                .run_owner_note("stock", reference, item, None)
                .await
                .unwrap(),
        );
        assert_eq!(run.state.as_deref(), Some("failed"), "{item}");
        let (path, outputs) = route(&engine, &run.run_id);
        assert!(path.is_empty() && outputs.is_empty(), "{item}: {path:?}");
    }
    assert_eq!(
        text(
            &engine,
            "SELECT group_concat(state || ':' || outcome, ' | ') FROM (SELECT * FROM effect ORDER BY rowid)"
        ),
        "refused:no allow rule | sent:the answer does not hold the declared result"
    );
    assert_eq!(tools.sent(), 1, "the refused call reached no server");
    engine
        .store
        .execute_batch_for_test(
            "UPDATE grant_right SET revoked_at=1 WHERE holder_id='stock';".into(),
        )
        .await;
    let run = started(
        engine
            .run_owner_note("stock", "R-3", "lampe", None)
            .await
            .unwrap(),
    );
    assert_eq!(run.state.as_deref(), Some("failed"));
    assert_eq!(
        tools.items(),
        ["refuse", "carton"],
        "the host was not asked"
    );
    assert_eq!(
        text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM effect"),
        "2"
    );
}

/// A workflow whose tool step declares `offers`, a list of objects with required `title`, `url`,
/// `price` and optional `note`, and whose output counts the offers.
fn offers_workflow(id: &str) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"count": {"type": "integer"}},
        "steps": [
            {"id": "search", "tool": {"server": "catalogue", "name": "stock",
                "arguments": {"item": "event.payload.text"},
                "result": {"offers": {"type": "array", "items": {
                    "type": "object", "required": ["title", "url", "price"],
                    "properties": {
                        "title": {"type": "string"}, "url": {"type": "string"},
                        "price": {"type": "number"}, "note": {"type": "string"}
                    }
                }}}}},
            {"id": "out", "output": {"count": "len(search.offers)"}}
        ]
    })
}

// Given the offers workflow and a tool answer whose offers carry undeclared `token` properties
// When the note runs
// Then the run succeeds and the stored result is exactly the declared shape, with no `token`
//   anywhere and the optional `note` kept only where the answer had it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tool_result_projects_nested_objects_and_drops_undeclared_properties() {
    let (_dir, _clock, engine) = fresh();
    let tools = with_tools(&engine);
    propose(&engine, &offers_workflow("offers"), true).await;
    let run = started(
        engine
            .run_owner_note("offers", "O-1", "offers", None)
            .await
            .unwrap(),
    );
    assert_eq!(
        run.state.as_deref(),
        Some("succeeded"),
        "{:?}",
        engine.run(&run.run_id).unwrap()
    );
    assert_eq!(tools.sent(), 1);
    let stored: Value = serde_json::from_str(&text(
        &engine,
        "SELECT result FROM node_result WHERE node_id='search' ORDER BY rowid LIMIT 1",
    ))
    .unwrap();
    assert_eq!(
        stored,
        json!({"offers": [
            {"title": "Lampe", "url": "https://shop/lampe", "price": 12.5},
            {"title": "Table", "url": "https://shop/table", "price": 99, "note": "deux places"}
        ]})
    );
    assert!(!stored.to_string().contains("token"));
}

// Given the offers workflow and an answer whose first element omits the optional `note`
// When the note runs
// Then the run succeeds and the stored offer has no `note` key
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tool_result_accepts_a_missing_optional_property_and_omits_it() {
    let (_dir, _clock, engine) = fresh();
    with_tools(&engine);
    propose(&engine, &offers_workflow("offers"), true).await;
    let run = started(
        engine
            .run_owner_note("offers", "O-2", "optional", None)
            .await
            .unwrap(),
    );
    assert_eq!(run.state.as_deref(), Some("succeeded"));
    let stored: Value = serde_json::from_str(&text(
        &engine,
        "SELECT result FROM node_result WHERE node_id='search' ORDER BY rowid LIMIT 1",
    ))
    .unwrap();
    assert_eq!(
        stored,
        json!({"offers": [{"title": "Chaise", "url": "https://shop/chaise", "price": 40}]})
    );
}

// Given the offers workflow
// When the tool answers an element missing a required property, a string where the list is
//   declared, or an object where an element's string is declared
// Then each run fails as an invalid answer, the port was sent exactly once and a later drain
//   sends nothing again
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tool_result_outside_the_declared_shape_fails_and_is_never_resent() {
    for item in ["missing", "wronglist", "wrongtitle"] {
        let (_dir, _clock, engine) = fresh();
        let tools = with_tools(&engine);
        propose(&engine, &offers_workflow("offers"), true).await;
        let run = started(
            engine
                .run_owner_note("offers", "O-bad", item, None)
                .await
                .unwrap(),
        );
        assert_eq!(run.state.as_deref(), Some("failed"), "{item}");
        assert_eq!(tools.sent(), 1, "{item}");
        assert_eq!(tools.items(), vec![item.to_owned()], "{item}");
        assert_eq!(
            text(
                &engine,
                "SELECT group_concat(state || ':' || outcome) FROM effect"
            ),
            "sent:the answer does not hold the declared result",
            "{item}"
        );
        engine.drain_runs().await.unwrap();
        assert_eq!(tools.sent(), 1, "{item} was resent after a drain");
        assert_eq!(tools.items().len(), 1, "{item}");
    }
}

// Given the offers workflow and two answers: one whose declared projection exceeds 64 KiB, and
//   one over 64 KiB only because of an undeclared token
// When each note runs
// Then the first fails the step and the second succeeds, storing only the small declared shape
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tool_result_bound_measures_the_projection_before_storing() {
    let (_dir, _clock, engine) = fresh();
    let tools = with_tools(&engine);
    propose(&engine, &offers_workflow("offers"), true).await;
    let big = started(
        engine
            .run_owner_note("offers", "O-big", "big", None)
            .await
            .unwrap(),
    );
    assert_eq!(big.state.as_deref(), Some("failed"));
    assert_eq!(tools.sent(), 1);

    let extra = started(
        engine
            .run_owner_note("offers", "O-extra", "bigextra", None)
            .await
            .unwrap(),
    );
    assert_eq!(
        extra.state.as_deref(),
        Some("succeeded"),
        "{:?}",
        engine.run(&extra.run_id).unwrap()
    );
    let stored = text(
        &engine,
        "SELECT result FROM node_result WHERE node_id='search' AND run_id=(SELECT id FROM run WHERE state='succeeded' ORDER BY rowid DESC LIMIT 1) ORDER BY rowid LIMIT 1",
    );
    assert!(stored.len() < 64 * 1024, "stored projection is small");
    assert!(!stored.contains("token"));
    let stored: Value = serde_json::from_str(&stored).unwrap();
    assert_eq!(
        stored,
        json!({"offers": [{"title": "Lampe", "url": "https://shop/lampe", "price": 12.5}]})
    );
}

/// Admit an owner's note with `text` for `workflow` without driving its run.
async fn admit(
    engine: &Engine,
    clock: &ControlledClock,
    workflow: &str,
    reference: &str,
    text: &str,
) {
    engine.install_owner_note().await.unwrap();
    let bytes =
        crate::notes::event(workflow, reference, text, None, "2026-12-09T09:00:00Z").unwrap();
    let event = ParsedEvent::parse(&bytes).unwrap();
    engine
        .store
        .admit_owner_note(event, workflow.to_owned(), Arc::new(clock.clone()))
        .await
        .unwrap();
}

// Given the approved catalogue workflow and a note admitted, and a process that stops right
//   after the tool's answer was committed, before the step that reads it
// When the engine is reopened after the claim's lease expired and drains again
// Then the run goes on from the committed answer and succeeds: the tool was called once
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_stopped_after_a_committed_answer_never_calls_again() {
    let (dir, clock, engine) = fresh();
    let tools = with_tools(&engine);
    propose(&engine, &stock_workflow("stock"), true).await;
    admit(&engine, &clock, "stock", "C-1", "lampe").await;
    let stop = |_: &str, step: &str| step != "check";
    assert_eq!(engine.drain_stopping(&stop).await.unwrap(), 0);
    let [run] = <[_; 1]>::try_from(engine.runs(&RunQuery::default()).unwrap().items).unwrap();
    assert_eq!(route(&engine, &run.id).0, ["stock"]);
    engine.close();

    clock.advance(Duration::from_secs(90));
    let engine = reopen(&dir.path().join("engine.db"), &clock).await;
    engine.set_tools(tools.clone());
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    assert_eq!(
        engine.run(&run.id).unwrap().unwrap().item.state,
        "succeeded"
    );
    let (path, outputs) = route(&engine, &run.id);
    assert_eq!(path, ["stock", "check", "yes", "say"]);
    assert_eq!(outputs[1], ("label".to_owned(), json!("Lampe en stock")));
    assert_eq!(tools.items(), ["lampe"]);
}

// Given the approved catalogue workflow
// When a call's outcome is unknown, and when a process stopped after recording a call as
//   dispatching and before its answer (its claim then expired)
// Then each run is stopped with an effect-recovery incident and its effect unknown; draining
//   again never sends either call again
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_uncertain_call_is_never_sent_again() {
    let (dir, clock, engine) = fresh();
    let tools = with_tools(&engine);
    propose(&engine, &stock_workflow("stock"), true).await;
    let run = started(
        engine
            .run_owner_note("stock", "U-1", "doubt", None)
            .await
            .unwrap(),
    );
    assert_eq!(run.state.as_deref(), Some("stopped"));

    admit(&engine, &clock, "stock", "U-2", "lampe").await;
    let stop = |_: &str, step: &str| step != "stock";
    assert_eq!(engine.drain_stopping(&stop).await.unwrap(), 0);
    // What the first commit of the stopped process left: the call recorded as dispatching.
    engine
        .store
        .execute_batch_for_test(
            "INSERT INTO effect(id,run_id,node_id,iteration,attempt,effect_class,state)
               SELECT 'tool:' || id || ':stock:0', id, 'stock', 0, 0, 'non_idempotent', 'dispatching'
               FROM run WHERE state='running';"
                .into(),
        )
        .await;
    engine.close();
    clock.advance(Duration::from_secs(90));
    let engine = reopen(&dir.path().join("engine.db"), &clock).await;
    engine.set_tools(tools.clone());
    engine.drain_runs().await.unwrap();
    engine.drain_runs().await.unwrap();
    assert_eq!(
        text(&engine, "SELECT group_concat(state, ',') FROM run"),
        "stopped,stopped"
    );
    assert_eq!(
        text(&engine, "SELECT group_concat(state, ',') FROM effect"),
        "unknown,unknown"
    );
    assert_eq!(
        text(
            &engine,
            "SELECT CAST(COUNT(*) AS TEXT) FROM task WHERE id LIKE 'effect-recovery:%'"
        ),
        "2"
    );
    let incident_ids = engine
        .run(&run.run_id)
        .unwrap()
        .unwrap()
        .effects
        .into_iter()
        .map(|effect| {
            effect
                .incident_task_id
                .expect("unknown effect has incident link")
        })
        .collect::<Vec<_>>();
    assert_eq!(incident_ids.len(), 1);
    assert_eq!(
        engine.task(&incident_ids[0]).unwrap().unwrap().item.kind,
        "incident"
    );
    assert_eq!(tools.items(), ["doubt"], "no call was sent again");
}

// Given the approved catalogue workflow
// When three notes are withheld by the host (no allow rule), three find the server unreachable,
//   and three more run after the version's right to call the tool is revoked
// Then every run fails at the tool step with its cause, revoked or outside service unavailable,
//   each refusal recorded and no call sent for it, and the workflow stays enabled: a withdrawn
//   permission or an outage is not the workflow's failure
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn withheld_or_unreachable_calls_never_invalidate_the_workflow() {
    let (_dir, _clock, engine) = fresh();
    let tools = with_tools(&engine);
    propose(&engine, &stock_workflow("stock"), true).await;
    let cause = |run: &NoteRun| engine.run(&run.run_id).unwrap().unwrap().item.failure_cause;
    for (index, item, expected) in [
        (0, "refuse", "revoked"),
        (1, "refuse", "revoked"),
        (2, "refuse", "revoked"),
        (3, "outage", "outside_service_unavailable"),
        (4, "outage", "outside_service_unavailable"),
        (5, "outage", "outside_service_unavailable"),
    ] {
        let run = started(
            engine
                .run_owner_note("stock", &format!("W-{index}"), item, None)
                .await
                .unwrap(),
        );
        assert_eq!(run.state.as_deref(), Some("failed"), "{item}");
        assert_eq!(cause(&run).as_deref(), Some(expected), "{item}");
    }
    assert_eq!(tools.sent(), 0, "no call reached a server");
    assert_eq!(
        text(
            &engine,
            "SELECT group_concat(state || ':' || outcome, ' | ') FROM (SELECT * FROM effect ORDER BY rowid LIMIT 4)"
        ),
        "refused:no allow rule | refused:no allow rule | refused:no allow rule | refused:the MCP server is not connected"
    );
    engine
        .store
        .execute_batch_for_test(
            "UPDATE grant_right SET revoked_at=1 WHERE holder_id='stock';".into(),
        )
        .await;
    for index in 6..9 {
        let run = started(
            engine
                .run_owner_note("stock", &format!("W-{index}"), "lampe", None)
                .await
                .unwrap(),
        );
        assert_eq!(cause(&run).as_deref(), Some("revoked"));
    }
    assert_eq!(
        tools.items().len(),
        6,
        "the revoked right stopped the run before the host"
    );
    assert_eq!(
        text(&engine, "SELECT state FROM workflow WHERE id='stock'"),
        "enabled"
    );
}

// Given the approved catalogue workflow and a process that stopped after recording a call as
//   dispatching, whose claim has not expired yet when the engine starts again
// When the restarted engine runs its startup drain and nothing else happens
// Then the first pass leaves the run alone, and once the claim expires the same drain recovers
//   it: the run is stopped with an effect-recovery incident and the call is never sent
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_startup_drain_recovers_a_run_once_its_claim_expires() {
    let (dir, clock, engine) = fresh();
    let tools = with_tools(&engine);
    propose(&engine, &stock_workflow("stock"), true).await;
    admit(&engine, &clock, "stock", "E-1", "lampe").await;
    let stop = |_: &str, step: &str| step != "stock";
    assert_eq!(engine.drain_stopping(&stop).await.unwrap(), 0);
    engine
        .store
        .execute_batch_for_test(
            "INSERT INTO effect(id,run_id,node_id,iteration,attempt,effect_class,state)
               SELECT 'tool:' || id || ':stock:0', id, 'stock', 0, 0, 'non_idempotent', 'dispatching'
               FROM run WHERE state='running';"
                .into(),
        )
        .await;
    engine.close();
    let engine = reopen(&dir.path().join("engine.db"), &clock).await;
    engine.set_tools(tools.clone());
    let startup = tokio::spawn({
        let engine = engine.clone();
        async move { engine.drain_at_startup().await }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        text(&engine, "SELECT state FROM run"),
        "running",
        "the claim still holds"
    );
    clock.advance(Duration::from_secs(90));
    tokio::time::timeout(Duration::from_secs(10), startup)
        .await
        .expect("the startup drain ends once the claim expires")
        .unwrap()
        .unwrap();
    assert_eq!(text(&engine, "SELECT state FROM run"), "stopped");
    assert_eq!(text(&engine, "SELECT state FROM effect"), "unknown");
    assert_eq!(
        text(
            &engine,
            "SELECT CAST(COUNT(*) AS TEXT) FROM task WHERE id LIKE 'effect-recovery:%'"
        ),
        "1"
    );
    assert!(tools.items().is_empty(), "no call was sent");
}

// Given a tool workflow active at version 1 with a queued run pinned to that version
// When the workflow is modified and version 2 becomes active before the queued run starts
// Then the old run still calls its granted tool and finishes on version 1, while the workflow
//  's active version is 2
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_pinned_to_the_previous_version_still_calls_its_tool_after_a_modification() {
    let (_dir, clock, engine) = fresh();
    let tools = with_tools(&engine);
    let Proposal::Proposed { card, .. } = engine
        .propose_workflow(serde_json::to_vec(&stock_workflow("stock")).unwrap())
        .await
        .unwrap()
    else {
        panic!("the tool workflow is refused");
    };
    engine
        .answer_card(&card.id, &card.binding, "approve", Surface::Web)
        .await
        .unwrap();
    let bytes =
        crate::notes::event("stock", "before", "lampe", None, "2026-12-09T09:00:00Z").unwrap();
    engine
        .store
        .admit_owner_note(
            ParsedEvent::parse(&bytes).unwrap(),
            "stock".into(),
            Arc::new(clock.clone()),
        )
        .await
        .unwrap();
    let mut modified = stock_workflow("stock");
    modified["mode"] = json!("queued");
    let Proposal::Proposed { card, .. } = engine
        .propose_workflow(serde_json::to_vec(&modified).unwrap())
        .await
        .unwrap()
    else {
        panic!("the modification is refused");
    };
    engine
        .answer_card(&card.id, &card.binding, "approve", Surface::Web)
        .await
        .unwrap();
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    let old = engine
        .runs(&RunQuery::default())
        .unwrap()
        .items
        .into_iter()
        .find(|run| run.definition_version == Some(1))
        .expect("the queued run pinned to version 1 exists");
    assert_eq!(old.state, "succeeded");
    assert_eq!(*tools.sent.lock().unwrap(), 1);
    assert_eq!(
        engine
            .workflow("stock")
            .unwrap()
            .unwrap()
            .item
            .active_version,
        Some(2)
    );
}

// Given the catalogue tool and a loop body of one `tool` step over three items
// When a note with three items runs
// Then the tool is called once per item with that item, three effects are recorded one per
//   iteration, and after the loop the tool's fields are the list of the three results
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tool_in_a_loop_body_calls_once_per_item_and_records_one_effect_per_iteration() {
    let (_dir, _clock, engine) = fresh();
    let tools = with_tools(&engine);
    let body = json!([loop_stock_step("stock")]);
    let flow = json!({
        "lang": 1, "kind": "workflow", "id": "loop-tool", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 600},
        "outputs": {
            "a": {"type": "boolean"}, "b": {"type": "boolean"}, "c": {"type": "boolean"},
            "la": {"type": "string"}, "lb": {"type": "string"}, "lc": {"type": "string"}
        },
        "steps": [{"id": "guard", "if": "is_set(event.payload.items)",
            "then": [
                {"id": "each", "loop": {
                    "over": "event.payload.items", "max": 3, "as": "item", "do": body
                }},
                {"id": "report", "output": {
                    "a": "stock[0].in_stock", "b": "stock[1].in_stock", "c": "stock[2].in_stock",
                    "la": "stock[0].label", "lb": "stock[1].label", "lc": "stock[2].label"
                }}
            ],
            "else": [{"id": "none", "output": {
                "a": "False", "b": "False", "c": "False",
                "la": "''", "lb": "''", "lc": "''"
            }}]}]
    });
    propose(&engine, &flow, true).await;
    let run = started(
        engine
            .run_owner_note(
                "loop-tool",
                "r1",
                "note",
                Some(vec!["lampe".into(), "table".into(), "lampe".into()]),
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
    let (_, outputs) = route(&engine, &run.run_id);
    for (name, expected) in [
        ("a", json!(true)),
        ("b", json!(false)),
        ("c", json!(true)),
        ("la", json!("Lampe en stock")),
        ("lb", json!("Rupture")),
        ("lc", json!("Lampe en stock")),
    ] {
        assert_eq!(output_of(&outputs, name), Some(expected), "{name}");
    }
    assert_eq!(tools.items(), ["lampe", "table", "lampe"]);
    assert_eq!(tools.sent(), 3);
    assert_eq!(
        text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM effect"),
        "3"
    );
    assert_eq!(
        text(
            &engine,
            "SELECT group_concat(node_id || ':' || iteration || ':' || state, ',') FROM (SELECT * FROM effect ORDER BY rowid)"
        ),
        "stock:0:sent,stock:1:sent,stock:2:sent"
    );
    assert_eq!(
        text(
            &engine,
            "SELECT group_concat(iteration, ',') FROM (SELECT * FROM node_result WHERE node_id='stock' ORDER BY rowid)"
        ),
        "0,1,2"
    );
}

// Given a loop body of a `tool` step then an `if` reading its result and creating a task when it
//   holds
// When a note with three items runs
// Then the tool is called once per item and only the matching items create a task from its label
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tool_then_if_in_a_loop_body_creates_tasks_from_the_tool_result() {
    let (_dir, _clock, engine) = fresh();
    let tools = with_tools(&engine);
    let body = json!([
        loop_stock_step("stock"),
        {"id": "check", "if": "stock.in_stock",
         "then": [{"id": "made", "task": {"create": {
             "assignee": "owner", "title": "stock.label", "category": "notes", "data": {}}}}],
         "else": []}
    ]);
    let flow = json!({
        "lang": 1, "kind": "workflow", "id": "loop-tool-if", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 600},
        "outputs": {},
        "steps": [{"id": "guard", "if": "is_set(event.payload.items)",
            "then": [{"id": "each", "loop": {
                "over": "event.payload.items", "max": 3, "as": "item", "do": body
            }}],
            "else": []}]
    });
    propose(&engine, &flow, true).await;
    let run = started(
        engine
            .run_owner_note(
                "loop-tool-if",
                "r1",
                "note",
                Some(vec!["lampe".into(), "table".into(), "lampe".into()]),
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
    assert_eq!(tools.items(), ["lampe", "table", "lampe"]);
    assert_eq!(tools.sent(), 3);
    assert_eq!(
        text(
            &engine,
            "SELECT group_concat(node_id || ':' || iteration || ':' || state, ',') FROM (SELECT * FROM effect ORDER BY rowid)"
        ),
        "stock:0:sent,stock:1:sent,stock:2:sent"
    );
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
    for iteration in [0, 2] {
        let task = engine
            .task(&format!("run:{}:made:{iteration}", run.run_id))
            .unwrap()
            .unwrap();
        assert_eq!(task.item.title, "Lampe en stock");
    }
}

// Given a loop body ending with an `if` whose `then` branch ends with a `tool` step
// When a note with three items runs and the middle item fails the condition
// Then the loop advances after each call, the tool is called only for the matching items, in
//   their own iterations, and the run succeeds
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_if_branch_ending_a_loop_body_with_a_tool_advances_the_loop() {
    let (_dir, _clock, engine) = fresh();
    let tools = with_tools(&engine);
    let body = json!([{
        "id": "gate", "if": "item != 'skip'",
        "then": [loop_stock_step("stock")],
        "else": []
    }]);
    let flow = json!({
        "lang": 1, "kind": "workflow", "id": "loop-tool-branch", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 600},
        "outputs": {},
        "steps": [{"id": "guard", "if": "is_set(event.payload.items)",
            "then": [{"id": "each", "loop": {
                "over": "event.payload.items", "max": 3, "as": "item", "do": body
            }}],
            "else": []}]
    });
    propose(&engine, &flow, true).await;
    let run = started(
        engine
            .run_owner_note(
                "loop-tool-branch",
                "r1",
                "note",
                Some(vec!["lampe".into(), "skip".into(), "table".into()]),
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
    let (path, _) = route(&engine, &run.run_id);
    assert_eq!(path.iter().filter(|node| *node == "gate").count(), 3);
    assert_eq!(path.iter().filter(|node| *node == "stock").count(), 2);
    assert_eq!(tools.items(), ["lampe", "table"]);
    assert_eq!(tools.sent(), 2);
    assert_eq!(
        text(
            &engine,
            "SELECT group_concat(node_id || ':' || iteration || ':' || state, ',') FROM (SELECT * FROM effect ORDER BY rowid)"
        ),
        "stock:0:sent,stock:2:sent"
    );
}

// Given a loop with `max` 2 over four items whose body calls the tool once per item
// When the run is driven
// Then the tool is called exactly twice, once per run item
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_loop_with_max_two_over_four_items_makes_exactly_two_tool_calls() {
    let (_dir, _clock, engine) = fresh();
    let tools = with_tools(&engine);
    let body = json!([loop_stock_step("stock")]);
    let flow = json!({
        "lang": 1, "kind": "workflow", "id": "loop-tool-max", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 600},
        "outputs": {"a": {"type": "boolean"}, "b": {"type": "boolean"}},
        "steps": [{"id": "guard", "if": "is_set(event.payload.items)",
            "then": [
                {"id": "each", "loop": {
                    "over": "event.payload.items", "max": 2, "as": "item", "do": body
                }},
                {"id": "report", "output": {
                    "a": "stock[0].in_stock", "b": "stock[1].in_stock"
                }}
            ],
            "else": [{"id": "none", "output": {"a": "False", "b": "False"}}]}]
    });
    propose(&engine, &flow, true).await;
    let run = started(
        engine
            .run_owner_note(
                "loop-tool-max",
                "r1",
                "note",
                Some(vec![
                    "lampe".into(),
                    "table".into(),
                    "lampe".into(),
                    "table".into(),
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
    let (_, outputs) = route(&engine, &run.run_id);
    assert_eq!(output_of(&outputs, "a"), Some(json!(true)));
    assert_eq!(output_of(&outputs, "b"), Some(json!(false)));
    assert_eq!(tools.items(), ["lampe", "table"]);
    assert_eq!(tools.sent(), 2);
    assert_eq!(
        text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM effect"),
        "2"
    );
    assert_eq!(
        text(
            &engine,
            "SELECT group_concat(node_id || ':' || iteration || ':' || state, ',') FROM (SELECT * FROM effect ORDER BY rowid)"
        ),
        "stock:0:sent,stock:1:sent"
    );
}

// Given a loop over three items calling the tool once per item, stopped right after iteration
//   1's call was committed
// When the engine is reopened on the same file and drains again
// Then the three calls happen once each in total, three effects are recorded, and the run
//   succeeds
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_loop_tool_call_resumes_after_a_committed_call_without_calling_again() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (dir, clock, engine) = fresh();
    let tools = with_tools(&engine);
    propose(&engine, &loop_tool_workflow("loop-tool-restart", 3), true).await;
    admit_items(
        &engine,
        &clock,
        "loop-tool-restart",
        "r1",
        &["lampe", "table", "lampe"],
    )
    .await;
    let visits = AtomicUsize::new(0);
    let stop = move |_: &str, node: &str| {
        if node == "stock" {
            visits.fetch_add(1, Ordering::SeqCst) < 2
        } else {
            true
        }
    };
    assert_eq!(engine.drain_stopping(&stop).await.unwrap(), 0);
    let [run] = <[_; 1]>::try_from(engine.runs(&RunQuery::default()).unwrap().items).unwrap();
    assert_eq!(run.state, "running");
    assert_eq!(tools.items(), ["lampe", "table"]);
    assert_eq!(
        text(
            &engine,
            "SELECT group_concat(node_id || ':' || iteration || ':' || state, ',') FROM (SELECT * FROM effect ORDER BY rowid)"
        ),
        "stock:0:sent,stock:1:sent"
    );
    engine.close();

    clock.advance(Duration::from_secs(90));
    let engine = reopen(&dir.path().join("engine.db"), &clock).await;
    engine.set_tools(tools.clone());
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    assert_eq!(
        engine.run(&run.id).unwrap().unwrap().item.state,
        "succeeded"
    );
    assert_eq!(tools.items(), ["lampe", "table", "lampe"]);
    assert_eq!(tools.sent(), 3);
    assert_eq!(
        text(
            &engine,
            "SELECT group_concat(node_id || ':' || iteration || ':' || state, ',') FROM (SELECT * FROM effect ORDER BY rowid)"
        ),
        "stock:0:sent,stock:1:sent,stock:2:sent"
    );
}

// Given a loop over three items where iteration 1's tool call has an unknown outcome
// When the run stops with an incident and the engine is reopened and drained again
// Then iteration 1's call is never sent again, iteration 2 is never called, and exactly two
//   requests were made in total with the first effect kept
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_tool_outcome_in_a_loop_body_stops_and_is_never_sent_again() {
    let (dir, clock, engine) = fresh();
    let tools = with_tools(&engine);
    propose(&engine, &loop_tool_workflow("loop-tool-doubt", 3), true).await;
    admit_items(
        &engine,
        &clock,
        "loop-tool-doubt",
        "r1",
        &["lampe", "doubt", "table"],
    )
    .await;
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    let [run] = <[_; 1]>::try_from(engine.runs(&RunQuery::default()).unwrap().items).unwrap();
    assert_eq!(run.state, "stopped");
    assert_eq!(tools.items(), ["lampe", "doubt"]);
    assert_eq!(tools.sent(), 2);
    assert_eq!(
        text(
            &engine,
            "SELECT group_concat(node_id || ':' || iteration || ':' || state, ',') FROM (SELECT * FROM effect ORDER BY rowid)"
        ),
        "stock:0:sent,stock:1:unknown"
    );
    assert_eq!(
        text(
            &engine,
            "SELECT CAST(COUNT(*) AS TEXT) FROM task WHERE id LIKE 'effect-recovery:%'"
        ),
        "1"
    );
    engine.close();

    clock.advance(Duration::from_secs(90));
    let engine = reopen(&dir.path().join("engine.db"), &clock).await;
    engine.set_tools(tools.clone());
    engine.drain_runs().await.unwrap();
    engine.drain_runs().await.unwrap();
    assert_eq!(engine.run(&run.id).unwrap().unwrap().item.state, "stopped");
    assert_eq!(tools.items(), ["lampe", "doubt"], "no call was sent again");
    assert_eq!(tools.sent(), 2);
    assert_eq!(
        text(
            &engine,
            "SELECT group_concat(node_id || ':' || iteration || ':' || state, ',') FROM (SELECT * FROM effect ORDER BY rowid)"
        ),
        "stock:0:sent,stock:1:unknown"
    );
    assert_eq!(
        text(
            &engine,
            "SELECT CAST(COUNT(*) AS TEXT) FROM task WHERE id LIKE 'effect-recovery:%'"
        ),
        "1"
    );
}

// Given a loop over three items where iteration 1's tool call is refused
// When the run ends
// Then it ends failed as a refusal outside a loop does, iteration 0's effect is kept, and
//   iteration 2's item makes no call
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_tool_call_in_the_middle_of_a_loop_keeps_earlier_effects_and_stops() {
    let (_dir, _clock, engine) = fresh();
    let tools = with_tools(&engine);
    propose(&engine, &loop_tool_workflow("loop-tool-refuse", 3), true).await;
    let run = started(
        engine
            .run_owner_note(
                "loop-tool-refuse",
                "r1",
                "note",
                Some(vec!["lampe".into(), "refuse".into(), "table".into()]),
            )
            .await
            .unwrap(),
    );
    assert_eq!(run.state.as_deref(), Some("failed"));
    let detail = engine.run(&run.run_id).unwrap().unwrap();
    assert_eq!(detail.item.failure_cause.as_deref(), Some("revoked"));
    assert_eq!(tools.items(), ["lampe", "refuse"]);
    assert_eq!(tools.sent(), 1);
    assert_eq!(
        text(
            &engine,
            "SELECT group_concat(node_id || ':' || iteration || ':' || state || ':' || outcome, ',') FROM (SELECT * FROM effect ORDER BY rowid)"
        ),
        "stock:0:sent:answered,stock:1:refused:no allow rule"
    );
    assert_eq!(
        text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM effect"),
        "2"
    );
    assert_eq!(detail.effects.len(), 2);
}

// Given a loop tool run stopped after iteration 0's call committed and the approved version's
//   right to call the tool revoked before iteration 1
// When the expired claim is reclaimed and the run drains on
// Then iteration 1 is refused before the host is asked, and only one call was made in total
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_right_revoked_between_loop_iterations_refuses_the_next_call_before_any_send() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (_dir, clock, engine) = fresh();
    let tools = with_tools(&engine);
    propose(&engine, &loop_tool_workflow("loop-tool-revoked", 3), true).await;
    admit_items(
        &engine,
        &clock,
        "loop-tool-revoked",
        "r1",
        &["lampe", "table", "lampe"],
    )
    .await;
    let visits = AtomicUsize::new(0);
    let stop = move |_: &str, node: &str| {
        if node == "stock" {
            visits.fetch_add(1, Ordering::SeqCst) == 0
        } else {
            true
        }
    };
    assert_eq!(engine.drain_stopping(&stop).await.unwrap(), 0);
    let [run] = <[_; 1]>::try_from(engine.runs(&RunQuery::default()).unwrap().items).unwrap();
    assert_eq!(run.state, "running");
    assert_eq!(tools.items(), ["lampe"]);
    assert_eq!(
        text(
            &engine,
            "SELECT group_concat(node_id || ':' || iteration || ':' || state, ',') FROM (SELECT * FROM effect ORDER BY rowid)"
        ),
        "stock:0:sent"
    );
    engine
        .store
        .execute_batch_for_test(
            "UPDATE grant_right SET revoked_at=1 WHERE holder_id='loop-tool-revoked';".into(),
        )
        .await;
    clock.advance(Duration::from_secs(90));
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    let detail = engine.run(&run.id).unwrap().unwrap();
    assert_eq!(detail.item.state, "failed");
    assert_eq!(detail.item.failure_cause.as_deref(), Some("revoked"));
    assert_eq!(tools.items(), ["lampe"], "the host was not asked again");
    assert_eq!(tools.sent(), 1);
    assert_eq!(
        text(
            &engine,
            "SELECT group_concat(node_id || ':' || iteration || ':' || state, ',') FROM (SELECT * FROM effect ORDER BY rowid)"
        ),
        "stock:0:sent"
    );
    assert_eq!(
        text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM effect"),
        "1"
    );
}

// Given a loop over three items whose tool call advances the controlled clock 35 seconds on
//   every call, past the claim's renewal estimate between steps
// When the run is driven
// Then the claim is renewed before each body step, the three calls are made once each, and the
//   run succeeds
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_tool_in_a_loop_body_keeps_its_claim_renewed_between_iterations() {
    let (_dir, clock, engine) = fresh();
    let tools = with_slow_tools(&engine, &clock);
    propose(&engine, &loop_tool_workflow("loop-tool-slow", 3), true).await;
    let run = started(
        engine
            .run_owner_note(
                "loop-tool-slow",
                "r1",
                "note",
                Some(vec!["lampe".into(), "table".into(), "lampe".into()]),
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
    assert_eq!(tools.items(), ["lampe", "table", "lampe"]);
    assert_eq!(tools.sent(), 3);
    assert_eq!(
        text(
            &engine,
            "SELECT group_concat(node_id || ':' || iteration || ':' || state, ',') FROM (SELECT * FROM effect ORDER BY rowid)"
        ),
        "stock:0:sent,stock:1:sent,stock:2:sent"
    );
}

// Given a workflow whose loop body calls one tool directly and another in a nested `if` branch
// When it is proposed, then proposed for a persona without those tool grants
// Then the card's rights delta lists both calls, approval grants both, and the ungranted
//   persona is refused at proposal with `unavailable_tool` at the loop body step
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_loop_body_tool_call_is_listed_in_the_card_rights_and_an_ungranted_persona_is_refused() {
    let (_dir, _clock, engine) = fresh();
    let _tools = with_tools(&engine);
    let body = json!([
        loop_stock_step("stock"),
        {"id": "gate", "if": "item != 'skip'",
         "then": [{"id": "notify", "tool": {
             "server": "catalogue", "name": "notify", "arguments": {},
             "result": {"sent": {"type": "boolean"}}
         }}],
         "else": []}
    ]);
    let flow = json!({
        "lang": 1, "kind": "workflow", "id": "loop-tool-rights", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 600},
        "outputs": {},
        "steps": [{"id": "guard", "if": "is_set(event.payload.items)",
            "then": [{"id": "each", "loop": {
                "over": "event.payload.items", "max": 3, "as": "item", "do": body
            }}],
            "else": []}]
    });
    let Proposal::Proposed { card, .. } = engine
        .propose_workflow(serde_json::to_vec(&flow).unwrap())
        .await
        .unwrap()
    else {
        panic!("the loop tool workflow is refused");
    };
    let change = card.change.as_ref().unwrap();
    assert_eq!(
        change.rights_delta,
        json!({"added": ["mcp:catalogue/notify", "mcp:catalogue/stock"], "removed": []})
    );
    assert!(
        change.sentence.contains("l’outil notify de catalogue")
            && change.sentence.contains("l’outil stock de catalogue"),
        "{}",
        change.sentence
    );
    engine
        .answer_card(&card.id, &card.binding, "approve", Surface::Web)
        .await
        .unwrap();
    assert_eq!(
        text(
            &engine,
            "SELECT group_concat(target_id || ' v' || definition_version, ',') FROM (SELECT * FROM grant_right WHERE holder_id='loop-tool-rights' AND revoked_at IS NULL ORDER BY target_id)"
        ),
        "catalogue/notify v1,catalogue/stock v1"
    );

    let mut ungranted = flow.clone();
    ungranted["id"] = json!("loop-tool-ungranted");
    ungranted["persona"] = json!("coordinator");
    let Proposal::Invalid(errors) = engine
        .propose_workflow(serde_json::to_vec(&ungranted).unwrap())
        .await
        .unwrap()
    else {
        panic!("a persona without the tool grant was accepted");
    };
    assert!(
        errors
            .iter()
            .any(|e| e.code == "unavailable_tool" && e.path.contains("/loop/do/")),
        "{errors:?}"
    );
}

// The workflow-steps skill documents this definition under "Repeat steps for each item"
// (crates/assistant/assets/skills/workflow-steps/SKILL.md): the two must be changed together.
// Given the documented definition, approved, and a note with three items
// When the run finishes
// Then the catalogue is called once per item, the transform runs once per item on that item's
//   answer, and a task titled with the transform's label is created only for the item in stock;
//   the body is the tool, then the transform, then the condition, as the skill says
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_documented_loop_example_calls_the_tool_per_item_and_creates_tasks_when_in_stock() {
    let skill = include_str!("../../../../../assistant/assets/skills/workflow-steps/SKILL.md");
    let section = &skill[skill
        .find("## Repeat steps for each item")
        .expect("the skill documents loops")..];
    let start = section
        .find("```json\n")
        .expect("the section holds a definition")
        + 8;
    let end = start + section[start..].find("```").expect("the definition ends");
    let flow: Value = serde_json::from_str(&section[start..end]).expect("documented JSON parses");
    let kinds: Vec<&str> = flow
        .pointer("/steps/0/then/0/loop/do")
        .and_then(Value::as_array)
        .expect("the example loops")
        .iter()
        .map(|step| {
            ["tool", "transform", "if"]
                .into_iter()
                .find(|kind| step.get(*kind).is_some())
                .expect("a documented body step kind")
        })
        .collect();
    assert_eq!(kinds, ["tool", "transform", "if"]);
    let (_dir, _clock, engine) = fresh();
    let tools = with_tools(&engine);
    let transforms = Arc::new(crate::test_support::ports::ScriptedTransforms::default());
    engine.set_transform_runner(transforms.clone());
    for (available, label) in [
        (true, "Lampe en stock"),
        (false, "Rupture"),
        (false, "Rupture"),
    ] {
        transforms.push_reply(crate::ports::transform::TransformReply::Result(
            json!({"available": available, "label": label}),
        ));
    }
    propose(&engine, &flow, true).await;
    let run = started(
        engine
            .run_owner_note(
                "stock-notes",
                "doc",
                "note",
                Some(vec!["lampe".into(), "table".into(), "chaise".into()]),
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
    assert_eq!(tools.items(), ["lampe", "table", "chaise"]);
    assert_eq!(tools.sent(), 3);
    assert_eq!(transforms.calls(), 3);
    let answers: Vec<Value> = transforms
        .requests()
        .into_iter()
        .map(|request| request.source["answer"].clone())
        .collect();
    assert_eq!(
        answers,
        [
            json!({"in_stock": true, "label": "Lampe en stock"}),
            json!({"in_stock": false, "label": "Rupture"}),
            json!({"in_stock": false, "label": "Rupture"}),
        ]
    );
    assert_eq!(run.task_ids.len(), 1);
    assert_eq!(
        engine.task(&run.task_ids[0]).unwrap().unwrap().item.title,
        "Lampe en stock"
    );
}

// Independent verification probes, kept as regression tests.
// Given a loop whose body is a tool alone, a tool in a branch, or a tool followed by a conditional
//   task, over empty, single and longer lists, some ending in an unknown outcome ("doubt")
// When the process stops after each possible number of drained steps and the engine reopens
// Then the tool received exactly the items before and including the first unknown outcome, once
//   each, and the run stopped on the unknown outcome or succeeded otherwise
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_at_any_point_of_a_tool_loop_never_resends_a_call() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    for (shape, items, end) in [
        (0, vec![], 0),
        (0, vec!["table"], 1),
        (0, vec!["doubt", "table"], 1),
        (1, vec!["table", "doubt"], 2),
        (1, vec!["table", "table", "doubt"], 2),
        (2, vec!["lampe", "table", "doubt"], 2),
    ] {
        for cut in 0..=2 + 2 * end {
            eprintln!("{shape} {items:?} {cut}");
            let (dir, clock, e) = fresh();
            let t = with_tools(&e);
            let mut w = loop_tool_workflow("probe", 2);
            let s = loop_stock_step("stock");
            w["steps"][0]["then"][0]["loop"]["do"] = match shape {
                1 => json!([{"id":"gate","if":"item != 'skip'","then":[s],"else":[]}]),
                2 => {
                    json!([s,{"id":"gate","if":"stock.in_stock","then":[{"id":"made","task":{"create":{"assignee":"owner","title":"stock.label","category":"notes","data":{}}}}],"else":[]}])
                }
                _ => json!([s]),
            };
            propose(&e, &w, true).await;
            admit_items(&e, &clock, "probe", "one", &items).await;
            let n = AtomicUsize::new(0);
            e.drain_stopping(&move |_, _| n.fetch_add(1, Ordering::SeqCst) < cut)
                .await
                .unwrap();
            e.close();
            clock.advance(Duration::from_secs(90));
            let e = reopen(&dir.path().join("engine.db"), &clock).await;
            e.set_tools(t.clone());
            for _ in 0..2 {
                e.drain_runs().await.unwrap();
            }
            assert_eq!(t.items(), items[..end]);
            assert_eq!(
                e.runs(&RunQuery::default()).unwrap().items[0].state,
                if items[..end].contains(&"doubt") {
                    "stopped"
                } else {
                    "succeeded"
                }
            );
        }
    }
}

// Given a body whose second tool call sits in a branch, under a persona that lacks the tool
// When the workflow is proposed, then proposed with an output or a nested loop in that branch
// Then the missing right is refused at the nested path, the forbidden kinds as loop_body_step,
//   and with the right granted two slow calls in one iteration both complete
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn calls_nested_in_a_loop_branch_are_checked_and_slow_calls_keep_the_claim() {
    let (_dir, c, e) = fresh();
    let t = with_slow_tools(&e, &c);
    let mut w = loop_tool_workflow("permits", 1);
    let p = "/steps/0/then/0/loop/do";
    *w.pointer_mut(p).unwrap() = json!([loop_stock_step("first"),{"id":"gate","if":"first.in_stock","then":[loop_stock_step("last")],"else":[]}]);
    let mut bad = w.clone();
    bad["persona"] = json!("coordinator");
    let Proposal::Invalid(errors) = e
        .propose_workflow(bad.to_string().into_bytes())
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(
        errors
            .iter()
            .any(|x| x.code == "unavailable_tool" && x.path.contains("/do/1/then/0"))
    );
    for k in ["output", "loop"] {
        let mut b = w.clone();
        b["steps"][0]["then"][0]["loop"]["do"][1]["then"][0] = if k == "loop" {
            w["steps"][0]["then"][0].clone()
        } else {
            json!({"id":"write","output":{"foo":"item"}})
        };
        let Proposal::Invalid(errors) = e
            .propose_workflow(b.to_string().into_bytes())
            .await
            .unwrap()
        else {
            panic!()
        };
        assert!(
            errors.iter().any(|x| x.code == "loop_body_step"),
            "{errors:?}"
        );
    }
    propose(&e, &w, true).await;
    admit_items(&e, &c, "permits", "one", &["lampe"]).await;
    e.drain_runs().await.unwrap();
    assert_eq!(t.items(), ["lampe", "lampe"]);
    assert_eq!(
        e.runs(&RunQuery::default()).unwrap().items[0].state,
        "succeeded"
    );
}

/// The declared result of the offers tool and transform steps: `offers`, a list of objects with
/// required `title`, `url` and `price`.
fn offers_shape() -> Value {
    json!({"offers": {"type": "array", "items": {
        "type": "object", "required": ["title", "url", "price"],
        "properties": {
            "title": {"type": "string"},
            "url": {"type": "string"},
            "price": {"type": "number"}
        }
    }}})
}

fn with_transform_runner(engine: &Engine) -> Arc<crate::test_support::ports::ScriptedTransforms> {
    let transforms = Arc::new(crate::test_support::ports::ScriptedTransforms::default());
    engine.set_transform_runner(transforms.clone());
    transforms
}

fn push_offers(transforms: &crate::test_support::ports::ScriptedTransforms, offers: Value) {
    transforms.push_reply(crate::ports::transform::TransformReply::Result(
        json!({"offers": offers}),
    ));
}

/// A workflow whose `search` tool returns `offers`, a `transform` filters them, then a loop of at
/// most `max` creates one task per offer and reports how many it created.
fn search_loop_workflow(id: &str, max: u64) -> Value {
    let offers = offers_shape();
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 600},
        "outputs": {"count": {"type": "integer"}},
        "steps": [
            {"id": "search", "tool": {
                "server": "catalogue", "name": "search",
                "arguments": {"item": "event.payload.text"},
                "result": offers.clone()
            }},
            {"id": "filter", "transform": {
                "program": "offers = source['offers']\n{'offers': offers}",
                "arguments": {"offers": "search.offers"},
                "result": offers
            }},
            {"id": "each", "loop": {
                "over": "filter.offers", "max": max, "as": "item",
                "do": [{"id": "created", "task": {"create": {
                    "assignee": "owner", "title": "item.title", "category": "notes", "data": {}
                }}}]
            }},
            {"id": "report", "output": {"count": "len(created)"}}
        ]
    })
}

/// A workflow whose loop walks the `search` tool's list directly, calling `stock` with each
/// offer's title and creating one task per offer.
fn search_direct_loop_workflow(id: &str, max: u64) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 600},
        "outputs": {},
        "steps": [
            {"id": "search", "tool": {
                "server": "catalogue", "name": "search",
                "arguments": {"item": "event.payload.text"},
                "result": offers_shape()
            }},
            {"id": "each", "loop": {
                "over": "search.offers", "max": max, "as": "item",
                "do": [
                    {"id": "stock", "tool": {
                        "server": "catalogue", "name": "stock",
                        "arguments": {"item": "item.title"},
                        "result": {"in_stock": {"type": "boolean"}, "label": {"type": "string"}}
                    }},
                    {"id": "made", "task": {"create": {
                        "assignee": "owner", "title": "item.title", "category": "notes", "data": {}
                    }}}
                ]
            }}
        ]
    })
}

// Given a workflow searching offers, a scripted transform keeping the offers under a price, and
//   a loop of at most 3 creating one task per offer followed by an output counting them
// When the note runs
// Then the tasks are created with the offers' titles in order, the output is their count, the
//   transform ran once, and the stored search result is the declared shape with no `token`
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tool_search_result_feeds_a_transform_and_a_loop_that_creates_tasks() {
    let (_dir, _clock, engine) = fresh();
    let tools = with_tools(&engine);
    let transforms = with_transform_runner(&engine);
    push_offers(
        &transforms,
        json!([
            {"title": "lampe", "url": "https://shop/lampe", "price": 12.5},
            {"title": "table", "url": "https://shop/table", "price": 24}
        ]),
    );
    propose(&engine, &search_loop_workflow("offers-loop", 3), true).await;
    let run = started(
        engine
            .run_owner_note("offers-loop", "O-1", "recherche", None)
            .await
            .unwrap(),
    );
    assert_eq!(
        run.state.as_deref(),
        Some("succeeded"),
        "{:?}",
        engine.run(&run.run_id).unwrap()
    );
    let (_, outputs) = route(&engine, &run.run_id);
    assert_eq!(output_of(&outputs, "count"), Some(json!(2)));
    assert_eq!(
        run.task_ids,
        [
            format!("run:{}:created:0", run.run_id),
            format!("run:{}:created:1", run.run_id)
        ]
    );
    let titles: Vec<String> = run
        .task_ids
        .iter()
        .map(|id| engine.task(id).unwrap().unwrap().item.title)
        .collect();
    assert_eq!(titles, ["lampe", "table"]);
    assert_eq!(transforms.calls(), 1);
    assert_eq!(tools.calls_to("search"), ["recherche"]);
    let stored: Value = serde_json::from_str(&text(
        &engine,
        "SELECT result FROM node_result WHERE node_id='search' ORDER BY rowid LIMIT 1",
    ))
    .unwrap();
    assert!(!stored.to_string().contains("token"));
    assert_eq!(
        stored,
        json!({"offers": [
            {"title": "lampe", "url": "https://shop/lampe", "price": 12.5},
            {"title": "table", "url": "https://shop/table", "price": 24},
            {"title": "chaise", "url": "https://shop/chaise", "price": 40}
        ]})
    );
}

// Given the same workflow with a loop bound of 2 and a transform reply listing three offers
// When the note runs
// Then only 2 tasks are created, for the first two offers in order, and the output is 2
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_loop_max_truncates_a_transform_list() {
    let (_dir, _clock, engine) = fresh();
    let tools = with_tools(&engine);
    let transforms = with_transform_runner(&engine);
    push_offers(
        &transforms,
        json!([
            {"title": "lampe", "url": "https://shop/lampe", "price": 12.5},
            {"title": "table", "url": "https://shop/table", "price": 24},
            {"title": "chaise", "url": "https://shop/chaise", "price": 40}
        ]),
    );
    propose(&engine, &search_loop_workflow("offers-loop-max", 2), true).await;
    let run = started(
        engine
            .run_owner_note("offers-loop-max", "O-2", "recherche", None)
            .await
            .unwrap(),
    );
    assert_eq!(
        run.state.as_deref(),
        Some("succeeded"),
        "{:?}",
        engine.run(&run.run_id).unwrap()
    );
    assert_eq!(run.task_ids.len(), 2);
    assert_eq!(tools.calls_to("search"), ["recherche"]);
    let (_, outputs) = route(&engine, &run.run_id);
    assert_eq!(output_of(&outputs, "count"), Some(json!(2)));
    let titles: Vec<String> = run
        .task_ids
        .iter()
        .map(|id| engine.task(id).unwrap().unwrap().item.title)
        .collect();
    assert_eq!(titles, ["lampe", "table"]);
}

// Given the same workflow with a transform reply carrying an empty offers list
// When the note runs
// Then the run succeeds, creates no task and writes a count of 0
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_loop_over_an_empty_transform_list_creates_no_task() {
    let (_dir, _clock, engine) = fresh();
    with_tools(&engine);
    let transforms = with_transform_runner(&engine);
    push_offers(&transforms, json!([]));
    propose(&engine, &search_loop_workflow("offers-loop-empty", 3), true).await;
    let run = started(
        engine
            .run_owner_note("offers-loop-empty", "O-3", "recherche", None)
            .await
            .unwrap(),
    );
    assert_eq!(
        run.state.as_deref(),
        Some("succeeded"),
        "{:?}",
        engine.run(&run.run_id).unwrap()
    );
    assert!(run.task_ids.is_empty());
    assert!(
        engine
            .tasks(&TaskQuery::default())
            .unwrap()
            .items
            .is_empty()
    );
    let (_, outputs) = route(&engine, &run.run_id);
    assert_eq!(output_of(&outputs, "count"), Some(json!(0)));
}

// Given a workflow whose loop walks the search tool's offers directly
// When the note runs
// Then the search tool was called once and the stock tool once per offer in order, each creating
//   a task titled with the offer
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_loop_walks_a_tool_list_and_calls_another_tool_per_offer() {
    let (_dir, _clock, engine) = fresh();
    let tools = with_tools(&engine);
    propose(
        &engine,
        &search_direct_loop_workflow("offers-direct", 3),
        true,
    )
    .await;
    let run = started(
        engine
            .run_owner_note("offers-direct", "O-4", "recherche", None)
            .await
            .unwrap(),
    );
    assert_eq!(
        run.state.as_deref(),
        Some("succeeded"),
        "{:?}",
        engine.run(&run.run_id).unwrap()
    );
    assert_eq!(tools.calls_to("search"), ["recherche"]);
    assert_eq!(tools.calls_to("stock"), ["lampe", "table", "chaise"]);
    let titles: Vec<String> = run
        .task_ids
        .iter()
        .map(|id| engine.task(id).unwrap().unwrap().item.title)
        .collect();
    assert_eq!(titles, ["lampe", "table", "chaise"]);
}

// Given the workflow whose loop walks the search tool's offers directly
// When the process stops after each possible number of drained steps, the engine reopens past
//   the claim's lease and drains twice
// Then the search call was sent once in total, each stock call was sent once in order, the run
//   succeeds and each offer's task exists once
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_at_every_step_of_a_tool_list_loop_never_resends_or_duplicates() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    for cut in 0..=8 {
        eprintln!("cut {cut}");
        let (dir, clock, e) = fresh();
        let tools = with_tools(&e);
        propose(&e, &search_direct_loop_workflow("offers-restart", 3), true).await;
        admit(&e, &clock, "offers-restart", "restart", "recherche").await;
        let n = AtomicUsize::new(0);
        e.drain_stopping(&move |_, _| n.fetch_add(1, Ordering::SeqCst) < cut)
            .await
            .unwrap();
        e.close();
        clock.advance(Duration::from_secs(90));
        let e = reopen(&dir.path().join("engine.db"), &clock).await;
        e.set_tools(tools.clone());
        for _ in 0..2 {
            e.drain_runs().await.unwrap();
        }
        assert_eq!(
            tools.calls_to("search"),
            ["recherche"],
            "cut {cut}: the search call was sent once in total"
        );
        assert_eq!(
            tools.calls_to("stock"),
            ["lampe", "table", "chaise"],
            "cut {cut}: each stock call was sent once in order"
        );
        let [run] = <[_; 1]>::try_from(e.runs(&RunQuery::default()).unwrap().items).unwrap();
        assert_eq!(run.state, "succeeded", "cut {cut}");
        let tasks = e.tasks(&TaskQuery::default()).unwrap().items;
        assert_eq!(tasks.len(), 3, "cut {cut}");
        for (iteration, title) in [(0, "lampe"), (1, "table"), (2, "chaise")] {
            let id = format!("run:{}:made:{iteration}", run.id);
            assert_eq!(e.task(&id).unwrap().unwrap().item.title, title, "cut {cut}");
        }
    }
}

// The workflow-steps skill documents this definition at the end of "Repeat steps for each item"
// (crates/assistant/assets/skills/workflow-steps/SKILL.md): the two must be changed together.
// Given the documented search, transform and loop, approved, and a transform that answers what
//   the real worker returns for its program (the offers under 30, still carrying their price)
// When a note runs it
// Then the search is called once with the note's text, the transform receives the declared
//   offers without `token`, and one task per kept offer is created with its title and its url,
//   never the price the transform's declared result does not keep
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_documented_list_example_searches_filters_and_creates_a_task_per_offer() {
    let flow = documented_list_example();
    assert_eq!(flow["id"], "cheap-offers");
    let (_dir, _clock, engine) = fresh();
    let tools = with_tools(&engine);
    let transforms = with_transform_runner(&engine);
    transforms.push_reply(crate::ports::transform::TransformReply::Result(
        json!({"kept": [
            {"title": "lampe", "url": "https://shop/lampe", "price": 12.5},
            {"title": "table", "url": "https://shop/table", "price": 24}
        ]}),
    ));
    propose(&engine, &flow, true).await;
    let run = started(
        engine
            .run_owner_note("cheap-offers", "doc", "lampes", None)
            .await
            .unwrap(),
    );
    assert_eq!(
        run.state.as_deref(),
        Some("succeeded"),
        "{:?}",
        engine.run(&run.run_id).unwrap()
    );
    let searches: Vec<Value> = tools
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter(|request| request.name == "search")
        .map(|request| Value::Object(request.arguments.clone()))
        .collect();
    assert_eq!(searches, [json!({"query": "lampes"})]);
    let sources: Vec<Value> = transforms
        .requests()
        .into_iter()
        .map(|request| request.source["offers"].clone())
        .collect();
    assert_eq!(
        sources,
        [json!([
            {"title": "lampe", "url": "https://shop/lampe", "price": 12.5},
            {"title": "table", "url": "https://shop/table", "price": 24},
            {"title": "chaise", "url": "https://shop/chaise", "price": 40}
        ])]
    );
    let tasks: Vec<(String, Option<Value>)> = run
        .task_ids
        .iter()
        .map(|id| {
            let task = engine.task(id).unwrap().unwrap();
            (task.item.title, task.data)
        })
        .collect();
    assert_eq!(
        tasks,
        [
            (
                "lampe".to_owned(),
                Some(json!({"url": "https://shop/lampe"}))
            ),
            (
                "table".to_owned(),
                Some(json!({"url": "https://shop/table"}))
            ),
        ]
    );
}

// Given the direct tool-list loop with a bound of 2 and a note admitted
// When the process stops after three drained steps, reopens past the claim's lease and drains
// Then the search call was sent once, stock was called once for the first two offers in order,
//   two tasks exist and no stored node result contains the undeclared token
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restarted_tool_list_loop_after_three_drained_steps_keeps_calls_and_tasks_once() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (dir, clock, engine) = fresh();
    let tools = with_tools(&engine);
    propose(&engine, &search_direct_loop_workflow("bounded", 2), true).await;
    admit(&engine, &clock, "bounded", "cut", "desk").await;
    let drained = AtomicUsize::new(0);
    engine
        .drain_stopping(&move |_, _| drained.fetch_add(1, Ordering::SeqCst) < 3)
        .await
        .unwrap();
    engine.close();
    clock.advance(Duration::from_secs(90));
    let engine = reopen(&dir.path().join("engine.db"), &clock).await;
    engine.set_tools(tools.clone());
    engine.drain_runs().await.unwrap();
    assert_eq!(tools.calls_to("search"), ["desk"]);
    assert_eq!(tools.calls_to("stock"), ["lampe", "table"]);
    assert_eq!(engine.tasks(&TaskQuery::default()).unwrap().items.len(), 2);
    assert!(
        !engine
            .store
            .text_for_test("SELECT group_concat(result) FROM node_result")
            .unwrap()
            .contains("token")
    );
}

// Given the last JSON example in the workflow-steps skill and a scripted transform answering an
//   empty kept list
// When the cheap-offers workflow is proposed, approved and run on a note
// Then the run succeeds with no task and the transform received the three declared offers
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_documented_list_example_sends_three_declared_offers_when_none_are_kept() {
    let flow = documented_list_example();
    let (_dir, _clock, engine) = fresh();
    let _tools = with_tools(&engine);
    let transforms = with_transform_runner(&engine);
    transforms.push_reply(crate::ports::transform::TransformReply::Result(
        json!({"kept": []}),
    ));
    propose(&engine, &flow, true).await;
    let run = started(
        engine
            .run_owner_note("cheap-offers", "none", "desk", None)
            .await
            .unwrap(),
    );
    assert_eq!(run.state.as_deref(), Some("succeeded"));
    assert!(run.task_ids.is_empty());
    assert_eq!(
        transforms.requests()[0].source["offers"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

/// The last JSON definition of the skill's "Repeat steps for each item" section, which ends at
/// the next heading: the search, transform and loop example.
fn documented_list_example() -> Value {
    let skill = include_str!("../../../../../assistant/assets/skills/workflow-steps/SKILL.md");
    let from = skill
        .find("## Repeat steps for each item")
        .expect("the skill documents loops");
    let section = &skill[from..];
    let section = section[3..]
        .find("\n## ")
        .map_or(section, |next| &section[..next + 3]);
    let start = section
        .rfind("```json\n")
        .expect("the section ends with the list example")
        + 8;
    let end = start + section[start..].find("```").expect("the definition ends");
    serde_json::from_str(&section[start..end]).expect("documented JSON parses")
}
