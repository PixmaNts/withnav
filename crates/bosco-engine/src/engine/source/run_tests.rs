//! The runs an HTTP source starts, once its event is admitted: they go on without the source, and
//! a workflow's daily cap counts them.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bosco_core::api::web::{RunQuery, RunQuestionQuery, RunQuestionSubject};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use super::*;
use crate::ports::agents::{AgentFuture, AgentRequest, PersonaAgents};
use crate::run_questions::Client;
use crate::test_support::clock::ControlledClock;
use crate::workers::drive::BeforeStep;
use crate::{Proposal, QuestionAnswered};

const SOURCE: &str = "source.prices";

/// 2026-12-09 10:00 in Paris.
fn morning() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_796_806_800)
}

fn open(path: &Path, clock: &ControlledClock) -> Engine {
    let engine = Engine::open_with_clock(path, Arc::new(clock.clone())).unwrap();
    engine.set_personas(["bosco", "budget"]);
    engine
}

async fn answer(engine: &Engine, id: &str, binding: &str, option: &str) {
    let answered = engine
        .answer_run_question(id, binding, option, Client::Web)
        .await
        .unwrap();
    assert!(
        matches!(answered, QuestionAnswered::Answered(_)),
        "{answered:?}"
    );
}

async fn approve(engine: &Engine, document: &Value) {
    let bytes = serde_json::to_vec(document).unwrap();
    let proposal = if document["kind"] == "source" {
        engine.propose_source(bytes).await.unwrap()
    } else {
        engine.propose_workflow(bytes).await.unwrap()
    };
    let Proposal::Proposed { proposal, .. } = proposal else {
        panic!("refused: {proposal:?}");
    };
    engine
        .accept_definition(&proposal, Vec::new())
        .await
        .unwrap()
        .unwrap();
}

/// A home with the approved source `source.prices`.
async fn home() -> (tempfile::TempDir, ControlledClock, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine = open(&dir.path().join("engine.db"), &clock);
    approve(
        &engine,
        &json!({
            "lang": 1, "kind": "source", "id": "prices", "description": "Lit le flux des prix",
            "schedule": {"expression": "0 * * * *", "timezone": "UTC"},
            "fetch": {"url": "https://example.org/feed.json"},
            "program": "source['body']",
            "event": {"payload": {"type": "object", "properties": {"id": {"type": "string"}},
                "required": ["id"]}, "id_field": "id"}
        }),
    )
    .await;
    (dir, clock, engine)
}

/// A workflow subscribed to the source.
fn subscribed(id: &str, steps: Value) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "source.prices@1"}], "limits": {"allowance_s": 60},
        "outputs": {"done": {"type": "boolean"}}, "steps": steps
    })
}

fn task_step() -> Value {
    json!({"id": "tache", "task": {"create": {"assignee": "owner", "title": "event.payload.id",
        "category": "prix", "data": {}}}})
}

fn asking() -> Value {
    subscribed(
        "choix",
        json!([task_step(),
            {"id": "which", "ask": {"context": "event.payload.id", "options": ["keep", "drop"],
                "on_answer": {"keep": [{"id": "kept", "output": {"done": "True"}}],
                    "drop": [{"id": "dropped", "output": {"done": "False"}}]},
                "on_refused": [{"id": "refused", "output": {"done": "False"}}]}}]),
    )
}

fn simple(id: &str) -> Value {
    subscribed(id, json!([{"id": "mark", "output": {"done": "True"}}]))
}

/// A persona's turn, then an output.
fn turning() -> Value {
    subscribed(
        "tri",
        json!([{"id": "lire", "agent": {"goal": "Classe.", "arguments": {},
            "tools": [], "max_turns": 1, "max_output_tokens": 64, "timeout_s": 15}},
            {"id": "mark", "output": {"done": "True"}}]),
    )
}

async fn admit(engine: &Engine, id: &str) -> SourceAdmission {
    engine
        .admit_source_event(SOURCE, 1, json!({"id": id}), id)
        .await
        .unwrap()
}

async fn stop(engine: &Engine) {
    let stopped = engine.stop_source(SOURCE, 1).await.unwrap();
    assert!(matches!(stopped, SourceStop::Stopped(_)), "{stopped:?}");
}

/// The states of `workflow`'s runs.
fn states(engine: &Engine, workflow: &str) -> Vec<String> {
    let query = RunQuery {
        workflow: Some(workflow.into()),
        ..RunQuery::default()
    };
    let runs = engine.runs(&query).unwrap().items;
    runs.into_iter().map(|run| run.state).collect()
}

