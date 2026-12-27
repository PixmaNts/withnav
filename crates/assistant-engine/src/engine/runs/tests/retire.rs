//! The owner retires a workflow and brings it back: no trigger starts it meanwhile, what was
//! already admitted finishes, and coming back never catches up.

use assistant_api::web::{WorkflowRetirement, WorkflowRetirementRequest};

use super::branch::fresh;
use super::callable::callable_definition;
use super::*;
use crate::engine::{
    Finish, NewTask, WorkflowRetirementAction as Action, WorkflowRetirementOutcome as Outcome,
};
use crate::{WebhookEvent, WebhookProvisioned, WorkflowCall};

fn flow(id: &str, subscribe: Value) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": subscribe, "limits": {"allowance_s": 60},
        "outputs": {"done": {"type": "boolean"}},
        "steps": [{"id": "done", "output": {"done": "True"}}]
    })
}

fn note(id: &str) -> Value {
    flow(id, json!([{"event": "owner.note@1"}]))
}

fn reading(engine: &Engine, id: &str) -> WorkflowRetirement {
    engine.workflow_retirement(id).unwrap().unwrap()
}

fn read(engine: &Engine, id: &str) -> WorkflowRetirementRequest {
    let now = reading(engine, id);
    WorkflowRetirementRequest {
        state: now.state,
        active_version: now.active_version,
    }
}

async fn act(engine: &Engine, id: &str, action: Action) -> Outcome {
    let seen = read(engine, id);
    engine
        .apply_workflow_retirement(id, action, seen)
        .await
        .unwrap()
}

async fn retire(engine: &Engine, id: &str) {
    assert_eq!(
        act(engine, id, Action::Retire).await,
        Outcome::Applied("disabled".into())
    );
}

async fn restore(engine: &Engine, id: &str) {
    assert_eq!(
        act(engine, id, Action::Restore).await,
        Outcome::Applied("enabled".into())
    );
}

fn states(engine: &Engine, workflow: &str) -> Vec<String> {
    engine
        .runs(&RunQuery {
            workflow: Some(workflow.into()),
            limit: Some(100),
            ..RunQuery::default()
        })
        .unwrap()
        .items
        .into_iter()
        .map(|r| r.state)
        .collect()
}

