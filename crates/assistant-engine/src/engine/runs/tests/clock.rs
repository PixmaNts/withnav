//! Workflows woken once by the clock at the instant their approved version names.

use std::sync::Mutex;

use time::format_description::well_known::Rfc3339;

use super::branch::{fresh, reopen};
use super::*;
use crate::Permit;
use crate::ports::actuator::{Actuator, ActuatorFuture, EffectClass, EffectOutcome};
use crate::ports::tools::{PersonaTools, ToolAnswer, ToolDescription, ToolFailure, ToolRequest};

/// 2026-12-09 at `hour`:`minute` in Paris, as RFC 3339 with Paris's offset; `morning()` is 10:00.
fn paris(hour: u8, minute: u8) -> String {
    format!("2026-12-09T{hour:02}:{minute:02}:00+01:00")
}

/// A workflow `id` of Budget's, woken once at `at`, that writes the hour it runs at.
fn clock_workflow(id: &str, at: &str) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "clock.once@1", "at": at}], "limits": {"allowance_s": 60},
        "outputs": {"hour": {"type": "integer"}},
        "steps": [{"id": "stamp", "output": {"hour": "dates.hour(now)"}}]
    })
}

fn text(engine: &Engine, sql: &'static str) -> String {
    engine.store.text_for_test(sql).unwrap_or_default()
}

fn clock_of(engine: &Engine, id: &str) -> assistant_api::web::ClockWake {
    engine.workflow(id).unwrap().unwrap().item.clock.unwrap()
}

/// The runs of `workflow`, as `(id, state)`.
fn runs_of(engine: &Engine, workflow: &str) -> Vec<(String, String)> {
    let query = RunQuery {
        workflow: Some(workflow.into()),
        ..RunQuery::default()
    };
    engine
        .runs(&query)
        .unwrap()
        .items
        .into_iter()
        .map(|r| (r.id, r.state))
        .collect()
}

async fn approved(engine: &Engine, workflow: &Value) {
    propose(engine, workflow, true).await;
}

// Given a workflow proposed to wake once at 11:00 Paris, an hour ahead
// When its card is read, it is approved, the clock is woken before and after the instant, and
//   twice more at once after it
// Then the card names the instant as written and expires by it; nothing runs before the
//   instant; at it, one run on that version, whose `now` is the instant; the owner's view says
//   scheduled, then started with its run; no other wake adds a run
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_clock_workflow_runs_once_at_its_instant() {
    let (_dir, clock, engine) = fresh();
    let at = paris(11, 0);
    let Proposal::Proposed { card, .. } = engine
        .propose_workflow(serde_json::to_vec(&clock_workflow("matin", &at)).unwrap())
        .await
        .unwrap()
    else {
        panic!("the clock workflow is refused");
    };
    let sentence = &card.change.as_ref().unwrap().sentence;
    assert!(
        sentence.starts_with(&format!("Une fois, à {at} :")),
        "{sentence}"
    );
    let expires = time::OffsetDateTime::parse(&card.expires_at, &Rfc3339).unwrap();
    let instant = time::OffsetDateTime::parse(&at, &Rfc3339).unwrap();
    assert!(expires <= instant, "{} after {at}", card.expires_at);
    engine
        .answer_card(&card.id, &card.binding, "approve", Surface::Web)
        .await
        .unwrap();
    let view = clock_of(&engine, "matin");
    assert_eq!(
        (view.at.as_str(), view.state.as_str()),
        (at.as_str(), "scheduled")
    );
    assert_eq!(engine.wake_due_clocks().await.unwrap(), 0);
    assert!(runs_of(&engine, "matin").is_empty());

    clock.advance(Duration::from_secs(2 * 3600));
    assert_eq!(engine.wake_due_clocks().await.unwrap(), 1);
    let (first, second) = tokio::join!(engine.wake_due_clocks(), engine.wake_due_clocks());
    assert_eq!(first.unwrap() + second.unwrap(), 0);
    let runs = runs_of(&engine, "matin");
    assert_eq!(runs.len(), 1, "one run for one instant");
    assert_eq!(runs[0].1, "succeeded");
    let detail = engine.run(&runs[0].0).unwrap().unwrap();
    assert_eq!(detail.item.event_kind.as_deref(), Some("clock.once@1"));
    assert_eq!(
        detail.item.occurred_at.as_deref(),
        Some("2026-12-09T10:00:00Z")
    );
    assert_eq!(detail.item.definition_version, Some(1));
    assert_eq!(
        detail.outputs[0].value,
        json!(11),
        "now is the instant, not the wake"
    );
    let view = clock_of(&engine, "matin");
    assert_eq!(
        (
            view.state.as_str(),
            view.run_id.as_deref(),
            view.run_state.as_deref()
        ),
        ("started", Some(runs[0].0.as_str()), Some("succeeded"))
    );
    assert_eq!(
        text(
            &engine,
            "SELECT event_id || ' ' || payload FROM event WHERE source_id='clock'"
        ),
        "once:matin:1 {}"
    );
}