/// The steps `workflow`'s one run committed, in order.
fn path(engine: &Engine, workflow: &str) -> Vec<String> {
    let query = RunQuery {
        workflow: Some(workflow.into()),
        ..RunQuery::default()
    };
    let run = &engine.runs(&query).unwrap().items[0].id;
    let detail = engine.run(run).unwrap().unwrap();
    detail.path.into_iter().map(|step| step.node_id).collect()
}

fn tasks(engine: &Engine) -> usize {
    engine.tasks(&Default::default()).unwrap().items.len()
}

/// Waits, in real time, until `workflow`'s one run is `state`.
async fn until(engine: &Engine, workflow: &str, state: &str) {
    let reached = tokio::time::timeout(Duration::from_secs(5), async {
        while states(engine, workflow) != [state] {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    assert!(
        reached.is_ok(),
        "{workflow} is {:?}, not {state}",
        states(engine, workflow)
    );
}

/// Drives the source's runs until `before_step` stops the drain, as a process that died there.
async fn die_at(engine: &Engine, step: &'static str) {
    let stop: Box<BeforeStep> = Box::new(move |_, at| at != step);
    crate::workers::drive::drain(
        &engine.store,
        engine.clock.clone(),
        engine.ports(),
        &[SOURCE],
        None,
        Some(&*stop),
    )
    .await
    .unwrap();
}

// Given a run of an HTTP source that made a task, then waits for the owner, its source stopped
// When the owner answers, or lets the question expire, while the host's event worker runs
// Then the run finishes on its route with nothing admitted, and its task is not made again
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ask_on_a_stopped_source_resumes_at_its_answer_or_expiry() {
    for answered in [true, false] {
        let (_dir, clock, engine) = home().await;
        approve(&engine, &asking()).await;
        admit(&engine, "a").await;
        engine.drive_source_runs(SOURCE).await.unwrap();
        assert_eq!(states(&engine, "choix"), ["waiting"]);
        stop(&engine).await;
        let worker = tokio::spawn(engine.clone().run_event_runs());
        // The worker finds nothing to do and sleeps before the answer.
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(states(&engine, "choix"), ["waiting"]);
        if answered {
            let query = RunQuestionQuery {
                state: Some("pending".into()),
                ..RunQuestionQuery::default()
            };
            let questions = engine.run_questions(&query).unwrap().items;
            let question = questions
                .iter()
                .find(|question| matches!(question.subject, RunQuestionSubject::Step { .. }))
                .unwrap();
            answer(&engine, &question.id, &question.binding, "keep").await;
        } else {
            clock.advance(Duration::from_secs(30 * 24 * 3600));
        }
        until(&engine, "choix", "succeeded").await;
        worker.abort();
        let route = if answered { "kept" } else { "refused" };
        assert_eq!(path(&engine, "choix"), ["tache", "which", route]);
        assert_eq!(tasks(&engine), 1);
    }
}

// Given a run of an HTTP source waiting for the workflow it called, its source stopped
// When the host's event worker runs the called workflow
// Then the calling run finishes too, and the called workflow ran once
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_on_a_stopped_source_resumes_when_the_called_workflow_ends() {
    let (_dir, _clock, engine) = home().await;
    let mut child = simple("child");
    child["subscribe"] = json!([]);
    child["callable"] = json!({"description": "Classe.", "allow": ["budget"],
        "input": {"type": "object", "properties": {"id": {"type": "string"}}, "required": ["id"]}});
    approve(&engine, &child).await;
    approve(
        &engine,
        &subscribed(
            "parent",
            json!([task_step(),
                {"id": "invoke", "call": {"workflow": "child",
                    "arguments": {"id": "event.payload.id"}}},
                {"id": "mark", "output": {"done": "True"}}]),
        ),
    )
    .await;
    admit(&engine, "a").await;
    engine.drive_source_runs(SOURCE).await.unwrap();
    assert_eq!(states(&engine, "parent"), ["waiting"]);
    stop(&engine).await;
    let worker = tokio::spawn(engine.clone().run_event_runs());
    until(&engine, "parent", "succeeded").await;
    worker.abort();
    assert_eq!(path(&engine, "parent"), ["tache", "invoke", "mark"]);
    assert_eq!(states(&engine, "child"), ["succeeded"]);
    assert_eq!(tasks(&engine), 1);
}

// Given a run of an HTTP source whose process died after its first step, its source stopped, and
//   a queued run the same source started meanwhile
// When the engine is reopened and the host's start-up recovery runs before the claim expires
// Then both finish at once, the claimed one from its second step: its task is not made again
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_recovers_an_http_sources_queued_and_claimed_runs() {
    let (dir, clock, engine) = home().await;
    approve(
        &engine,
        &subscribed(
            "tri",
            json!([task_step(), {"id": "mark", "output": {"done": "True"}}]),
        ),
    )
    .await;
    admit(&engine, "a").await;
    die_at(&engine, "mark").await;
    assert_eq!(states(&engine, "tri"), ["running"]);
    approve(&engine, &simple("simple")).await;
    admit(&engine, "b").await;
    stop(&engine).await;
    engine.close();

    let engine = open(&dir.path().join("engine.db"), &clock);
    let recovery = tokio::spawn({
        let engine = engine.clone();
        async move { engine.drain_at_startup().await.unwrap() }
    });
    let finished = tokio::time::timeout(Duration::from_secs(5), recovery)
        .await
        .expect("the recovery does not wait for the claim to expire")
        .unwrap();
    assert_eq!(states(&engine, "simple"), ["succeeded"]);
    assert_eq!(finished, 3);
    assert_eq!(states(&engine, "tri"), ["succeeded", "succeeded"]);
    assert_eq!(tasks(&engine), 2, "one task for each event");
}

// Given a run of a stopped HTTP source left claimed by a worker that died, the host still up
// When its claim expires
// Then the event worker's next tick finishes it, its first step not done again
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_event_worker_takes_over_an_expired_claim_of_an_http_source() {
    let (_dir, clock, engine) = home().await;
    approve(
        &engine,
        &subscribed(
            "tri",
            json!([task_step(), {"id": "mark", "output": {"done": "True"}}]),
        ),
    )
    .await;
    admit(&engine, "a").await;
    die_at(&engine, "mark").await;
    stop(&engine).await;
    let worker = tokio::spawn(engine.clone().run_event_runs());
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(states(&engine, "tri"), ["running"], "the claim still holds");
    clock.advance(Duration::from_secs(61));
    until(&engine, "tri", "succeeded").await;
    worker.abort();
    assert_eq!(path(&engine, "tri"), ["tache", "mark"]);
    assert_eq!(tasks(&engine), 1);
}

/// A persona that counts its turns and holds each one until `release` lets it answer.
struct Held {
    turns: AtomicUsize,
    release: Semaphore,
}

impl PersonaAgents for Held {
    fn serves(&self, _: &str) -> bool {
        true
    }
    fn run(&self, _: AgentRequest) -> AgentFuture<'_> {
        Box::pin(async {
            self.turns.fetch_add(1, Ordering::SeqCst);
            self.release.acquire().await.unwrap().forget();
            Ok("vu".into())
        })
    }
}

// Given a run of an HTTP source the source's own loop is driving, held in a persona's turn
// When the event worker and another drive of the source look at the same source meanwhile
// Then neither takes the run: the persona is asked once and the run finishes once
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_loops_on_one_source_never_run_a_run_twice() {
    let (_dir, _clock, engine) = home().await;
    let persona = Arc::new(Held {
        turns: AtomicUsize::new(0),
        release: Semaphore::new(0),
    });
    engine.set_agents(persona.clone());
    approve(&engine, &turning()).await;
    admit(&engine, "a").await;
    let first = tokio::spawn({
        let engine = engine.clone();
        async move { engine.drive_source_runs(SOURCE).await.unwrap() }
    });
    while persona.turns.load(Ordering::SeqCst) == 0 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let worker = tokio::spawn(engine.clone().run_event_runs());
    assert_eq!(engine.drive_source_runs(SOURCE).await.unwrap(), 0);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(persona.turns.load(Ordering::SeqCst), 1);
    persona.release.add_permits(10);
    assert_eq!(first.await.unwrap(), 1);
    // A queued run several loops see at once is claimed by one of them.
    admit(&engine, "b").await;
    let (a, b) = tokio::join!(
        engine.drive_source_runs(SOURCE),
        engine.drive_source_runs(SOURCE)
    );
    assert!(a.unwrap() + b.unwrap() <= 1);
    tokio::time::timeout(Duration::from_secs(5), async {
        while states(&engine, "tri") != ["succeeded", "succeeded"] {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    worker.abort();
    assert_eq!(persona.turns.load(Ordering::SeqCst), 2);
}

// Given the event worker busy with one source run's slow persona turn, and another run waiting
//   for the owner
// When the owner answers
// Then the answered run finishes while the turn is still held
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_resumes_its_run_while_the_event_worker_is_in_a_slow_step() {
    let (_dir, _clock, engine) = home().await;
    let persona = Arc::new(Held {
        turns: AtomicUsize::new(0),
        release: Semaphore::new(0),
    });
    engine.set_agents(persona.clone());
    approve(&engine, &asking()).await;
    admit(&engine, "a").await;
    engine.drive_source_runs(SOURCE).await.unwrap();
    approve(&engine, &turning()).await;
    admit(&engine, "b").await;
    let worker = tokio::spawn(engine.clone().run_event_runs());
    let started = tokio::time::timeout(Duration::from_secs(5), async {
        while persona.turns.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    started.expect("the worker reaches the persona's turn");
    let query = RunQuestionQuery {
        state: Some("pending".into()),
        ..RunQuestionQuery::default()
    };
    let questions = engine.run_questions(&query).unwrap().items;
    let question = questions
        .iter()
        .find(|question| matches!(question.subject, RunQuestionSubject::Step { .. }))
        .unwrap();
    answer(&engine, &question.id, &question.binding, "keep").await;
    let resumed = tokio::time::timeout(Duration::from_secs(5), async {
        while !states(&engine, "choix").contains(&"succeeded".to_owned()) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    worker.abort();
    assert!(resumed.is_ok(), "{:?}", states(&engine, "choix"));
    assert_eq!(states(&engine, "tri"), ["running"]);
}

// Given two workflows on one HTTP source, one capped at one run a day, and a retired capped one
// When the source brings three events the same day, one of them again the next day, then a new one
// Then the capped workflow runs for the first and the last only, its limit reported once for the
//   day; the other runs for each event; the source stays healthy; the retired one reports nothing;
//   the capped one shows among the outages until the day is over
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_daily_cap_holds_one_workflow_of_an_http_source_and_not_the_others() {
    let (_dir, clock, engine) = home().await;
    let mut capped = simple("capped");
    capped["limits"]["runs_per_day"] = json!(1);
    let mut retired = capped.clone();
    retired["id"] = json!("retired");
    for workflow in [&capped, &retired, &simple("free")] {
        approve(&engine, workflow).await;
    }
    engine
        .store
        .execute_batch_for_test("UPDATE workflow SET state='disabled' WHERE id='retired'".into())
        .await;
    for id in ["a", "b", "c"] {
        let admitted = admit(&engine, id).await;
        assert!(
            matches!(admitted, SourceAdmission::Admitted { .. }),
            "{admitted:?}"
        );
    }
    assert_eq!(engine.drive_source_runs(SOURCE).await.unwrap(), 4);
    assert_eq!(states(&engine, "capped"), ["succeeded"]);
    assert_eq!(states(&engine, "free").len(), 3);
    assert!(states(&engine, "retired").is_empty());
    assert_eq!(engine.sources().unwrap()[0].health, "checked");
    let capped = |engine: &Engine| {
        let capped = engine.outages().unwrap().capped.into_iter();
        capped
            .map(|c| (c.workflow_id, c.runs_per_day))
            .collect::<Vec<_>>()
    };
    assert_eq!(capped(&engine), [("capped".to_owned(), 1)]);

    clock.advance(Duration::from_secs(24 * 3600));
    assert!(capped(&engine).is_empty());
    let again = admit(&engine, "b").await;
    assert!(
        matches!(again, SourceAdmission::Duplicate { .. }),
        "{again:?}"
    );
    engine.drive_source_runs(SOURCE).await.unwrap();
    assert_eq!(states(&engine, "capped").len(), 1, "nothing is replayed");
    admit(&engine, "d").await;
    engine.drive_source_runs(SOURCE).await.unwrap();
    assert_eq!(states(&engine, "capped"), ["succeeded", "succeeded"]);
    assert_eq!(states(&engine, "free").len(), 4);
}

// Given a capped workflow whose persona is paused
// When its HTTP source brings two events, then the persona resumes
// Then the first is kept for the resume and the second is over the cap: one run in all
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_daily_cap_counts_the_runs_a_paused_persona_holds() {
    let (_dir, _clock, engine) = home().await;
    let mut capped = simple("capped");
    capped["limits"]["runs_per_day"] = json!(1);
    approve(&engine, &capped).await;
    engine.pause_persona("budget").await.unwrap();
    admit(&engine, "a").await;
    admit(&engine, "b").await;
    assert_eq!(states(&engine, "capped"), ["held"]);
    engine.resume_persona("budget").await.unwrap();
    engine.drive_source_runs(SOURCE).await.unwrap();
    assert_eq!(states(&engine, "capped"), ["succeeded"]);
}
