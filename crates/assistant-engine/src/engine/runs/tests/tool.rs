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
            let item = request.arguments["item"].as_str().unwrap_or("").to_owned();
            self.requests.lock().unwrap().push(request);
            if item == "refuse" {
                return EffectOutcome::Failed(ToolFailure::Refused("no allow rule".into()));
            }
            if item == "outage" {
                return EffectOutcome::Failed(ToolFailure::Unavailable(
                    "the MCP server is not connected".into(),
                ));
            }
            *self.sent.lock().unwrap() += 1;
            let structured = match item.as_str() {
                "doubt" => return EffectOutcome::InDoubt,
                "lampe" => json!({"in_stock": true, "label": "Lampe en stock", "extra": "x"}),
                "carton" => json!({"in_stock": "yes", "label": "?"}),
                _ => json!({"in_stock": false, "label": "Rupture"}),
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
        (persona == "budget" && server == "catalogue" && name == "stock").then(|| ToolDescription {
            input_schema: Some(json!({
                "type": "object", "properties": {"item": {"type": "string"}},
                "required": ["item"], "additionalProperties": false
            })),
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

fn text(engine: &Engine, sql: &'static str) -> String {
    engine.store.text_for_test(sql).unwrap_or_default()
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
        change.sentence.contains("appelle l’outil catalogue/stock"),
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
