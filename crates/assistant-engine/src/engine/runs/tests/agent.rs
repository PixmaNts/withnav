//! Workflows whose `agent` step asks the workflow's persona through the host's port, run
//! through the owner's notes.

use std::sync::Mutex;

use super::branch::{fresh, reopen, route, started};
use super::*;
use crate::ports::agents::{AgentFailure, AgentFuture, AgentRequest, PersonaAgents};

/// A host serving Budget, whose answer depends on the note text it is given: `fuite` is
/// urgent, `cassé` reaches no model, `outil` asks for a tool, `stop` is cut off the first time,
/// `lent` answers after 3 seconds, anything else is ordinary. Every request is recorded.
#[derive(Default)]
struct Agents {
    requests: Mutex<Vec<AgentRequest>>,
    cut: Mutex<bool>,
}

impl PersonaAgents for Agents {
    fn serves(&self, persona: &str) -> bool {
        persona == "budget"
    }

    fn run(&self, request: AgentRequest) -> AgentFuture<'_> {
        Box::pin(async move {
            let data = request.data.clone();
            self.requests.lock().unwrap().push(request);
            if data.contains("lent") {
                tokio::time::sleep(Duration::from_secs(3)).await;
                return Ok("urgent".into());
            }
            if data.contains("cassé") {
                Err(AgentFailure::Unavailable)
            } else if data.contains("outil") {
                Err(AgentFailure::Rejected("the persona asked for a tool"))
            } else if data.contains("stop")
                && !std::mem::replace(&mut *self.cut.lock().unwrap(), true)
            {
                Err(AgentFailure::Cancelled)
            } else if data.contains("fuite") {
                Ok("urgent".into())
            } else {
                Ok("ordinary".into())
            }
        })
    }
}

impl Agents {
    fn texts(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|r| {
                serde_json::from_str::<Value>(&r.data).unwrap()["text"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    }
}

/// The workflow of the contract: Budget classifies the note, the answer picks the branch and
/// is written out.
fn classify_workflow(id: &str) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"urgent": {"type": "boolean"}, "label": {"type": "string"}},
        "steps": [
            {"id": "classify", "agent": {
                "goal": "Classify this note. Answer urgent or ordinary.",
                "arguments": {"text": "event.payload.text"},
                "tools": [], "max_turns": 1, "max_output_tokens": 64, "timeout_s": 15}},
            {"id": "route", "if": "classify.answer == 'urgent'",
             "then": [{"id": "flag", "output": {"urgent": "True"}}],
             "else": [{"id": "calm", "output": {"urgent": "False"}}]},
            {"id": "keep", "output": {"label": "classify.answer"}}
        ]
    })
}

fn with_agents(engine: &Engine) -> Arc<Agents> {
    let agents = Arc::new(Agents::default());
    engine.set_agents(agents.clone());
    agents
}

fn text(engine: &Engine, sql: &'static str) -> String {
    engine.store.text_for_test(sql).unwrap_or_default()
}

// Given Budget served by the host, and the classification workflow proposed
// When the card is read and approved, then an urgent and an ordinary note are sent
// Then the card names the persona, the goal and the limits and asks for no right; each note is
//   one turn of Budget with the goal, the note's text alone as data and the step's limits; the
//   answer picks the branch and is written out
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_answer_picks_the_branch_and_the_output() {
    let (_dir, _clock, engine) = fresh();
    let agents = with_agents(&engine);
    let Proposal::Proposed { card, .. } = engine
        .propose_workflow(serde_json::to_vec(&classify_workflow("tri")).unwrap())
        .await
        .unwrap()
    else {
        panic!("the agent workflow is refused");
    };
    let change = card.change.as_ref().unwrap();
    assert_eq!(change.rights_delta, json!({"added": [], "removed": []}));
    assert!(
        change.sentence.contains(
            "demande au persona budget : « Classify this note. Answer urgent or ordinary. » (64 jetons max, 15 s, sans outil)"
        ),
        "{}",
        change.sentence
    );
    engine
        .answer_card(&card.id, &card.binding, "approve", Surface::Web)
        .await
        .unwrap();
    for (reference, note, urgent, label, branch) in [
        ("A-1", "Une fuite d'eau", true, "urgent", "flag"),
        ("A-2", "Acheter du pain", false, "ordinary", "calm"),
    ] {
        let run = started(
            engine
                .run_owner_note("tri", reference, note, None)
                .await
                .unwrap(),
        );
        assert_eq!(run.state.as_deref(), Some("succeeded"), "{note}");
        let (path, outputs) = route(&engine, &run.run_id);
        assert_eq!(path, ["classify", "route", branch, "keep"]);
        assert_eq!(
            outputs,
            [
                ("urgent".to_owned(), json!(urgent)),
                ("label".to_owned(), json!(label))
            ]
        );
    }
    let requests = agents.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 2);
    let first = &requests[0];
    assert_eq!(first.persona, "budget");
    assert_eq!(first.goal, "Classify this note. Answer urgent or ordinary.");
    assert_eq!(first.data, json!({"text": "Une fuite d'eau"}).to_string());
    assert_eq!(first.max_output_tokens, 64);
    assert!(first.timeout <= Duration::from_secs(15) && !first.timeout.is_zero());
    assert_eq!(
        text(
            &engine,
            "SELECT result FROM node_result WHERE node_id='classify' ORDER BY rowid LIMIT 1"
        ),
        r#"{"answer":"urgent"}"#
    );
    assert_eq!(
        text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM effect"),
        "0"
    );
}

