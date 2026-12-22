//! A run whose persona the owner pauses waits where it stands and goes on at the resume: queued,
//! between two steps, or while a step is being executed, which then finishes.

use std::sync::Mutex;

use super::branch::fresh;
use super::*;
use crate::ports::agents::{AgentFuture, AgentRequest, BoundedAgentRequest, PersonaAgents};
use crate::ports::models::{
    CompleteRequest, DecideRequest, Decision, ModelCall, ModelFuture, Models, Usage,
};

/// A host serving Budget that pauses it, as the owner would, while its first turn runs.
struct PausedInTurn {
    store: crate::store::Store,
    asked: Mutex<Vec<String>>,
}

impl PausedInTurn {
    async fn turn(&self, goal: String) {
        let first = {
            let mut asked = self.asked.lock().unwrap();
            asked.push(goal);
            asked.len() == 1
        };
        if first {
            self.store.pause_persona("budget".into(), 1).await.unwrap();
        }
    }
    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

impl PersonaAgents for PausedInTurn {
    fn serves(&self, _: &str) -> bool {
        true
    }
    fn run(&self, request: AgentRequest) -> AgentFuture<'_> {
        Box::pin(async move {
            self.turn(request.goal).await;
            Ok("answer".into())
        })
    }
    fn run_bounded(&self, request: BoundedAgentRequest) -> AgentFuture<'_> {
        Box::pin(async move {
            self.turn(request.turn.goal.clone()).await;
            Ok("answer".into())
        })
    }
}

fn paused_in_turn(engine: &Engine) -> Arc<PausedInTurn> {
    let agents = Arc::new(PausedInTurn {
        store: engine.store.clone(),
        asked: Mutex::default(),
    });
    engine.set_agents(agents.clone());
    agents
}

fn two_turns() -> Value {
    let turn = |id: &str| {
        json!({"id": id, "agent": {"goal": id, "arguments": {}, "tools": [], "max_turns": 1,
            "max_output_tokens": 64, "timeout_s": 15}})
    };
    json!({
        "lang": 1, "kind": "workflow", "id": "deux", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"label": {"type": "string"}},
        "steps": [turn("first"), turn("second"), {"id": "keep", "output": {"label": "second.answer"}}]
    })
}

async fn note(engine: &Engine, workflow: &str) -> String {
    match engine
        .run_owner_note(workflow, "ref", "hello", None)
        .await
        .unwrap()
    {
        crate::engine::runs::NoteSubmitted::Started(run) => run.run_id,
        other => panic!("{other:?}"),
    }
}

fn row(engine: &Engine) -> String {
    engine
        .store
        .text_for_test(
            "SELECT r.state || ' ' || coalesce(r.next_node,'-') || ' ' || (r.claim_owner IS NULL)
                || ' ' || coalesce(r.failure_cause,'-') || ' streak ' || w.failure_streak
             FROM run r JOIN workflow w ON w.id=r.workflow_id",
        )
        .unwrap()
}

fn allowance(engine: &Engine) -> i64 {
    engine
        .store
        .text_for_test("SELECT CAST(remaining_allowance_ms AS TEXT) FROM run")
        .unwrap()
        .parse()
        .unwrap()
}

// Given a run whose persona is paused while its first turn is being executed
// When that turn answers, three days pass with drains, a restart's recovery included, and the
//   persona is resumed
// Then the first answer is kept, the run waits unclaimed at its second step without a failure or
//   a spent allowance, and the resume runs the second step alone
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_between_two_steps_waits_for_the_resume() {
    let (_dir, clock, engine) = fresh();
    let agents = paused_in_turn(&engine);
    propose(&engine, &two_turns(), true).await;
    let id = note(&engine, "deux").await;
    assert_eq!(row(&engine), "queued second 1 - streak 0");
    assert_eq!(agents.asked(), ["first"]);
    let left = allowance(&engine);
    clock.advance(Duration::from_secs(3 * 24 * 3600));
    assert_eq!(engine.drain_at_startup().await.unwrap(), 0);
    assert_eq!(row(&engine), "queued second 1 - streak 0");
    assert_eq!(allowance(&engine), left);
    let resumed = engine.resume_persona("budget").await.unwrap();
    assert_eq!(resumed.released_runs, 0);
    assert_eq!(resumed.sources, [crate::notes::SOURCE]);
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    assert_eq!(agents.asked(), ["first", "second"]);
    assert_eq!(engine.run(&id).unwrap().unwrap().item.state, "succeeded");
}

