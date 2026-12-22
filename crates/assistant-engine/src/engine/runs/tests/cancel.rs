//! The owner cancels one run: at once when no worker holds it, at its next step boundary
//! otherwise, whatever keeps its workflow from starting work, and never as a failure.

use std::sync::Mutex;

use super::ask::{approved, pending_card};
use super::branch::{fresh, reopen, route, started};
use super::callable::callable_definition;
use super::*;
use crate::ports::actuator::{Actuator, ActuatorFuture, EffectClass, EffectOutcome};
use crate::ports::agents::{
    AgentFailure, AgentFuture, AgentRequest, BoundedAgentRequest, PersonaAgents,
};
use crate::ports::tools::{PersonaTools, ToolAnswer, ToolDescription, ToolFailure, ToolRequest};
use crate::{CardAnswered, Permit, RunCancelOutcome, WorkflowCall};
use assistant_api::web::{RunCancellation, RunCancelled, RunItem};

const BY_OWNER: Option<&str> = Some("cancelled_by_owner");

fn flow(id: &str, steps: Value) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"done": {"type": "boolean"}}, "steps": steps
    })
}

fn asking() -> Value {
    flow(
        "choix",
        json!([
            {"id": "tache", "task": {"create": {"assignee": "owner", "title": "event.payload.text",
                "category": "notes", "data": {}}}},
            {"id": "which", "ask": {"context": "event.payload.text", "options": ["keep", "drop"],
                "on_answer": {"keep": [{"id": "kept", "output": {"done": "True"}}],
                    "drop": [{"id": "dropped", "output": {"done": "False"}}]},
                "on_refused": [{"id": "refused", "output": {"done": "False"}}]}}
        ]),
    )
}

fn stock() -> Value {
    flow(
        "stock",
        json!([
            {"id": "stock", "tool": {"server": "catalogue", "name": "stock",
                "arguments": {"item": "event.payload.text"},
                "result": {"in_stock": {"type": "boolean"}}}},
            {"id": "mark", "output": {"done": "True"}}
        ]),
    )
}

fn simple(id: &str) -> Value {
    flow(id, json!([{"id": "mark", "output": {"done": "True"}}]))
}

/// `parent` calls `child`, which asks the owner; both are run by persona calls.
async fn parent_waiting_for_an_asking_child(engine: &Engine) -> (String, String) {
    let mut child = callable_definition("child", &["budget"], &[]);
    child["outputs"] = json!({"done": {"type": "boolean"}});
    child["steps"] = asking()["steps"].clone();
    child["steps"][0]["task"]["create"]["title"] = json!("event.payload.reference");
    child["steps"][1]["ask"]["context"] = json!("event.payload.reference");
    approved(engine, &child).await;
    let mut parent = callable_definition("parent", &["coordinator"], &[]);
    parent["outputs"] = json!({});
    parent["steps"] = json!([{"id": "invoke", "call": {"workflow": "child",
        "arguments": {"reference": "event.payload.reference"}}}]);
    approved(engine, &parent).await;
    let WorkflowCall::Admitted { run_id } = engine
        .call_workflow("coordinator", "r", "parent", json!({"reference": "R"}))
        .await
        .unwrap()
    else {
        panic!("the call is refused")
    };
    engine.drive_call_runs().await.unwrap();
    let child = only(engine, "child").id;
    (run_id, child)
}

fn item(engine: &Engine, run: &str) -> RunItem {
    engine.run(run).unwrap().unwrap().item
}

fn state(engine: &Engine, run: &str) -> String {
    item(engine, run).state
}

fn only(engine: &Engine, workflow: &str) -> RunItem {
    let query = RunQuery {
        workflow: Some(workflow.into()),
        ..RunQuery::default()
    };
    let [run] = <[_; 1]>::try_from(engine.runs(&query).unwrap().items).unwrap();
    run
}

fn preview(engine: &Engine, run: &str) -> RunCancellation {
    engine.run_cancellation(run).unwrap().unwrap()
}

fn text(engine: &Engine, sql: &'static str) -> String {
    engine.store.text_for_test(sql).unwrap_or_default()
}

async fn sql(engine: &Engine, statement: &str) {
    engine.store.execute_batch_for_test(statement.into()).await;
}