// Given a home whose host gives no personas, or serves another one, or a step outside the
//   declared shape or bounds
// When the workflow is proposed
// Then it is refused before any card
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_step_outside_its_contract_is_refused_before_any_card() {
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
        propose(classify_workflow("a"))
            .await
            .contains(&"unavailable_persona".to_owned())
    );
    with_agents(&engine);
    let mut other = classify_workflow("b");
    other["persona"] = json!("ops");
    assert!(
        propose(other)
            .await
            .contains(&"unavailable_persona".to_owned())
    );
    for (pointer, value, code) in [
        (
            "/steps/0/agent/tools",
            json!(["mcp:searxng/search"]),
            "unknown_agent_tool",
        ),
        ("/steps/0/agent/max_turns", json!(21), "schema"),
        ("/steps/0/agent/goal", json!("   "), "agent_goal_bounds"),
        (
            "/steps/0/agent/timeout_s",
            json!(3600),
            "agent_limit_bounds",
        ),
        (
            "/steps/0/agent/max_output_tokens",
            json!(100_000),
            "agent_limit_bounds",
        ),
        (
            "/steps/0/agent/arguments/text",
            json!("event.payload"),
            "agent_argument_type",
        ),
    ] {
        let mut workflow = classify_workflow("c");
        *workflow.pointer_mut(pointer).unwrap() = value;
        let found = propose(workflow).await;
        assert!(found.contains(&code.to_owned()), "{pointer}: {found:?}");
    }
    let mut extra = classify_workflow("d");
    extra["steps"][0]["agent"]["persona"] = json!("ops");
    assert!(propose(extra).await.contains(&"schema".to_owned()));
    assert_eq!(
        text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM card"),
        "0"
    );
}