// Given a run already queued when its persona is paused, holding no step that reaches outside
// When it is drained, another persona's run beside it, then the paused run is cancelled
// Then no step of it runs while the other's does, and the cancellation still ends it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_run_does_nothing_while_its_persona_is_paused() {
    let (_dir, _clock, engine) = fresh();
    let local = |id: &str, persona: &str| {
        json!({
            "lang": 1, "kind": "workflow", "id": id, "persona": persona,
            "mode": "parallel", "sensitivity": "private", "inputs": [],
            "subscribe": [{"event": "clock.once@1", "at": "2026-12-09T11:00:00+01:00"}],
            "limits": {"allowance_s": 60}, "outputs": {"done": {"type": "boolean"}},
            "steps": [{"id": "mark", "output": {"done": "True"}}]
        })
    };
    propose(&engine, &local("held", "budget"), true).await;
    propose(&engine, &local("free", "shopper"), true).await;
    engine
        .store
        .execute_batch_for_test(
            "INSERT OR IGNORE INTO source(id,kind) VALUES ('clock','clock');
             INSERT INTO event(admission_id,source_id,event_id,kind,kind_version,trust,occurred,received,admission_sequence,content_hash,payload)
               VALUES (9,'clock','e','clock.once',1,'external','2026-12-09T10:00:00Z',1,9,'h','{}');
             INSERT INTO run(id,event_admission_id,workflow_id,definition_version,state,admission_sequence,remaining_allowance_ms)
               VALUES ('held',9,'held',1,'queued',9,60000), ('free',9,'free',1,'queued',9,60000);"
                .into(),
        )
        .await;
    engine.pause_persona("budget").await.unwrap();
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    let states =
        "SELECT group_concat(id || ':' || state, ' ') FROM (SELECT * FROM run ORDER BY id)";
    assert_eq!(
        engine.store.text_for_test(states).unwrap(),
        "free:succeeded held:queued"
    );
    engine
        .store
        .execute_batch_for_test("UPDATE run SET cancel_requested=1 WHERE id='held'".into())
        .await;
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    assert_eq!(
        engine.store.text_for_test(states).unwrap(),
        "free:succeeded held:cancelled"
    );
}

/// A decision model during whose call the owner pauses Budget.
struct PausedInDecision(crate::store::Store);

impl Models for PausedInDecision {
    fn supports(&self, _: &str) -> bool {
        true
    }
    fn decide(&self, _: DecideRequest) -> ModelFuture<'_, Decision> {
        Box::pin(async move {
            self.0.pause_persona("budget".into(), 1).await.unwrap();
            ModelCall {
                result: Ok(Decision::Answer(0)),
                usage: Usage::default(),
                elapsed: Duration::ZERO,
            }
        })
    }
    fn complete(&self, _: CompleteRequest) -> ModelFuture<'_, Value> {
        unreachable!()
    }
}

// Given a decision being taken when the owner pauses the persona
// When the model answers
// Then the decision is kept and the run waits at the next step, which the resume runs without
//   asking the model again
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_decision_being_taken_is_kept() {
    let (_dir, _clock, engine) = fresh();
    engine.set_models(Arc::new(PausedInDecision(engine.store.clone())));
    let mut workflow = two_turns();
    workflow["steps"] = json!([
        {"id": "triage", "decide": {"question": "Which?", "answers": {"yes": [], "unsure": []}}},
        {"id": "keep", "output": {"label": "triage.decision"}}
    ]);
    propose(&engine, &workflow, true).await;
    let id = note(&engine, "deux").await;
    assert_eq!(row(&engine), "queued keep 1 - streak 0");
    engine.resume_persona("budget").await.unwrap();
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    let detail = engine.run(&id).unwrap().unwrap();
    assert_eq!(detail.outputs[0].value, json!("yes"));
}

/// Budget's turn with tools, which starts `tool`, then is paused before its next call.
struct PausedBetweenCalls {
    store: crate::store::Store,
    turns: Mutex<usize>,
}

impl PersonaAgents for PausedBetweenCalls {
    fn serves(&self, _: &str) -> bool {
        true
    }
    fn run(&self, _: AgentRequest) -> AgentFuture<'_> {
        unreachable!()
    }
    fn run_bounded(&self, request: BoundedAgentRequest) -> AgentFuture<'_> {
        use crate::ports::agents::{AgentCallOutcome, AgentFailure};
        Box::pin(async move {
            let tool = &request.tools[0];
            assert!(request.observer.dispatched("a", tool).await);
            assert!(
                request
                    .observer
                    .settled("a", tool, AgentCallOutcome::Ok)
                    .await
            );
            *self.turns.lock().unwrap() += 1;
            if *self.turns.lock().unwrap() == 1 {
                self.store.pause_persona("budget".into(), 1).await.unwrap();
                assert!(!request.observer.dispatched("b", tool).await);
                return Err(AgentFailure::Cancelled);
            }
            Ok("answer".into())
        })
    }
}

// Given a turn with tools whose next call the pause refuses, after a read or after a call that
//   may have acted
// When the turn ends without an answer
// Then a turn that only read waits and is asked again at the resume; one that may have acted is
//   never run twice: its run ends as revoked, without counting towards the workflow's failures
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_the_pause_cut_is_asked_again_only_when_it_did_nothing() {
    for (tool, state) in [
        ("read", "queued first 1 - streak 0"),
        ("bash", "failed first 1 revoked streak 0"),
    ] {
        let (_dir, _clock, engine) = fresh();
        engine.set_agents(Arc::new(PausedBetweenCalls {
            store: engine.store.clone(),
            turns: Mutex::default(),
        }));
        let mut workflow = two_turns();
        workflow["steps"].as_array_mut().unwrap().remove(1);
        workflow["steps"][0]["agent"]["tools"] = json!([tool]);
        workflow["steps"][1]["output"]["label"] = json!("first.answer");
        propose(&engine, &workflow, true).await;
        let id = note(&engine, "deux").await;
        assert_eq!(row(&engine), state, "{tool}");
        engine.resume_persona("budget").await.unwrap();
        let finished = engine.drain_runs().await.unwrap();
        assert_eq!(finished, u64::from(tool == "read"));
        if tool == "read" {
            assert_eq!(engine.run(&id).unwrap().unwrap().item.state, "succeeded");
        }
    }
}