// Given two clock workflows, at 11:00 and 13:00, and an owner's note admitted to a third
//   workflow but not driven
// When the clock is woken at 12:00
// Then only the 11:00 workflow runs: the other still waits, and the note's run is left to its
//   own drain
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_clock_wakes_only_the_workflows_whose_instant_came() {
    let (_dir, clock, engine) = fresh();
    approved(&engine, &clock_workflow("onze", &paris(11, 0))).await;
    approved(&engine, &clock_workflow("treize", &paris(13, 0))).await;
    let note = json!({
        "lang": 1, "kind": "workflow", "id": "note", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"seen": {"type": "boolean"}},
        "steps": [{"id": "seen", "output": {"seen": "True"}}]
    });
    approved(&engine, &note).await;
    let bytes = crate::notes::event("note", "N-1", "Bonjour", "2026-12-09T09:00:00Z").unwrap();
    engine
        .store
        .admit_owner_note(
            ParsedEvent::parse(&bytes).unwrap(),
            "note".into(),
            Arc::new(clock.clone()),
        )
        .await
        .unwrap();
    clock.advance(Duration::from_secs(2 * 3600));
    assert_eq!(engine.wake_due_clocks().await.unwrap(), 1);
    assert_eq!(runs_of(&engine, "onze").len(), 1);
    assert!(runs_of(&engine, "treize").is_empty());
    assert_eq!(clock_of(&engine, "treize").state, "scheduled");
    assert_eq!(
        runs_of(&engine, "note")[0].1,
        "queued",
        "not the clock's to drive"
    );
}

// Given a home with the clock kind installed
// When workflows name an instant passed, one more than a year away, one without an offset, a
//   clock subscription without instant or beside another, an instant on another kind, or read
//   the clock's event
// Then each is refused before any card
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_clock_instant_outside_the_contract_is_refused_before_any_card() {
    let (_dir, _clock, engine) = fresh();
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
    let mut reads = clock_workflow("e", &paris(11, 0));
    reads["outputs"] = json!({"what": {"type": "string"}});
    reads["steps"] = json!([{"id": "what", "output": {"what": "event.payload.text"}}]);
    let mut beside = clock_workflow("f", &paris(11, 0));
    beside["subscribe"] = json!([
        {"event": "clock.once@1", "at": paris(11, 0)}, {"event": "owner.note@1"}
    ]);
    let mut on_note = clock_workflow("g", &paris(11, 0));
    on_note["subscribe"] = json!([{"event": "owner.note@1", "at": paris(11, 0)}]);
    let mut bare = clock_workflow("h", &paris(11, 0));
    bare["subscribe"] = json!([{"event": "clock.once@1"}]);
    for (workflow, code) in [
        (clock_workflow("a", &paris(9, 0)), "instant_passed"),
        (
            clock_workflow("b", "2028-01-01T00:00:00Z"),
            "instant_too_far",
        ),
        (
            clock_workflow("c", "2026-12-09T11:00:00"),
            "invalid_instant",
        ),
        (reads, "event_schema_unavailable"),
        (beside, "clock_not_alone"),
        (on_note, "unexpected_instant"),
        (bare, "missing_instant"),
    ] {
        let found = propose(workflow).await;
        assert!(found.contains(&code.to_owned()), "{code}: {found:?}");
    }
    assert_eq!(
        text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM card"),
        "0"
    );
}