fn accepted(state: &str, cancel_requested: bool) -> RunCancelOutcome {
    RunCancelOutcome::Accepted(RunCancelled {
        state: state.into(),
        cancel_requested,
    })
}

async fn note(engine: &Engine, workflow: &str, words: &str) -> String {
    started(
        engine
            .run_owner_note(workflow, words, words, None)
            .await
            .unwrap(),
    )
    .run_id
}

/// Admits a note without driving its run, which stays queued.
async fn admit(engine: &Engine, clock: &ControlledClock, workflow: &str, words: &str) -> String {
    engine.install_owner_note().await.unwrap();
    let bytes = crate::notes::event(workflow, words, words, None, "2026-12-09T09:00:00Z").unwrap();
    engine
        .store
        .admit_owner_note(
            ParsedEvent::parse(&bytes).unwrap(),
            workflow.to_owned(),
            Arc::new(clock.clone()),
        )
        .await
        .unwrap();
    only(engine, workflow).id
}

/// Cancels from inside a driver's hook, which then goes on.
fn cancel_now(engine: &Engine, run: &str) -> bool {
    tokio::task::block_in_place(|| {
        tokio::runtime::Handle::current().block_on(engine.cancel_run(run))
    })
    .unwrap();
    true
}

fn failures(engine: &Engine) -> String {
    text(
        engine,
        "SELECT (SELECT CAST(SUM(failure_streak) AS TEXT) FROM workflow) || '/' ||
           (SELECT count(*) FROM task WHERE kind='incident')",
    )
}

/// A tool during whose call the owner cancels the run, then answered as the item says.
struct Interrupted(Mutex<Option<Engine>>);

impl Actuator for Interrupted {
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
        let engine = self.0.lock().unwrap().clone().unwrap();
        Box::pin(async move {
            for _ in 0..2 {
                assert_eq!(
                    engine.cancel_run(&request.requester).await.unwrap(),
                    accepted("running", true)
                );
            }
            let asked = item(&engine, &request.requester);
            assert!(asked.cancel_requested);
            match request.arguments["item"].as_str().unwrap() {
                "doute" => EffectOutcome::InDoubt,
                "erreur" => EffectOutcome::Failed(ToolFailure::Rejected(-1)),
                "illisible" => EffectOutcome::Succeeded(ToolAnswer {
                    structured: None,
                    is_error: true,
                }),
                _ => EffectOutcome::Succeeded(ToolAnswer {
                    structured: Some(json!({"in_stock": true})),
                    is_error: false,
                }),
            }
        })
    }
}

impl PersonaTools for Interrupted {
    fn describe(&self, _: &str, _: &str, _: &str) -> Option<ToolDescription> {
        Some(ToolDescription { input_schema: None })
    }
}

// Given a run waiting for an answer after it created a task
// When the owner reads what cancelling does, cancels it, and the card is then answered
// Then it ends at once as cancelled by the owner, its card is withdrawn and takes no answer, its
//   task is untouched, nothing counts as a failure, and cancelling again is refused
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_run_ends_at_once_with_its_card_withdrawn_and_its_task_kept() {
    let (_dir, _clock, engine) = fresh();
    approved(&engine, &asking()).await;
    sql(&engine, "UPDATE workflow SET failure_streak=2;").await;
    let run = note(&engine, "choix", "R-1").await;
    let card = pending_card(&engine, &run).await;
    let read = preview(&engine, &run);
    assert_eq!((read.state.as_str(), read.refusal), ("waiting", None));
    let said = read.sentences.join("\n");
    for expected in [
        "s’arrête tout de suite",
        "Questions en attente : 1",
        "Tâches créées par cette exécution : 1",
        "ne compte pas comme un échec",
    ] {
        assert!(said.contains(expected), "{expected} in {said}");
    }
    assert_eq!(
        engine.cancel_run(&run).await.unwrap(),
        accepted("cancelled", false)
    );
    let ended = item(&engine, &run);
    assert_eq!(
        (ended.state.as_str(), ended.failure_cause.as_deref()),
        ("cancelled", BY_OWNER)
    );
    assert_eq!(ended.finished_at.as_deref(), Some("2026-12-09T09:00:00Z"));
    assert!(!ended.cancel_requested);
    let answer = engine
        .answer_card(&card.id, &card.binding, "keep", Surface::Web)
        .await
        .unwrap();
    assert!(!matches!(answer, CardAnswered::Answered(_)), "{answer:?}");
    assert_eq!(
        text(&engine, "SELECT reason FROM card_withdrawal"),
        "run_cancelled"
    );
    engine.drain_runs().await.unwrap();
    assert_eq!(state(&engine, &run), "cancelled");
    assert_eq!(
        text(&engine, "SELECT state FROM task WHERE category='notes'"),
        "todo"
    );
    assert_eq!(failures(&engine), "2/0");
    assert_eq!(
        engine.cancel_run(&run).await.unwrap(),
        RunCancelOutcome::Finished
    );
    assert_eq!(
        preview(&engine, &run).refusal.as_deref(),
        Some("run_finished")
    );
    assert_eq!(
        engine.cancel_run("inconnue").await.unwrap(),
        RunCancelOutcome::Missing
    );
    assert_eq!(engine.run_cancellation("inconnue").unwrap(), None);
    assert_eq!(
        text(
            &engine,
            "SELECT group_concat(json_extract(projection,'$.action') || '@' ||
               json_extract(projection,'$.at')) FROM change_log WHERE entity_type='run'"
        ),
        "cancelled@1796806800000"
    );
}

