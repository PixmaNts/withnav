use super::*;
use crate::ports::transform::{TransformError, TransformReply};
use crate::test_support::ports::ScriptedTransforms;
use assistant_api::web::RunQuery;
use serde_json::{Value, json};

/// An owner-note workflow with one transform step (counting the words of the note) followed by an
/// output step reading `shape.n`.
fn transform_workflow() -> Value {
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
            {"id": "out", "output": {"count": "shape.n"}}
        ]
    })
}

fn runner(engine: &Engine) -> Arc<ScriptedTransforms> {
    let transforms = Arc::new(ScriptedTransforms::default());
    engine.set_transform_runner(transforms.clone());
    transforms
}

async fn start(engine: &Engine, reference: &str, text: &str) -> String {
    let submitted = engine
        .run_owner_note("count", reference, text, None)
        .await
        .unwrap();
    match submitted {
        crate::engine::runs::NoteSubmitted::Started(run) => run.run_id,
        other => panic!("{other:?}"),
    }
}

// Given an engine with no worker, then one whose worker reports it available, then unavailable
// When a workflow with a transform step is proposed
// Then the proposal is refused under `transform_unavailable` while no worker is available, and
//   accepted once one is; an argument reading an unknown event field is refused by the validator
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_transform_step_needs_an_available_worker_and_a_valid_scope() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine = open(&dir.path().join("engine.db"), &clock);
    let without = engine
        .propose_workflow(serde_json::to_vec(&transform_workflow()).unwrap())
        .await
        .unwrap();
    let Proposal::Invalid(errors) = without else {
        panic!("a transform workflow was accepted without a worker");
    };
    assert!(
        errors.iter().any(|e| e.code == "transform_unavailable"),
        "{errors:?}"
    );

    let transforms = runner(&engine);
    let Proposal::Proposed { card, .. } = engine
        .propose_workflow(serde_json::to_vec(&transform_workflow()).unwrap())
        .await
        .unwrap()
    else {
        panic!("a transform workflow with a worker was refused");
    };
    assert!(
        card.change
            .as_ref()
            .unwrap()
            .sentence
            .contains("transforme les données text (programme N1)")
    );

    transforms.set_unavailable(Some("no worker binary at that path".into()));
    let unusable = engine
        .propose_workflow(serde_json::to_vec(&transform_workflow()).unwrap())
        .await
        .unwrap();
    let Proposal::Invalid(errors) = unusable else {
        panic!("a transform workflow was accepted with an unavailable worker");
    };
    assert!(
        errors.iter().any(|e| e.code == "transform_unavailable"),
        "{errors:?}"
    );
    transforms.set_unavailable(None);

    let mut stray = transform_workflow();
    stray["steps"][0]["transform"]["arguments"] = json!({"text": "event.payload.missing"});
    let stray = engine
        .propose_workflow(serde_json::to_vec(&stray).unwrap())
        .await
        .unwrap();
    let Proposal::Invalid(errors) = stray else {
        panic!("a transform argument out of scope was accepted");
    };
    assert!(
        errors.iter().any(|e| e.code.starts_with("n0.")),
        "{errors:?}"
    );
}

// Given a scripted worker answering `{"n": 3}`
// When a note runs through the transform and the output step after it
// Then the run succeeds, both nodes are on the path with a duration and no failure, the output is
//   the declared integer, the worker was called once with the note's text as `source`, and the
//   later step read the committed result
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_transform_step_runs_once_commits_its_result_and_next_steps_read_it() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine = open(&dir.path().join("engine.db"), &clock);
    let transforms = runner(&engine);
    transforms.push_reply(TransformReply::Result(json!({"n": 3})));
    propose(&engine, &transform_workflow(), true).await;

    let run_id = start(&engine, "r-1", "one two three").await;
    let detail = engine.run(&run_id).unwrap().unwrap();
    assert_eq!(detail.item.state, "succeeded");
    assert_eq!(
        detail
            .path
            .iter()
            .map(|s| s.node_id.as_str())
            .collect::<Vec<_>>(),
        ["shape", "out"]
    );
    assert!(detail.path.iter().all(|s| s.failure.is_none()));
    assert!(detail.path[0].duration_ms.is_some());
    assert_eq!(detail.outputs[0].value, json!(3));
    assert_eq!(transforms.calls(), 1);
    let request = &transforms.requests()[0];
    assert_eq!(request.source, json!({"text": "one two three"}));
    assert!(request.program.contains("split"));
}

