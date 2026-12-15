//! The transform step against the real worker and the real supervisor: a throwaway engine opens,
//! proposes and approves a note workflow whose N1 step counts the note's words, runs it, and
//! checks the run's path, outputs, decision and failure codes. No personal data leaves the
//! temporary home; the worker's clock and entropy are configured away, so `now` and unseeded
//! `random` are unavailable inside the sandbox.
//!
//! The `assistant-n1-worker` binary must be built before these tests run: the host resolves it
//! next to the `assistant` executable, never from an in-process interpreter. From an unpacked
//! `cargo test` run that means `target/debug/assistant-n1-worker`, one directory above the test
//! binary.

use std::sync::Arc;
use std::time::Duration;

use assistant_core::definitions::DEFAULT_DECISION_MODEL;
use assistant_engine::cards::Surface;
use assistant_engine::ports::models::{
    CompleteRequest, DecideRequest, Decision, ModelCall, ModelError, ModelFuture, Models, Usage,
};
use assistant_engine::{Engine, NoteSubmitted, Proposal};
use serde_json::{Value, json};

/// A local model that always picks the first answer, with no usage to report.
struct OneAnswer;

impl Models for OneAnswer {
    fn supports(&self, model: &str) -> bool {
        model == DEFAULT_DECISION_MODEL
    }
    fn decide(&self, _: DecideRequest) -> ModelFuture<'_, Decision> {
        Box::pin(async {
            ModelCall {
                result: Ok(Decision::Answer(0)),
                usage: Usage::default(),
                elapsed: Duration::ZERO,
            }
        })
    }
    fn complete(&self, _: CompleteRequest) -> ModelFuture<'_, Value> {
        Box::pin(async {
            ModelCall {
                result: Err(ModelError::Unavailable),
                usage: Usage::default(),
                elapsed: Duration::ZERO,
            }
        })
    }
}

/// An owner-note workflow: `shape` counts the note's words in the N1 worker, `triage` decides,
/// and both arms write the counted total.
fn workflow() -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": "count", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"count": {"type": "integer"}},
        "steps": [
            {"id": "shape", "transform": {
                "program": "n = len(source['text'].split())\n{'n': n}",
                "arguments": {"text": "event.payload.text"},
                "result": {"n": {"type": "integer"}}
            }},
            {"id": "triage", "decide": {
                "question": "Combien de mots ?",
                "arguments": {"n": "shape.n"},
                "answers": {
                    "ok": [{"id": "out", "output": {"count": "shape.n"}}],
                    "unsure": [{"id": "out_unsure", "output": {"count": "0"}}]
                }
            }}
        ]
    })
}

fn open_home(path: &std::path::Path) -> Engine {
    let engine = Engine::open(path).unwrap();
    engine.set_personas(["coordinator", "budget"]);
    engine.set_models(Arc::new(OneAnswer));
    engine
}

async fn approve(engine: &Engine, definition: &Value) -> String {
    let proposal = engine
        .propose_workflow(serde_json::to_vec(definition).unwrap())
        .await
        .unwrap();
    let Proposal::Proposed { card, .. } = proposal else {
        panic!("workflow refused: {proposal:?}");
    };
    engine
        .answer_card(&card.id, &card.binding, "approve", Surface::Web)
        .await
        .unwrap();
    card.id
}