// Given a run whose card the owner just answered, not driven yet
// When the owner cancels it
// Then the answer stays recorded and none of its branches runs
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_answered_just_before_is_still_cancelled() {
    let (_dir, _clock, engine) = fresh();
    approved(&engine, &asking()).await;
    let run = note(&engine, "choix", "R-1").await;
    let card = pending_card(&engine, &run).await;
    engine
        .answer_card(&card.id, &card.binding, "keep", Surface::Web)
        .await
        .unwrap();
    assert_eq!(
        engine.cancel_run(&run).await.unwrap(),
        accepted("cancelled", false)
    );
    engine.drain_runs().await.unwrap();
    assert_eq!(route(&engine, &run).0, ["tache"]);
    assert_eq!(state(&engine, &run), "cancelled");
}

// Given a run waiting for an instant
// When the owner cancels it and the instant passes
// Then it never wakes
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancelled_schedule_never_wakes() {
    let (_dir, clock, engine) = fresh();
    approved(
        &engine,
        &flow(
            "delai",
            json!([{"id": "wait", "schedule": {"in_minutes": 1}},
                {"id": "after", "output": {"done": "True"}}]),
        ),
    )
    .await;
    let run = note(&engine, "delai", "R-1").await;
    assert_eq!(state(&engine, &run), "waiting");
    assert_eq!(
        engine.cancel_run(&run).await.unwrap(),
        accepted("cancelled", false)
    );
    assert_eq!(engine.store.next_schedule().unwrap(), None);
    clock.advance(Duration::from_secs(120));
    assert_eq!(engine.drain_runs().await.unwrap(), 0);
    assert_eq!(state(&engine, &run), "cancelled");
}

// Given a parent waiting for a child that waits for the owner
// When the owner cancels the child, or the parent
// Then the parent of the cancelled child fails as for any cancelled child; the child of the
//   cancelled parent ends too, its card withdrawn, and only the run the owner named says so
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_reaches_the_caller_and_the_called_run() {
    let (_dir, _clock, engine) = fresh();
    let (parent, child) = parent_waiting_for_an_asking_child(&engine).await;
    let said = preview(&engine, &child).sentences.join("\n");
    assert!(
        said.contains(&parent) && said.contains("échouera"),
        "{said}"
    );
    engine.cancel_run(&child).await.unwrap();
    engine.drive_call_runs().await.unwrap();
    let told = item(&engine, &parent);
    assert_eq!(told.state, "failed");
    assert_eq!(
        told.failure_cause,
        Some(format!("child workflow run {child} ended cancelled"))
    );

    let (_dir, _clock, engine) = fresh();
    let (parent, child) = parent_waiting_for_an_asking_child(&engine).await;
    let said = preview(&engine, &parent).sentences.join("\n");
    assert!(said.contains(&child), "{said}");
    assert_eq!(
        engine.cancel_run(&parent).await.unwrap(),
        accepted("cancelled", false)
    );
    engine.drive_call_runs().await.unwrap();
    assert_eq!(item(&engine, &parent).failure_cause.as_deref(), BY_OWNER);
    let ended = item(&engine, &child);
    assert_eq!(
        (ended.state.as_str(), ended.failure_cause),
        ("cancelled", None)
    );
    assert_eq!(
        text(
            &engine,
            "SELECT group_concat(state) FROM card WHERE run_id IS NOT NULL"
        ),
        "withdrawn"
    );
    assert_eq!(failures(&engine), "0/0");
}