// Given a worker answering a value outside the declared shape
// When the note runs
// Then the run fails at the transform node under `transform_result_invalid`, once, with no output
//   and no later node
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_transform_result_outside_the_declared_shape_fails_by_its_code() {
    for reply in [
        json!(42),
        json!({"wrong": 1}),
        json!({"n": 12.0}),
        json!({"n": "three"}),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let clock = ControlledClock::new(morning());
        let engine = open(&dir.path().join("engine.db"), &clock);
        let transforms = runner(&engine);
        transforms.push_reply(TransformReply::Result(reply.clone()));
        propose(&engine, &transform_workflow(), true).await;

        let run_id = start(&engine, "r", "hello").await;
        let detail = engine.run(&run_id).unwrap().unwrap();
        assert_eq!(detail.item.state, "failed", "{reply}");
        assert_eq!(detail.path.len(), 1, "{reply}");
        assert_eq!(
            detail.path[0].failure.as_deref(),
            Some("transform_result_invalid"),
            "{reply}"
        );
        assert!(detail.outputs.is_empty(), "{reply}");
        assert_eq!(transforms.calls(), 1, "{reply}");
    }
}

// Given a worker failing one of the seven ways
// When the note runs
// Then the run fails at the transform node with the code's stable name, without a retry and
//   without an output; the workflow's failure streak counts it as a failure
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_worker_failure_maps_to_its_stable_code_once_and_counts() {
    for (error, code) in [
        (TransformError::InvalidTask, "transform_invalid_task"),
        (TransformError::SandboxError, "transform_error"),
        (TransformError::TimeLimit, "transform_time_limit"),
        (TransformError::MemoryLimit, "transform_memory_limit"),
        (TransformError::OutputLimit, "transform_output_limit"),
        (TransformError::WorkerCrashed, "transform_worker_crashed"),
        (TransformError::Unavailable, "transform_unavailable"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let clock = ControlledClock::new(morning());
        let engine = open(&dir.path().join("engine.db"), &clock);
        let transforms = runner(&engine);
        transforms.push_reply(TransformReply::Failed {
            code: error,
            message: "worker failed".into(),
        });
        propose(&engine, &transform_workflow(), true).await;

        let run_id = start(&engine, "r", "hello").await;
        let detail = engine.run(&run_id).unwrap().unwrap();
        assert_eq!(detail.item.state, "failed", "{error:?}");
        assert_eq!(detail.path.len(), 1, "{error:?}");
        assert_eq!(detail.path[0].failure.as_deref(), Some(code), "{error:?}");
        assert!(detail.outputs.is_empty(), "{error:?}");
        assert_eq!(transforms.calls(), 1, "no retry for {error:?}");
        let workflow = engine.workflow("count").unwrap().unwrap();
        assert_eq!(workflow.item.failure_streak, 1, "{error:?}");
    }
}

// Given a process stopped after the transform's checkpoint but before the output step
// When the engine reopens past the claim's lease and drains
// Then the run resumes at the output step, reads the committed result, and the worker is not
//   called again
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_transform_step_is_not_run_again_after_its_checkpoint() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let clock = ControlledClock::new(morning());
    let engine = open(&path, &clock);
    let transforms = runner(&engine);
    transforms.push_reply(TransformReply::Result(json!({"n": 2})));
    propose(&engine, &transform_workflow(), true).await;

    let bytes =
        crate::notes::event("count", "resume", "two words", None, "2026-12-09T09:00:00Z").unwrap();
    let event = ParsedEvent::parse(&bytes).unwrap();
    engine
        .store
        .admit_owner_note(event, "count".into(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let stop = |_: &str, step: &str| step != "out";
    assert_eq!(engine.drain_stopping(&stop).await.unwrap(), 0);
    engine.close();
    clock.advance(Duration::from_secs(90));
    let engine = open(&path, &clock);
    engine.set_transform_runner(transforms.clone());
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    let [run] = <[_; 1]>::try_from(engine.runs(&RunQuery::default()).unwrap().items).unwrap();
    assert_eq!(run.state, "succeeded");
    let detail = engine.run(&run.id).unwrap().unwrap();
    assert_eq!(detail.outputs[0].value, json!(2));
    assert_eq!(
        transforms.calls(),
        1,
        "the transform ran once before the stop, not again"
    );
}