// Given a clock workflow at 10:30 whose card waits
// When the owner approves it at 10:31
// Then the card has expired: nothing is activated and the clock never wakes it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_card_approved_after_its_instant_activates_nothing() {
    let (_dir, clock, engine) = fresh();
    let Proposal::Proposed { card, .. } = engine
        .propose_workflow(serde_json::to_vec(&clock_workflow("vite", &paris(10, 30))).unwrap())
        .await
        .unwrap()
    else {
        panic!("refused");
    };
    clock.advance(Duration::from_secs(31 * 60));
    let answered = engine
        .answer_card(&card.id, &card.binding, "approve", Surface::Web)
        .await
        .unwrap();
    assert!(
        matches!(answered, crate::CardAnswered::NotPending(_)),
        "{answered:?}"
    );
    assert!(engine.workflow("vite").unwrap().is_none());
    assert_eq!(engine.wake_due_clocks().await.unwrap(), 0);
    assert_eq!(
        text(
            &engine,
            "SELECT CAST(COUNT(*) AS TEXT) FROM event WHERE source_id='clock'"
        ),
        "0"
    );
}

// Given a clock workflow at 11:00, and an engine closed before it
// When the engine is reopened at 14:00, its worker started, then reopened again
// Then the instant is caught up once, with its own time; the second start adds nothing
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_instant_missed_while_stopped_is_caught_up_once() {
    let (dir, clock, engine) = fresh();
    approved(&engine, &clock_workflow("matin", &paris(11, 0))).await;
    engine.close();
    clock.advance(Duration::from_secs(4 * 3600));
    let engine = reopen(&dir.path().join("engine.db"), &clock).await;
    let worker = tokio::spawn(engine.clone().run_clock());
    for _ in 0..100 {
        if runs_of(&engine, "matin")
            .first()
            .is_some_and(|(_, s)| s == "succeeded")
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    worker.abort();
    let runs = runs_of(&engine, "matin");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].1, "succeeded");
    let detail = engine.run(&runs[0].0).unwrap().unwrap();
    assert_eq!(detail.outputs[0].value, json!(11));
    engine.close();
    let engine = reopen(&dir.path().join("engine.db"), &clock).await;
    assert_eq!(engine.wake_due_clocks().await.unwrap(), 0);
    assert_eq!(runs_of(&engine, "matin").len(), 1);
}

// Given a clock worker running and a workflow approved while it sleeps
// When the clock reaches the workflow's instant
// Then the worker, woken by the approval, runs it at its instant
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_worker_wakes_a_workflow_approved_while_it_sleeps() {
    let (_dir, clock, engine) = fresh();
    let worker = tokio::spawn(engine.clone().run_clock());
    approved(&engine, &clock_workflow("matin", &paris(10, 20))).await;
    clock.advance(Duration::from_secs(25 * 60));
    for _ in 0..100 {
        if !runs_of(&engine, "matin").is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    worker.abort();
    assert_eq!(runs_of(&engine, "matin").len(), 1);
}

// Given a clock workflow whose persona is paused, then one disabled, at their instant
// When the clock is woken, then again once the persona is enabled again and the workflow
//   enabled again
// Then nothing is admitted while they do not take it (the view says due), and the same instant
//   of the same version runs once they do
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_or_disabled_workflow_keeps_its_instant_until_it_takes_it() {
    for (hold, release) in [
        (
            "UPDATE persona SET state='paused' WHERE id='budget';",
            "UPDATE persona SET state='enabled' WHERE id='budget';",
        ),
        (
            "UPDATE workflow SET state='disabled' WHERE id='matin';",
            "UPDATE workflow SET state='enabled' WHERE id='matin';",
        ),
    ] {
        let (_dir, clock, engine) = fresh();
        approved(&engine, &clock_workflow("matin", &paris(11, 0))).await;
        engine.store.execute_batch_for_test(hold.into()).await;
        clock.advance(Duration::from_secs(2 * 3600));
        assert_eq!(engine.wake_due_clocks().await.unwrap(), 0, "{hold}");
        assert!(runs_of(&engine, "matin").is_empty(), "{hold}");
        assert_eq!(clock_of(&engine, "matin").state, "due");
        engine.store.execute_batch_for_test(release.into()).await;
        assert_eq!(engine.wake_due_clocks().await.unwrap(), 1, "{release}");
        let runs = runs_of(&engine, "matin");
        assert_eq!(runs.len(), 1);
        let detail = engine.run(&runs[0].0).unwrap().unwrap();
        assert_eq!(detail.item.definition_version, Some(1));
        assert_eq!(detail.outputs[0].value, json!(11));
    }
}

/// A host offering Budget `catalogue/stock`, which answers in stock; every call recorded.
#[derive(Default)]
struct Stock(Mutex<Vec<ToolRequest>>);

impl Actuator for Stock {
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
            self.0.lock().unwrap().push(request);
            EffectOutcome::Succeeded(ToolAnswer {
                structured: Some(json!({"in_stock": true})),
                is_error: false,
            })
        })
    }
}