// Given a run whose tool call is under way when the owner cancels it, twice
// When the call answers, is rejected, answers unusably, or leaves its outcome unknown
// Then what the call did stays recorded; the run ends cancelled by the owner and no later step
//   runs, without counting a failure, except for the unknown outcome: it is stopped with its
//   incident, never cancelled
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_run_ends_after_its_step_and_an_unknown_outcome_keeps_its_incident() {
    for (words, ended, effect, incidents) in [
        ("lampe", "cancelled", "sent", "2/0"),
        ("erreur", "cancelled", "failed", "2/0"),
        ("illisible", "cancelled", "sent", "2/0"),
        ("doute", "stopped", "unknown", "2/1"),
    ] {
        let (_dir, _clock, engine) = fresh();
        engine.set_tools(Arc::new(Interrupted(Mutex::new(Some(engine.clone())))));
        approved(&engine, &stock()).await;
        sql(&engine, "UPDATE workflow SET failure_streak=2;").await;
        let run = note(&engine, "stock", words).await;
        let item = item(&engine, &run);
        assert_eq!(item.state, ended, "{words}");
        assert_eq!(item.failure_cause.as_deref(), BY_OWNER, "{words}");
        assert_eq!(text(&engine, "SELECT state FROM effect"), effect, "{words}");
        assert_eq!(failures(&engine), incidents, "{words}");
        assert!(
            route(&engine, &run).1.is_empty(),
            "{words}: a later step ran"
        );
        assert_eq!(
            text(
                &engine,
                "SELECT group_concat(json_extract(projection,'$.action')) FROM change_log
                 WHERE entity_type='run'"
            ),
            "cancel_requested",
            "{words}: asking twice is one request"
        );
    }
}

// Given a run at its last step, or with every step committed, when the owner cancels it
// When the driver goes on
// Then it ends cancelled, never succeeded
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_racing_with_the_last_step_wins() {
    for at_end in [false, true] {
        let (_dir, clock, engine) = fresh();
        approved(&engine, &simple("tri")).await;
        let run = admit(&engine, &clock, "tri", "R-1").await;
        let owner = engine.clone();
        if at_end {
            let cancel = move |run: &str| cancel_now(&owner, run);
            engine.drain_with(&cancel).await.unwrap();
        } else {
            let cancel = move |run: &str, _: &str| cancel_now(&owner, run);
            engine.drain_stopping(&cancel).await.unwrap();
        }
        let ended = item(&engine, &run);
        assert_eq!(ended.state, "cancelled", "at the end: {at_end}");
        assert_eq!(ended.failure_cause.as_deref(), BY_OWNER);
    }
}

// Given a run about to ask the owner when the cancellation is asked for
// When the driver reaches the question
// Then no card appears and the run ends cancelled instead of waiting for an answer
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_asked_to_stop_never_parks_on_a_question() {
    let (_dir, clock, engine) = fresh();
    approved(&engine, &asking()).await;
    let run = admit(&engine, &clock, "choix", "R-1").await;
    let owner = engine.clone();
    let cancel = move |id: &str, step: &str| step != "which" || cancel_now(&owner, id);
    engine.drain_stopping(&cancel).await.unwrap();
    assert_eq!(state(&engine, &run), "cancelled");
    assert_eq!(super::ask::step_cards(&engine), 0);
}