/// `run_owner_note`, reading back the one started run.
async fn note_run(engine: &Engine, reference: &str, text: &str) -> String {
    match engine
        .run_owner_note("count", reference, text, None)
        .await
        .unwrap()
    {
        NoteSubmitted::Started(run) => run.run_id,
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_note_runs_through_the_real_worker_and_decides_on_its_result() {
    let dir = tempfile::tempdir().unwrap();
    let engine = open_home(&dir.path().join("engine.db"));
    engine.set_transform_runner(Arc::new(assistant::n1::HostTransform::next_to_exe()));
    approve(&engine, &workflow()).await;

    let run_id = note_run(&engine, "real", "deux mots").await;
    let detail = engine.run(&run_id).unwrap().unwrap();
    assert_eq!(detail.item.state, "succeeded");
    assert_eq!(
        detail
            .path
            .iter()
            .map(|s| s.node_id.as_str())
            .collect::<Vec<_>>(),
        ["shape", "triage", "out"]
    );
    // The transform node has a duration and no failure; the decision is recorded.
    assert!(detail.path[0].duration_ms.is_some());
    assert!(detail.path.iter().all(|s| s.failure.is_none()));
    assert_eq!(detail.path[1].decision.as_deref(), Some("ok"));
    assert_eq!(detail.outputs[0].value, json!(2));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_raising_program_fails_the_run_as_a_sandbox_error() {
    let dir = tempfile::tempdir().unwrap();
    let engine = open_home(&dir.path().join("engine.db"));
    engine.set_transform_runner(Arc::new(assistant::n1::HostTransform::next_to_exe()));
    let mut definition = workflow();
    definition["steps"][0]["transform"]["program"] = json!("source['absent']");
    approve(&engine, &definition).await;

    let run_id = note_run(&engine, "raise", "hello").await;
    let detail = engine.run(&run_id).unwrap().unwrap();
    assert_eq!(detail.item.state, "failed");
    assert_eq!(detail.path[0].failure.as_deref(), Some("transform_error"));
    assert!(detail.outputs.is_empty());
    assert_eq!(detail.path.len(), 1, "nothing ran after the transform");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_looping_program_hits_the_time_limit_quickly() {
    let dir = tempfile::tempdir().unwrap();
    let engine = open_home(&dir.path().join("engine.db"));
    engine.set_transform_runner(Arc::new(assistant::n1::HostTransform::next_to_exe()));
    let mut definition = workflow();
    definition["steps"][0]["transform"]["program"] = json!("while True:\n    pass\n");
    definition["steps"][0]["transform"]["limits"] = json!({"cpu_ms": 100});
    approve(&engine, &definition).await;

    let started = std::time::Instant::now();
    let run_id = note_run(&engine, "loop", "hello").await;
    let detail = engine.run(&run_id).unwrap().unwrap();
    assert_eq!(detail.item.state, "failed");
    assert_eq!(
        detail.path[0].failure.as_deref(),
        Some("transform_time_limit")
    );
    assert!(detail.outputs.is_empty());
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the time limit must fire within the sandbox, not a fixture deadline: {:?}",
        started.elapsed()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_result_outside_the_declared_shape_fails_as_transform_result_invalid() {
    let dir = tempfile::tempdir().unwrap();
    let engine = open_home(&dir.path().join("engine.db"));
    engine.set_transform_runner(Arc::new(assistant::n1::HostTransform::next_to_exe()));
    let mut definition = workflow();
    definition["steps"][0]["transform"]["program"] = json!("{'n': 'pas un entier'}");
    approve(&engine, &definition).await;

    let run_id = note_run(&engine, "bad-result", "hello").await;
    let detail = engine.run(&run_id).unwrap().unwrap();
    assert_eq!(detail.item.state, "failed");
    assert_eq!(
        detail.path[0].failure.as_deref(),
        Some("transform_result_invalid")
    );
    assert!(detail.outputs.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_worker_refuses_the_proposal_as_transform_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let engine = open_home(&dir.path().join("engine.db"));
    engine.set_transform_runner(Arc::new(assistant::n1::HostTransform::at(
        "/nonexistent/assistant-n1-worker",
    )));
    let refused = engine
        .propose_workflow(serde_json::to_vec(&workflow()).unwrap())
        .await
        .unwrap();
    let Proposal::Invalid(errors) = refused else {
        panic!("a workflow was accepted with a missing worker");
    };
    assert!(
        errors.iter().any(|e| e.code == "transform_unavailable"),
        "{errors:?}"
    );
}