impl PersonaTools for Stock {
    fn describe(&self, persona: &str, server: &str, name: &str) -> Option<ToolDescription> {
        (persona == "budget" && server == "catalogue" && name == "stock").then(|| ToolDescription {
            input_schema: Some(
                json!({"type": "object", "properties": {"item": {"type": "string"}}}),
            ),
        })
    }
}

/// A workflow woken at `at` that asks the catalogue about a constant item and branches on it.
fn stock_at(id: &str, at: &str) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "clock.once@1", "at": at}], "limits": {"allowance_s": 60},
        "outputs": {"available": {"type": "boolean"}},
        "steps": [
            {"id": "stock", "tool": {"server": "catalogue", "name": "stock",
                "arguments": {"item": "'lampe'"}, "result": {"in_stock": {"type": "boolean"}}}},
            {"id": "check", "if": "stock.in_stock",
             "then": [{"id": "yes", "output": {"available": "True"}}],
             "else": [{"id": "no", "output": {"available": "False"}}]}
        ]
    })
}

// Given two clock workflows calling the catalogue tool, the second's run cancelled by the owner
//   after its instant was admitted and before it was driven
// When the clock wakes them, then again
// Then the first calls the tool once with its constant argument and branches on the answer;
//   the cancelled one ends cancelled with no call; no wake calls again
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_clock_workflow_calls_its_tool_once_and_a_cancelled_one_never() {
    let (_dir, clock, engine) = fresh();
    let tools = Arc::new(Stock::default());
    engine.set_tools(tools.clone());
    approved(&engine, &stock_at("stock-a", &paris(11, 0))).await;
    approved(&engine, &stock_at("stock-b", &paris(11, 0))).await;
    clock.advance(Duration::from_secs(2 * 3600));
    engine.install_clock().await.unwrap();
    let pending = engine
        .store
        .pending_clock()
        .unwrap()
        .into_iter()
        .find(|p| p.workflow == "stock-b")
        .unwrap();
    let due = time::OffsetDateTime::parse(&pending.at, &Rfc3339).unwrap();
    let due = i64::try_from(due.unix_timestamp_nanos() / 1_000_000).unwrap();
    engine
        .store
        .admit_clock(pending, due, Arc::new(clock.clone()))
        .await
        .unwrap();
    engine
        .store
        .execute_batch_for_test(
            "UPDATE run SET cancel_requested=1 WHERE workflow_id='stock-b';".into(),
        )
        .await;
    assert_eq!(engine.wake_due_clocks().await.unwrap(), 2);
    assert_eq!(engine.wake_due_clocks().await.unwrap(), 0);
    assert_eq!(runs_of(&engine, "stock-a")[0].1, "succeeded");
    assert_eq!(runs_of(&engine, "stock-b")[0].1, "cancelled");
    let calls = tools.0.lock().unwrap().clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].arguments["item"], "lampe");
    let run = &runs_of(&engine, "stock-a")[0].0;
    assert_eq!(
        engine.run(run).unwrap().unwrap().outputs[0].value,
        json!(true)
    );
}