// Given a run a release without this cancellation asked to stop, which then parked on a question
// When the owner opens its cancellation, and cancels it
// Then the page may offer it, and it ends at once with its question withdrawn
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_parked_after_an_earlier_stop_is_ended_by_the_owner() {
    let (_dir, clock, engine) = fresh();
    approved(&engine, &asking()).await;
    let run = admit(&engine, &clock, "choix", "R-1").await;
    engine.drain_runs().await.unwrap();
    assert_eq!(state(&engine, &run), "waiting");
    sql(&engine, "UPDATE run SET cancel_requested=1;").await;
    let facts = engine.run_cancellation(&run).unwrap().unwrap();
    assert!(!facts.cancel_requested, "{facts:?}");
    assert!(cancel_now(&engine, &run));
    assert_eq!(state(&engine, &run), "cancelled");
    assert_eq!(super::ask::step_cards(&engine), 1, "kept, withdrawn");
    let pending = text(
        &engine,
        "SELECT CAST(count(*) AS TEXT) FROM card WHERE state='pending'",
    );
    assert_eq!(pending, "0");
}

// Given a queued run
// When its claim and its cancellation race
// Then either order ends it cancelled, and no step runs
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_racing_with_the_claim_always_cancels() {
    for _ in 0..8 {
        let (_dir, clock, engine) = fresh();
        approved(&engine, &simple("tri")).await;
        let run = admit(&engine, &clock, "tri", "R-1").await;
        let (cancelled, drained) = tokio::join!(engine.cancel_run(&run), engine.drain_runs());
        drained.unwrap();
        let state = state(&engine, &run);
        match cancelled.unwrap() {
            RunCancelOutcome::Accepted(_) => assert_eq!(state, "cancelled"),
            RunCancelOutcome::Finished => assert_eq!(state, "succeeded"),
            RunCancelOutcome::Missing => panic!("the run exists"),
        }
    }
}

// Given a queued run, or one asked to stop whose process died, while its workflow is paused,
//   retired or invalidated, its persona paused, or another run of a one-at-a-time workflow is
//   ahead of it
// When the owner cancels it, and the host starts again after the claim expired
// Then it ends cancelled by the owner
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_that_holds_a_workflow_keeps_a_cancelled_run_pending() {
    let ahead = "INSERT INTO event(admission_id,source_id,event_id,kind,kind_version,trust,occurred,received,admission_sequence,content_hash,payload)
          SELECT 900,source_id,'ahead',kind,kind_version,trust,occurred,received,900,content_hash,payload FROM event LIMIT 1;
        INSERT INTO run(id,event_admission_id,workflow_id,definition_version,state,admission_sequence,remaining_allowance_ms,wait_reason,next_node)
          VALUES ('ahead',900,'tri',1,'waiting',0+1,1000,'ask','mark');
        UPDATE run SET admission_sequence=5000 WHERE id<>'ahead';
        UPDATE workflow SET mode='queued';";
    for hold in [
        "INSERT INTO workflow_pause_control(workflow_id,paused) VALUES ('tri',1);",
        "UPDATE workflow SET state='disabled';",
        "UPDATE workflow SET state='invalid', failure_streak=3;",
        "UPDATE persona SET state='paused' WHERE id='budget';",
        ahead,
    ] {
        for running in [false, true] {
            let (dir, clock, engine) = fresh();
            approved(&engine, &simple("tri")).await;
            let run = admit(&engine, &clock, "tri", "R-1").await;
            if running {
                engine.drain_stopping(&|_, _| false).await.unwrap();
                assert_eq!(state(&engine, &run), "running");
            }
            sql(&engine, hold).await;
            let expected = if running {
                accepted("running", true)
            } else {
                accepted("cancelled", false)
            };
            assert_eq!(engine.cancel_run(&run).await.unwrap(), expected, "{hold}");
            engine.close();
            clock.advance(Duration::from_secs(90));
            let engine = reopen(&dir.path().join("engine.db"), &clock).await;
            engine.drain_runs().await.unwrap();
            let ended = item(&engine, &run);
            assert_eq!(ended.state, "cancelled", "running: {running}, {hold}");
            assert_eq!(ended.failure_cause.as_deref(), BY_OWNER, "{hold}");
        }
    }
}