fn text(engine: &Engine, sql: &'static str) -> String {
    engine.store.text_for_test(sql).unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retired_workflow_takes_no_note_and_takes_one_again_once_back() {
    let (_dir, _clock, engine) = fresh();
    propose(&engine, &note("tri"), true).await;
    retire(&engine, "tri").await;
    assert_eq!(
        engine.workflow("tri").unwrap().unwrap().item.state,
        "disabled"
    );
    let refused = engine
        .run_owner_note("tri", "R-1", "note", None)
        .await
        .unwrap();
    assert_eq!(
        refused,
        NoteSubmitted::Refused(crate::Refusal::NoteNotTaken {
            workflow: "tri".into(),
            why: crate::NoteReason::Retired
        })
    );
    assert!(states(&engine, "tri").is_empty());
    restore(&engine, "tri").await;
    let run = engine
        .run_owner_note("tri", "R-1", "note", None)
        .await
        .unwrap();
    assert!(matches!(run, NoteSubmitted::Started(_)), "{run:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_demonstration_event_starts_no_run_of_a_retired_workflow_and_is_not_replayed() {
    let home = sample_home(invoice_workflow("event.payload.subject")).await;
    retire(&home.engine, "tache-par-facture").await;
    home.engine
        .submit_sample_invoice(&invoice("F-1", "EDF", 100))
        .await
        .unwrap();
    assert!(states(&home.engine, "tache-par-facture").is_empty());
    restore(&home.engine, "tache-par-facture").await;
    home.engine.drain_runs().await.unwrap();
    assert!(states(&home.engine, "tache-par-facture").is_empty());
}

fn paris(hour: u8) -> String {
    format!("2026-12-09T{hour:02}:00:00+01:00")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retired_clock_workflow_does_not_start_and_does_not_catch_up() {
    let (_dir, clock, engine) = fresh();
    let once = |id: &str, hour| flow(id, json!([{"event": "clock.once@1", "at": paris(hour)}]));
    propose(&engine, &once("passe", 11), true).await;
    propose(&engine, &once("futur", 15), true).await;
    retire(&engine, "passe").await;
    retire(&engine, "futur").await;
    clock.advance(Duration::from_secs(2 * 3600));
    assert_eq!(engine.wake_due_clocks().await.unwrap(), 0);
    restore(&engine, "passe").await;
    restore(&engine, "futur").await;
    assert_eq!(engine.wake_due_clocks().await.unwrap(), 0);
    assert!(states(&engine, "passe").is_empty());
    let view = engine.workflow("passe").unwrap().unwrap().item;
    assert_eq!(view.clock.unwrap().state, "skipped");
    clock.advance(Duration::from_secs(4 * 3600));
    assert_eq!(engine.wake_due_clocks().await.unwrap(), 1);
    assert_eq!(states(&engine, "futur").len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retired_recurring_workflow_waits_for_nothing_and_resumes_at_the_next_occurrence() {
    let (_dir, clock, engine) = fresh();
    propose(
        &engine,
        &flow(
            "cinq",
            json!([{"event": "clock.cron@1", "expression": "*/5 * * * *",
                    "timezone": "UTC", "catch_up": "all"}]),
        ),
        true,
    )
    .await;
    retire(&engine, "cinq").await;
    clock.advance(Duration::from_secs(21 * 60));
    assert_eq!(engine.wake_due_crons().await.unwrap(), 0);
    let cron = engine.workflow("cinq").unwrap().unwrap().item.cron.unwrap();
    assert_eq!((cron.state.as_str(), cron.waiting), ("scheduled", 0));
    assert_eq!(cron.next, None);
    restore(&engine, "cinq").await;
    assert_eq!(engine.wake_due_crons().await.unwrap(), 0);
    assert!(states(&engine, "cinq").is_empty());
    clock.advance(Duration::from_secs(5 * 60));
    assert_eq!(engine.wake_due_crons().await.unwrap(), 1);
}

const VERIFIER: &str = "0000000000000000000000000000000000000000000000000000000000000001";

fn wake_event(id: &str) -> Vec<u8> {
    json!({"id": id, "kind": "webhook.wake@1", "occurred": "2026-12-09T09:00:00Z", "payload": {}})
        .to_string()
        .into_bytes()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_webhook_of_a_retired_workflow_is_refused_as_a_stopped_source_is() {
    let (_dir, _clock, engine) = fresh();
    assert_eq!(
        engine
            .provision_webhook("relance", VERIFIER, false)
            .await
            .unwrap(),
        WebhookProvisioned::Provisioned { generation: 1 }
    );
    propose(
        &engine,
        &flow(
            "relance",
            json!([{"event": "webhook.wake@1", "source": "webhook", "generation": 1}]),
        ),
        true,
    )
    .await;
    retire(&engine, "relance").await;
    let send = |id| {
        let body = wake_event(id);
        let engine = engine.clone();
        async move { engine.admit_webhook(VERIFIER, &body).await.unwrap() }
    };
    assert_eq!(send("e-1").await, WebhookEvent::Unauthorized);
    assert_eq!(
        text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM event"),
        "0"
    );
    restore(&engine, "relance").await;
    assert!(matches!(send("e-1").await, WebhookEvent::Admitted { .. }));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_the_owner_finishes_while_its_workflow_is_retired_wakes_nothing() {
    let (_dir, clock, engine) = fresh();
    let task = engine
        .create_owner_task(
            NewTask {
                title: "t".into(),
                description: String::new(),
                category: "c".into(),
                due_at: None,
                assignee: "owner".into(),
                result_request: false,
            },
            crate::ports::clock::Clock::now(&clock),
        )
        .await
        .unwrap()
        .item;
    propose(
        &engine,
        &flow(
            "suite",
            json!([{"event": "kanban.owner_done@1", "task_id": task.id, "revision": task.revision}]),
        ),
        true,
    )
    .await;
    retire(&engine, "suite").await;
    let finished = engine
        .finish_task_as_owner(&task.id, task.revision)
        .await
        .unwrap();
    assert!(matches!(finished, Finish::Done(_)), "{finished:?}");
    restore(&engine, "suite").await;
    engine.drain_runs().await.unwrap();
    assert!(states(&engine, "suite").is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retired_workflow_is_neither_offered_to_a_persona_nor_callable_nor_called_by_another() {
    let (_dir, _clock, engine) = fresh();
    propose(
        &engine,
        &callable_definition("child", &["budget", "coordinator"], &["coordinator"]),
        true,
    )
    .await;
    let mut parent = callable_definition("parent", &["coordinator"], &[]);
    parent["outputs"] = json!({});
    parent["steps"] = json!([{"id": "invoke", "call": {"workflow": "child",
        "arguments": {"reference": "event.payload.reference"}}}]);
    propose(&engine, &parent, true).await;
    let before = reading(&engine, "child").sentences.join("\n");
    assert!(before.contains("parent"), "{before}");
    assert!(before.contains("budget, coordinator"), "{before}");
    retire(&engine, "child").await;
    assert!(
        engine
            .callable_workflows("coordinator")
            .unwrap()
            .iter()
            .all(|w| w.id != "child")
    );
    assert_eq!(
        engine
            .call_workflow("coordinator", "r1", "child", json!({"reference": "R"}))
            .await
            .unwrap(),
        WorkflowCall::Refused(crate::Refusal::WorkflowNotEnabled)
    );
    let WorkflowCall::Admitted { run_id } = engine
        .call_workflow("coordinator", "r2", "parent", json!({"reference": "R"}))
        .await
        .unwrap()
    else {
        panic!("parent refused")
    };
    engine.drain_runs().await.unwrap();
    assert_eq!(engine.run(&run_id).unwrap().unwrap().item.state, "failed");
    assert!(states(&engine, "child").is_empty());
}

/// Whether `workflow` still keeps its persona from being retired.
fn depends_on_budget(engine: &Engine, workflow: &str) -> bool {
    let used = engine.persona_use("budget").unwrap();
    used.workflows.iter().any(|found| found == workflow)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn runs_admitted_before_retiring_finish_and_count_as_a_dependency_until_then() {
    let (_dir, clock, engine) = fresh();
    let mut queued = callable_definition("file", &["coordinator"], &[]);
    queued["steps"] = json!([
        {"id": "wait", "schedule": {"in_minutes": 1}},
        {"id": "reply", "output": {"echo": "event.payload.reference"}}]);
    propose(&engine, &queued, true).await;
    let call = |request: &'static str| {
        let engine = engine.clone();
        async move {
            let WorkflowCall::Admitted { run_id } = engine
                .call_workflow("coordinator", request, "file", json!({"reference": "R"}))
                .await
                .unwrap()
            else {
                panic!("refused")
            };
            run_id
        }
    };
    let waiting = call("r1").await;
    engine.drain_runs().await.unwrap();
    let queued = call("r2").await;
    retire(&engine, "file").await;
    assert!(depends_on_budget(&engine, "file"));
    engine.drain_runs().await.unwrap();
    clock.advance(Duration::from_secs(120));
    engine.drain_runs().await.unwrap();
    engine.drain_runs().await.unwrap();
    for run in [waiting, queued] {
        assert_eq!(engine.run(&run).unwrap().unwrap().item.state, "succeeded");
    }
    assert!(!depends_on_budget(&engine, "file"));
    restore(&engine, "file").await;
    assert!(depends_on_budget(&engine, "file"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_version_approved_while_retired_stays_retired_and_its_proposal_says_so() {
    let (_dir, _clock, engine) = fresh();
    propose(&engine, &note("tri"), true).await;
    retire(&engine, "tri").await;
    let mut next = note("tri");
    next["limits"] = json!({"allowance_s": 30});
    let Proposal::Proposed { proposal, .. } = engine
        .propose_workflow(serde_json::to_vec(&next).unwrap())
        .await
        .unwrap()
    else {
        panic!("refused");
    };
    let sentence = &engine
        .proposed_definition(&proposal)
        .unwrap()
        .unwrap()
        .change
        .sentence;
    assert!(sentence.contains("retiré"), "{sentence}");
    engine
        .accept_definition(&proposal, Vec::new())
        .await
        .unwrap()
        .unwrap();
    let item = engine.workflow("tri").unwrap().unwrap().item;
    assert_eq!(
        (item.state.as_str(), item.active_version),
        ("disabled", Some(2))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stale_or_impossible_confirmation_changes_nothing() {
    let (_dir, _clock, engine) = fresh();
    propose(&engine, &note("tri"), true).await;
    let enabled = read(&engine, "tri");
    assert_eq!(
        act(&engine, "tri", Action::Restore).await,
        Outcome::Refused("not_retired")
    );
    retire(&engine, "tri").await;
    let again = |action| engine.apply_workflow_retirement("tri", action, enabled.clone());
    assert_eq!(
        again(Action::Retire).await.unwrap(),
        Outcome::Refused("already_retired")
    );
    assert_eq!(
        again(Action::Restore).await.unwrap(),
        Outcome::Refused("workflow_changed")
    );
    assert_eq!(
        engine
            .apply_workflow_retirement("inconnu", Action::Retire, enabled.clone())
            .await
            .unwrap(),
        Outcome::Missing
    );
    engine.set_personas(["coordinator"]);
    assert_eq!(
        reading(&engine, "tri").refusal.as_deref(),
        Some("persona_missing")
    );
    assert_eq!(
        act(&engine, "tri", Action::Restore).await,
        Outcome::Refused("persona_missing")
    );
    assert_eq!(
        engine.workflow("tri").unwrap().unwrap().item.state,
        "disabled"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_workflow_with_runs_waiting_is_resumed_before_it_is_retired() {
    let (_dir, _clock, engine) = fresh();
    propose(&engine, &note("tri"), true).await;
    engine
        .run_owner_note("tri", "R-1", "note", None)
        .await
        .unwrap();
    engine
        .store
        .execute_batch_for_test(
            "UPDATE workflow SET paused=1 WHERE id='tri';
             UPDATE run SET state='queued', finished_at=NULL, finished_sequence=NULL, next_node='done';"
                .into(),
        )
        .await;
    assert_eq!(
        act(&engine, "tri", Action::Retire).await,
        Outcome::Refused("paused_with_waiting_runs")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retiring_and_bringing_back_are_journalled() {
    let (_dir, _clock, engine) = fresh();
    propose(&engine, &note("tri"), true).await;
    retire(&engine, "tri").await;
    restore(&engine, "tri").await;
    assert_eq!(
        text(
            &engine,
            "SELECT group_concat(json_extract(projection,'$.action'),' ') FROM change_log
             WHERE entity_type='workflow'"
        ),
        "retired restored"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_third_failure_does_not_bring_a_retired_workflow_back_into_the_list() {
    let (_dir, _clock, engine) = fresh();
    propose(
        &engine,
        &callable_definition("child", &["budget"], &[]),
        true,
    )
    .await;
    // Its call is refused once the child is retired: every run fails.
    let mut failing = callable_definition("casse", &["coordinator"], &[]);
    failing["outputs"] = json!({});
    failing["steps"] = json!([{"id": "invoke", "call": {"workflow": "child",
        "arguments": {"reference": "event.payload.reference"}}}]);
    propose(&engine, &failing, true).await;
    retire(&engine, "child").await;
    for request in ["r1", "r2", "r3"] {
        let admitted = engine
            .call_workflow("coordinator", request, "casse", json!({"reference": "R"}))
            .await
            .unwrap();
        assert!(
            matches!(admitted, WorkflowCall::Admitted { .. }),
            "{admitted:?}"
        );
    }
    retire(&engine, "casse").await;
    engine.drain_runs().await.unwrap();
    assert_eq!(states(&engine, "casse"), ["failed", "failed", "failed"]);
    assert_eq!(
        engine.workflow("casse").unwrap().unwrap().item.state,
        "disabled"
    );
    // What it calls comes back first: it is refused without it.
    act(&engine, "child", Action::Restore).await;
    assert_eq!(
        act(&engine, "casse", Action::Restore).await,
        Outcome::Applied("invalid".into())
    );
}

fn sentences(engine: &Engine, id: &str) -> String {
    reading(engine, id).sentences.join("\n")
}

async fn sql(engine: &Engine, statement: &str) {
    engine.store.execute_batch_for_test(statement.into()).await;
}

/// `casse` calls the retired `child`, so each of its runs fails; `runs` calls are admitted.
async fn failing(engine: &Engine, runs: usize) {
    propose(
        engine,
        &callable_definition("child", &["budget"], &[]),
        true,
    )
    .await;
    let mut failing = callable_definition("casse", &["coordinator"], &[]);
    failing["outputs"] = json!({});
    failing["steps"] = json!([{"id": "invoke", "call": {"workflow": "child",
        "arguments": {"reference": "event.payload.reference"}}}]);
    propose(engine, &failing, true).await;
    retire(engine, "child").await;
    for i in 0..runs {
        let admitted = engine
            .call_workflow(
                "coordinator",
                &format!("r{i}"),
                "casse",
                json!({"reference": "R"}),
            )
            .await
            .unwrap();
        assert!(
            matches!(admitted, WorkflowCall::Admitted { .. }),
            "{admitted:?}"
        );
    }
}

fn counted(engine: &Engine, workflow: &str, state: &str) -> usize {
    states(engine, workflow)
        .iter()
        .filter(|s| *s == state)
        .count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retiring_an_invalid_workflow_cancels_the_runs_it_kept_frozen() {
    let (_dir, _clock, engine) = fresh();
    failing(&engine, 5).await;
    engine.drain_runs().await.unwrap();
    assert_eq!(
        engine.workflow("casse").unwrap().unwrap().item.state,
        "invalid"
    );
    assert_eq!(counted(&engine, "casse", "queued"), 2);
    let said = sentences(&engine, "casse");
    assert!(
        said.contains("Exécutions non terminées : 2. Elles seront annulées."),
        "{said}"
    );
    retire(&engine, "casse").await;
    assert_eq!(counted(&engine, "casse", "cancelled"), 2);
    engine.drain_runs().await.unwrap();
    assert_eq!(counted(&engine, "casse", "failed"), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_third_failure_while_retired_cancels_the_runs_still_queued() {
    let (_dir, _clock, engine) = fresh();
    failing(&engine, 5).await;
    retire(&engine, "casse").await;
    engine.drain_runs().await.unwrap();
    assert_eq!(counted(&engine, "casse", "failed"), 3);
    assert_eq!(counted(&engine, "casse", "cancelled"), 2);
    assert_eq!(
        engine.workflow("casse").unwrap().unwrap().item.state,
        "disabled"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bringing_back_is_refused_when_a_step_assigns_to_a_persona_that_is_gone() {
    let (_dir, _clock, engine) = fresh();
    let mut assigning = note("tri");
    assigning["outputs"] = json!({});
    assigning["steps"] = json!([{"id": "t", "task": {"create": {
        "assignee": "persona:shopper", "title": "'x'", "category": "notes", "data": {}}}}]);
    propose(&engine, &assigning, true).await;
    retire(&engine, "tri").await;
    engine.set_personas(["coordinator", "budget"]);
    let now = reading(&engine, "tri");
    assert_eq!(now.refusal.as_deref(), Some("assignee_missing"));
    assert!(
        now.reason.as_deref().unwrap().contains("shopper"),
        "{now:?}"
    );
    assert_eq!(
        act(&engine, "tri", Action::Restore).await,
        Outcome::Refused("assignee_missing")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_workflow_with_a_run_still_running_is_resumed_before_it_is_retired() {
    let (_dir, _clock, engine) = fresh();
    propose(&engine, &note("tri"), true).await;
    engine
        .run_owner_note("tri", "R-1", "note", None)
        .await
        .unwrap();
    sql(
        &engine,
        "UPDATE workflow SET paused=1 WHERE id='tri';
         UPDATE run SET state='running', finished_at=NULL, finished_sequence=NULL,
           claim_owner='w', claim_generation=1, claim_expiry=9999999999999;",
    )
    .await;
    assert_eq!(
        act(&engine, "tri", Action::Retire).await,
        Outcome::Refused("paused_with_waiting_runs")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retiring_counts_and_cancels_the_runs_a_persona_pause_held() {
    let (_dir, _clock, engine) = fresh();
    engine
        .provision_webhook("relance", VERIFIER, false)
        .await
        .unwrap();
    propose(
        &engine,
        &flow(
            "relance",
            json!([{"event": "webhook.wake@1", "source": "webhook", "generation": 1}]),
        ),
        true,
    )
    .await;
    sql(
        &engine,
        "UPDATE persona SET state='paused' WHERE id='budget';",
    )
    .await;
    engine
        .admit_webhook(VERIFIER, &wake_event("e-1"))
        .await
        .unwrap();
    assert_eq!(states(&engine, "relance"), ["held"]);
    let said = sentences(&engine, "relance");
    assert!(
        said.contains("Exécutions retenues par une pause : 1. Elles seront annulées."),
        "{said}"
    );
    retire(&engine, "relance").await;
    assert_eq!(states(&engine, "relance"), ["cancelled"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bringing_back_is_refused_when_the_version_needs_a_model_that_is_gone() {
    use crate::test_support::ports::ScriptedModels;
    let (_dir, _clock, engine) = fresh();
    let models = Arc::new(ScriptedModels::default());
    models.supporting("gate/decide");
    engine.set_models(models);
    let mut deciding = note("tri");
    deciding["outputs"] = json!({});
    deciding["steps"] = json!([{"id": "triage", "model": "gate/decide", "decide": {
        "question": "Which?", "answers": {"first": [], "second": [], "unsure": []}}}]);
    propose(&engine, &deciding, true).await;
    retire(&engine, "tri").await;
    engine.set_models(Arc::new(ScriptedModels::default()));
    let now = reading(&engine, "tri");
    assert_eq!(now.refusal.as_deref(), Some("capability_missing"));
    assert!(
        now.reason.as_deref().unwrap().contains("gate/decide"),
        "{now:?}"
    );
    assert_eq!(
        act(&engine, "tri", Action::Restore).await,
        Outcome::Refused("capability_missing")
    );
}

/// A host serving every persona, whose turns no test here runs.
struct Serving;

impl crate::ports::agents::PersonaAgents for Serving {
    fn serves(&self, _persona: &str) -> bool {
        true
    }

    fn run(
        &self,
        _request: crate::ports::agents::AgentRequest,
    ) -> crate::ports::agents::AgentFuture<'_> {
        Box::pin(async { Err(crate::ports::agents::AgentFailure::Unavailable) })
    }
}

// Given a workflow that calls another one, as a step or as an agent's tool, both retired
// When the caller is brought back before the callee, then after it
// Then the first is refused with the callee's name and the second is accepted
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bringing_back_is_refused_while_a_workflow_it_calls_is_not_in_service() {
    for step in [
        json!({"id": "invoke", "call": {"workflow": "child",
            "arguments": {"reference": "event.payload.reference"}}}),
        json!({"id": "ask", "agent": {"goal": "Classer", "arguments": {}, "tools": ["workflow:child"],
            "max_turns": 2, "max_output_tokens": 100, "timeout_s": 30}}),
    ] {
        let (_dir, _clock, engine) = fresh();
        engine.set_agents(Arc::new(Serving));
        propose(
            &engine,
            &callable_definition("child", &["budget", "coordinator"], &["coordinator"]),
            true,
        )
        .await;
        let mut parent = callable_definition("parent", &["coordinator"], &[]);
        parent["outputs"] = json!({});
        parent["steps"] = json!([step]);
        propose(&engine, &parent, true).await;
        retire(&engine, "parent").await;
        retire(&engine, "child").await;
        let now = reading(&engine, "parent");
        assert_eq!(now.refusal.as_deref(), Some("capability_missing"), "{step}");
        assert!(
            now.reason.as_deref().unwrap().contains("le workflow child"),
            "{now:?}"
        );
        act(&engine, "child", Action::Restore).await;
        assert_eq!(reading(&engine, "parent").refusal, None, "{step}");
    }
}

fn cron(id: &str) -> Value {
    flow(
        id,
        json!([{"event": "clock.cron@1", "expression": "*/5 * * * *", "timezone": "UTC"}]),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_invalid_recurring_workflow_is_not_told_it_will_start_again() {
    let (_dir, _clock, engine) = fresh();
    propose(&engine, &cron("cinq"), true).await;
    sql(
        &engine,
        "UPDATE workflow SET failure_streak=3, state='invalid';",
    )
    .await;
    retire(&engine, "cinq").await;
    let said = sentences(&engine, "cinq");
    assert!(said.contains("revient invalidé"), "{said}");
    for untrue in ["repartira", "remise en service", "reprenez"] {
        assert!(!said.contains(untrue), "{said}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_persona_is_said_to_hold_the_queued_runs_and_the_return() {
    let (_dir, _clock, engine) = fresh();
    failing(&engine, 1).await;
    sql(
        &engine,
        "UPDATE persona SET state='paused' WHERE id='budget';",
    )
    .await;
    let said = sentences(&engine, "casse");
    assert!(
        said.contains("attendront la reprise du persona budget"),
        "{said}"
    );
    assert!(!said.contains("seront exécutées aussi"), "{said}");
    propose(&engine, &cron("cinq"), true).await;
    retire(&engine, "cinq").await;
    let said = sentences(&engine, "cinq");
    assert!(said.contains("Le persona budget est en pause"), "{said}");
    assert!(!said.contains("Il repartira à la prochaine"), "{said}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_clock_workflow_that_already_ran_is_told_so() {
    let (_dir, clock, engine) = fresh();
    propose(
        &engine,
        &flow("une", json!([{"event": "clock.once@1", "at": paris(11)}])),
        true,
    )
    .await;
    clock.advance(Duration::from_secs(2 * 3600));
    assert_eq!(engine.wake_due_clocks().await.unwrap(), 1);
    let said = sentences(&engine, "une");
    assert!(said.contains("Il a déjà été lancé"), "{said}");
    assert!(!said.contains("ne le lancera pas"), "{said}");
    retire(&engine, "une").await;
    let said = sentences(&engine, "une");
    assert!(said.contains("Il a déjà été lancé"), "{said}");
    assert!(!said.contains("il ne partira pas"), "{said}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retried_event_admitted_before_the_retirement_is_still_a_duplicate() {
    let (_dir, _clock, engine) = fresh();
    engine
        .provision_webhook("relance", VERIFIER, false)
        .await
        .unwrap();
    propose(
        &engine,
        &flow(
            "relance",
            json!([{"event": "webhook.wake@1", "source": "webhook", "generation": 1}]),
        ),
        true,
    )
    .await;
    let first = engine
        .admit_webhook(VERIFIER, &wake_event("e-1"))
        .await
        .unwrap();
    assert_eq!(first, WebhookEvent::Admitted { admission_id: 1 });
    let said = sentences(&engine, "relance");
    assert!(said.contains("cesser d’envoyer"), "{said}");
    assert!(said.contains("après la remise en service"), "{said}");
    retire(&engine, "relance").await;
    assert_eq!(
        engine
            .admit_webhook(VERIFIER, &wake_event("e-1"))
            .await
            .unwrap(),
        WebhookEvent::Duplicate { admission_id: 1 }
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retired_caller_with_unfinished_runs_is_still_named() {
    let (_dir, _clock, engine) = fresh();
    propose(
        &engine,
        &callable_definition("child", &["budget"], &[]),
        true,
    )
    .await;
    let mut parent = callable_definition("parent", &["coordinator"], &[]);
    parent["outputs"] = json!({});
    parent["steps"] = json!([{"id": "invoke", "call": {"workflow": "child",
        "arguments": {"reference": "event.payload.reference"}}}]);
    propose(&engine, &parent, true).await;
    engine
        .call_workflow("coordinator", "r1", "parent", json!({"reference": "R"}))
        .await
        .unwrap();
    retire(&engine, "parent").await;
    let said = sentences(&engine, "child");
    assert!(said.contains("parent"), "{said}");
}