// Given the approved classification workflow
// When the persona cannot be reached three times, then a turn gives no usable answer
// Then the unreachable runs fail as outside service unavailable and leave the workflow enabled
//   with no failure counted; the unusable answer fails its run as an ordinary failure; nothing
//   is stored for the step
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_turn_without_an_answer_fails_its_run_visibly() {
    let (_dir, _clock, engine) = fresh();
    with_agents(&engine);
    propose(&engine, &classify_workflow("tri"), true).await;
    for index in 0..3 {
        let run = started(
            engine
                .run_owner_note("tri", &format!("U-{index}"), "Le service est cassé", None)
                .await
                .unwrap(),
        );
        assert_eq!(run.state.as_deref(), Some("failed"));
        let detail = engine.run(&run.run_id).unwrap().unwrap();
        assert_eq!(
            detail.item.failure_cause.as_deref(),
            Some("outside_service_unavailable")
        );
        assert!(detail.path.is_empty());
    }
    assert_eq!(
        text(
            &engine,
            "SELECT state || ' ' || failure_streak FROM workflow WHERE id='tri'"
        ),
        "enabled 0"
    );
    let run = started(
        engine
            .run_owner_note("tri", "U-9", "Prends un outil", None)
            .await
            .unwrap(),
    );
    assert_eq!(
        engine
            .run(&run.run_id)
            .unwrap()
            .unwrap()
            .item
            .failure_cause
            .as_deref(),
        Some("failure")
    );
    assert_eq!(
        text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM node_result"),
        "0"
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

// Given the approved classification workflow, a note admitted, and a process that stops right
//   after the persona's answer was committed
// When the engine is reopened after the claim's lease expired and drains again
// Then the run goes on from the committed answer: the persona was asked once
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_committed_answer_is_never_asked_again() {
    let (dir, clock, engine) = fresh();
    let agents = with_agents(&engine);
    propose(&engine, &classify_workflow("tri"), true).await;
    admit(&engine, &clock, "tri", "R-1", "Une fuite au garage").await;
    let stop = |_: &str, step: &str| step != "route";
    assert_eq!(engine.drain_stopping(&stop).await.unwrap(), 0);
    let [run] = <[_; 1]>::try_from(engine.runs(&RunQuery::default()).unwrap().items).unwrap();
    assert_eq!(route(&engine, &run.id).0, ["classify"]);
    engine.close();

    clock.advance(Duration::from_secs(90));
    let engine = reopen(&dir.path().join("engine.db"), &clock).await;
    engine.set_agents(agents.clone());
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    let (path, outputs) = route(&engine, &run.id);
    assert_eq!(path, ["classify", "route", "flag", "keep"]);
    assert_eq!(outputs[1], ("label".to_owned(), json!("urgent")));
    assert_eq!(agents.texts(), ["Une fuite au garage"]);
}

// Given the approved classification workflow
// When a turn is cut off before it answers, and the run's claim later expires
// Then nothing is stored and the run is not finished; the next drain asks again and the run
//   succeeds: a turn that did nothing is simply run again
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_off_turn_is_asked_again_by_the_next_claim() {
    let (_dir, clock, engine) = fresh();
    let agents = with_agents(&engine);
    propose(&engine, &classify_workflow("tri"), true).await;
    let run = started(
        engine
            .run_owner_note("tri", "C-1", "stop puis fuite", None)
            .await
            .unwrap(),
    );
    assert_eq!(run.state.as_deref(), Some("running"));
    assert!(route(&engine, &run.run_id).0.is_empty());
    clock.advance(Duration::from_secs(90));
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    assert_eq!(
        engine.run(&run.run_id).unwrap().unwrap().item.state,
        "succeeded"
    );
    assert_eq!(
        route(&engine, &run.run_id).1[1],
        ("label".to_owned(), json!("urgent"))
    );
    assert_eq!(agents.texts(), ["stop puis fuite", "stop puis fuite"]);
}

// Given the approved classification workflow and a note admitted to it
// When its persona is paused, or the owner asks to cancel the run, before the drain reaches
//   the agent step
// Then the persona is never asked: the paused persona's run ends revoked, the cancelled one
//   cancelled, and nothing is stored for the step
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_persona_or_a_cancelled_run_is_never_asked() {
    for (reference, change, state, cause) in [
        (
            "P-1",
            "UPDATE persona SET state='paused' WHERE id='budget';",
            "failed",
            Some("revoked"),
        ),
        (
            "P-2",
            "UPDATE run SET cancel_requested=1;",
            "cancelled",
            None,
        ),
    ] {
        let (_dir, clock, engine) = fresh();
        let agents = with_agents(&engine);
        propose(&engine, &classify_workflow("tri"), true).await;
        admit(&engine, &clock, "tri", reference, "Une fuite").await;
        engine.store.execute_batch_for_test(change.into()).await;
        engine.drain_runs().await.unwrap();
        let [run] = <[_; 1]>::try_from(engine.runs(&RunQuery::default()).unwrap().items).unwrap();
        assert_eq!(run.state, state, "{change}");
        assert_eq!(run.failure_cause.as_deref(), cause, "{change}");
        assert!(agents.texts().is_empty(), "{change}: the persona was asked");
        assert_eq!(
            text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM node_result"),
            "0"
        );
    }
}

// Given the classification workflow with a one-second timeout
// When the persona answers only after three seconds
// Then the run times out at the step and the late answer is never taken
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_answer_times_the_run_out() {
    let (_dir, _clock, engine) = fresh();
    with_agents(&engine);
    let mut workflow = classify_workflow("tri");
    workflow["steps"][0]["agent"]["timeout_s"] = json!(1);
    propose(&engine, &workflow, true).await;
    let started_at = std::time::Instant::now();
    let run = started(
        engine
            .run_owner_note("tri", "T-1", "Un message lent", None)
            .await
            .unwrap(),
    );
    assert!(
        started_at.elapsed() < Duration::from_millis(2_500),
        "no grace beyond the deadline"
    );
    let detail = engine.run(&run.run_id).unwrap().unwrap();
    assert_eq!(
        (
            detail.item.state.as_str(),
            detail.item.failure_cause.as_deref()
        ),
        ("timed_out", Some("timeout"))
    );
    assert!(detail.path.is_empty() && detail.outputs.is_empty());
}