// Given a run a dead process left claimed, whose source has no worker of its own any more
// When its claim has expired and the owner cancels it
// Then it ends at once; with a call under way, the recovery loop stops it with its incident
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_nobody_advances_any_more_can_be_cancelled() {
    for doubt in [false, true] {
        let (_dir, clock, engine) = fresh();
        engine.set_tools(Arc::new(Interrupted(Mutex::new(Some(engine.clone())))));
        approved(&engine, &stock()).await;
        let run = admit(&engine, &clock, "stock", "lampe").await;
        engine.drain_stopping(&|_, _| false).await.unwrap();
        sql(
            &engine,
            "INSERT INTO source(id,kind) VALUES ('source.prix','http');
             UPDATE event SET source_id='source.prix';",
        )
        .await;
        if doubt {
            sql(
                &engine,
                "INSERT INTO effect(id,run_id,node_id,iteration,attempt,effect_class,state)
                   SELECT 'tool:x', id, 'stock', 0, 0, 'non_idempotent', 'dispatching' FROM run;",
            )
            .await;
        }
        clock.advance(Duration::from_secs(90));
        let expected = if doubt {
            accepted("running", true)
        } else {
            accepted("cancelled", false)
        };
        assert_eq!(engine.cancel_run(&run).await.unwrap(), expected);
        if doubt {
            let worker = tokio::spawn(engine.clone().run_event_runs());
            tokio::time::timeout(Duration::from_secs(5), async {
                while state(&engine, &run) == "running" {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("the recovery loop reaches the run");
            worker.abort();
            assert_eq!(state(&engine, &run), "stopped");
            assert_eq!(failures(&engine), "0/1");
        }
    }
}

/// A persona that dispatches a writing tool, then is cut off before its outcome is recorded.
struct Cut;

impl PersonaAgents for Cut {
    fn serves(&self, _: &str) -> bool {
        true
    }
    fn run(&self, _: AgentRequest) -> AgentFuture<'_> {
        unreachable!()
    }
    fn run_bounded(&self, request: BoundedAgentRequest) -> AgentFuture<'_> {
        Box::pin(async move {
            assert!(request.observer.dispatched("id", "bash").await);
            Err(AgentFailure::Cancelled)
        })
    }
}

// Given a persona's writing call whose outcome was never recorded, its run back in the queue
// When the owner cancels the run
// Then it is not reported as cancelled: the incident of the unknown outcome is opened, and it
//   does not count towards the three failures
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_run_with_a_persona_call_in_doubt_is_never_cleanly_cancelled() {
    let (_dir, clock, engine) = fresh();
    engine.set_agents(Arc::new(Cut));
    approved(
        &engine,
        &flow(
            "tri",
            json!([{"id": "classer", "agent": {"goal": "Classe.", "arguments": {},
                "tools": ["bash"], "max_turns": 2, "max_output_tokens": 64, "timeout_s": 15}},
                {"id": "mark", "output": {"done": "True"}}]),
        ),
    )
    .await;
    sql(&engine, "UPDATE workflow SET failure_streak=2;").await;
    let run = note(&engine, "tri", "R-1").await;
    clock.advance(Duration::from_secs(90));
    sql(
        &engine,
        "UPDATE run SET state='queued', claim_owner=NULL, claim_expiry=NULL;",
    )
    .await;
    let said = preview(&engine, &run).sentences.join("\n");
    assert!(said.contains("incident"), "{said}");
    assert_eq!(
        engine.cancel_run(&run).await.unwrap(),
        accepted("queued", true)
    );
    engine.drain_runs().await.unwrap();
    let ended = item(&engine, &run);
    assert_eq!(
        (ended.state.as_str(), ended.failure_cause.as_deref()),
        ("failed", Some("effect_unknown"))
    );
    assert_eq!(failures(&engine), "2/1");
    assert_eq!(
        engine.workflow("tri").unwrap().unwrap().item.state,
        "enabled"
    );
}

// Given a run held by its persona's pause, which has no version yet
// When the owner cancels it and the persona is resumed
// Then it ends cancelled and never starts
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_run_is_cancelled_at_once() {
    let (_dir, clock, engine) = fresh();
    approved(&engine, &simple("tri")).await;
    let run = admit(&engine, &clock, "tri", "R-1").await;
    sql(
        &engine,
        "UPDATE run SET state='held', definition_version=NULL, remaining_allowance_ms=NULL;",
    )
    .await;
    assert_eq!(
        engine.cancel_run(&run).await.unwrap(),
        accepted("cancelled", false)
    );
    engine.drain_runs().await.unwrap();
    assert_eq!(item(&engine, &run).failure_cause.as_deref(), BY_OWNER);
}

// Given a run the owner cancelled
// When 31 days pass
// Then the purge erases its detail, and it still says the owner cancelled it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_purge_erases_a_cancelled_run_and_keeps_who_cancelled_it() {
    let (_dir, clock, engine) = fresh();
    approved(&engine, &simple("tri")).await;
    let run = admit(&engine, &clock, "tri", "R-1").await;
    engine.cancel_run(&run).await.unwrap();
    let mut erased = 0;
    for _ in 0..31 {
        clock.advance(Duration::from_secs(24 * 60 * 60));
        erased += engine.purge_finished_runs().await.unwrap();
    }
    assert_eq!(erased, 1);
    let kept = item(&engine, &run);
    assert!(kept.detail_erased_at.is_some());
    assert_eq!(
        (kept.state.as_str(), kept.failure_cause.as_deref()),
        ("cancelled", BY_OWNER)
    );
}

// Given a restored home with a parent run waiting for the run it called, one stopped during an
//   agent's call that may have acted, and one stopped during a read, their workflow two failures
//   away from being stopped
// When the first start is settled, twice for the same restore
// Then all of them end stopped by the restore, once; the agent's call has its incident and the
//   read none; the failure streak has not moved and nothing is left to drive
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restored_home_stops_nested_runs_and_settles_their_calls() {
    let (_dir, clock, engine) = fresh();
    let (parent, child) = parent_waiting_for_an_asking_child(&engine).await;
    approved(&engine, &simple("simple")).await;
    for reference in ["agent", "read"] {
        let bytes =
            crate::notes::event("simple", reference, "x", None, "2026-12-09T09:00:00Z").unwrap();
        engine
            .store
            .admit_owner_note(
                ParsedEvent::parse(&bytes).unwrap(),
                "simple".into(),
                Arc::new(clock.clone()),
            )
            .await
            .unwrap();
    }
    sql(
        &engine,
        "UPDATE workflow SET failure_streak=2 WHERE id='simple';
         UPDATE run SET state='running', next_node='mark', claim_owner='gone', claim_expiry=1
           WHERE workflow_id='simple';
         INSERT INTO agent_call(run_id,step_id,seq,iteration,tool,read_only,dispatched_at)
           SELECT id,'mark',1,0,'mail/send',0,1 FROM run WHERE workflow_id='simple' ORDER BY id LIMIT 1;
         INSERT INTO effect(id,run_id,node_id,iteration,attempt,effect_class,state)
           SELECT 'read',id,'mark',0,0,'read','dispatching' FROM run
           WHERE workflow_id='simple' ORDER BY id DESC LIMIT 1;",
    )
    .await;
    let home = crate::RestoredHome {
        id: "r1".into(),
        backup_ms: 0,
        position: crate::restored_position(engine.database_path()).unwrap(),
    };
    for expected in [
        crate::RestoreSettled::Stopped(4),
        crate::RestoreSettled::Already,
    ] {
        let settled = engine.settle_restored(home.clone(), vec![]).await;
        assert_eq!(settled.unwrap(), expected);
    }
    for run in [&parent, &child] {
        assert_eq!(state(&engine, run), "stopped");
        assert_eq!(
            item(&engine, run).failure_cause.as_deref(),
            Some("home_restored")
        );
    }
    assert_eq!(
        text(&engine, "SELECT group_concat(DISTINCT state) FROM run"),
        "stopped"
    );
    assert_eq!(
        text(
            &engine,
            "SELECT group_concat(category) FROM (SELECT category FROM task WHERE kind='incident' ORDER BY category)"
        ),
        "effect_recovery,home_restored"
    );
    assert_eq!(text(&engine, "SELECT state FROM effect"), "failed");
    assert_eq!(
        text(
            &engine,
            "SELECT CAST(failure_streak AS TEXT) || state FROM workflow WHERE id='simple'"
        ),
        "2enabled"
    );
    clock.advance(Duration::from_secs(3600));
    engine.drain_runs().await.unwrap();
    engine.drive_call_runs().await.unwrap();
    assert_eq!(
        text(&engine, "SELECT group_concat(DISTINCT state) FROM run"),
        "stopped"
    );
}
