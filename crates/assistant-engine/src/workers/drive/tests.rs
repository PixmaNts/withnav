use std::sync::Arc;

use serde_json::json;

use super::Driven;
use super::ending::finish_with_code;
use crate::kanban::TaskUpdateRefusal;
use crate::ports::clock::Clock;
use crate::ports::models::ModelError;
use crate::ports::tools::declared_result;
use crate::ports::transform::TransformError;
use crate::refusal::Refusal;
use crate::run::{ClaimToken, RunPosition};
use crate::store::Store;
use crate::workers::failure::FailureCode;

// Given a declared result shape with three nested containers and an answer carrying an
//   undeclared token and secret, a missing required object, wrong types, or invalid JSON kinds
// When each answer is projected onto the declared shape at its exact size bound and one byte
//   less, and primitive answers are projected as `number` and `integer`
// Then the projection drops undeclared properties before the size check, refuses every
//   malformed answer, and preserves primitive JSON text exactly
#[test]
fn declared_result_projects_nested_objects_bounds_the_projection_and_keeps_primitives() {
    let shape = json!({"x": {"type": "array", "items": {
        "type": "object", "required": ["a"],
        "properties": {"a": {"type": "object", "properties": {"b": {"type": "integer"}}}}
    }}});
    let raw = json!({"x": [{
        "token": "z".repeat(70_000),
        "a": {"b": 0, "secret": 1}
    }]});
    let want = json!({"x": [{"a": {"b": 0}}]});
    let size = want.to_string().len();
    assert_eq!(declared_result(&raw, &shape, size), Some(want));
    assert_eq!(declared_result(&raw, &shape, size - 1), None);
    for value in [
        json!(null),
        json!([null]),
        json!([{}]),
        json!([{"a": null}]),
        json!([{"a": {"b": false}}]),
    ] {
        assert_eq!(declared_result(&json!({"x": value}), &shape, 65_536), None);
    }
    for value in [json!(12), json!(12.0), json!(12.5)] {
        let raw = json!({"x": value.clone()});
        for kind in ["number", "integer"] {
            let result = declared_result(&raw, &json!({"x": {"type": kind}}), 65_536);
            let expected = (kind == "number" || value.is_i64()).then(|| raw.to_string());
            assert_eq!(result.map(|kept| kept.to_string()), expected);
        }
    }
}

// Given one claimed run per code a step can end its run with, and the detail that goes with it
// When each run is ended under that code
// Then its state is the code's, and its cause, its path's record and what it counts towards the
//   workflow's failure streak are exactly what the owner read before
#[tokio::test]
#[allow(clippy::disallowed_types)] // reads back what was written, beside the store
async fn each_failure_code_writes_its_cause_record_and_streak() {
    use crate::test_support::clock::ControlledClock;

    // (code, record, cause, streak): the cause `failure` and the streak 1 are those of a
    // plain failure, the streak 0 that of a run not counted against its workflow.
    let mut rows: Vec<(FailureCode, String, String, i64)> = Vec::new();
    let mut row = |code, record: &str, cause: &str, streak| {
        rows.push((code, record.to_owned(), cause.to_owned(), streak));
    };
    row(
        FailureCode::ExtensionUnfit("Le courrier n'offre plus « lire ».".into()),
        r#"{"error":"extension_unfit","reason":"Le courrier n'offre plus « lire »."}"#,
        "Le courrier n'offre plus « lire ».",
        0,
    );
    // The name is its own reason and cause.
    for (code, name) in [
        (FailureCode::ToolTextMissing, "tool_text_missing"),
        (FailureCode::ToolTextTooLong, "tool_text_too_long"),
        (
            FailureCode::AgentResultMismatch { fault: None },
            "agent_result_mismatch",
        ),
        (FailureCode::AgentTurnLimit, "agent_turn_limit"),
        (FailureCode::AgentOutputLimit, "agent_output_limit"),
        (FailureCode::ChooseUnshowable, "choose_unshowable"),
        (FailureCode::ChooseTooMany, "choose_too_many"),
        (FailureCode::ChooseNoTitle, "choose_no_title"),
        (FailureCode::ChooseTooLarge, "choose_too_large"),
        (
            FailureCode::ChooseFixtureUnlisted,
            "choose_fixture_unlisted",
        ),
    ] {
        let record = format!(r#"{{"error":"{name}","reason":"{name}"}}"#);
        row(code, &record, name, 1);
    }
    row(
        FailureCode::AgentResultMismatch {
            fault: Some("no object".into()),
        },
        r#"{"error":"agent_result_mismatch","fault":"no object","reason":"agent_result_mismatch"}"#,
        "agent_result_mismatch: no object",
        1,
    );
    for (code, name) in [
        (FailureCode::ScheduleTooFar, "schedule_too_far"),
        (FailureCode::ScheduleAtInvalid, "schedule_at_invalid"),
    ] {
        row(code, &format!(r#"{{"error":"{name}"}}"#), name, 1);
    }
    row(
        FailureCode::CallWaitExpired {
            run_id: "c1".into(),
        },
        r#"{"error":"workflow_call_wait_expired","run_id":"c1"}"#,
        "workflow_call_wait_expired: child workflow run c1",
        1,
    );
    row(
        FailureCode::CallChildFailed {
            run_id: "c1".into(),
            state: "timed_out".into(),
            cause: Some("timeout".into()),
        },
        r#"{"cause":"timeout","error":"workflow_call_child_failed","run_id":"c1","state":"timed_out"}"#,
        "child workflow run c1 ended timed_out",
        1,
    );
    row(
        FailureCode::CallOutputMismatch {
            run_id: "c1".into(),
        },
        r#"{"error":"workflow_call_output_mismatch","run_id":"c1"}"#,
        "workflow_call_output_mismatch",
        1,
    );
    // A refused call: the refusal's code is the name and the cause, its words the reason.
    for (refusal, name, reason) in [
        (
            Refusal::InvalidRequest,
            "invalid_request",
            "invalid_request",
        ),
        (Refusal::Unavailable, "unavailable", "unavailable"),
        (
            Refusal::WorkflowCallCycle,
            "workflow_call_cycle",
            "workflow_call_cycle",
        ),
        (
            Refusal::WorkflowCallDepthExceeded,
            "workflow_call_depth_exceeded",
            "workflow_call_depth_exceeded",
        ),
        (
            Refusal::InvalidInput("arguments".into()),
            "invalid_input",
            "invalid_input: arguments",
        ),
        (
            Refusal::InvalidInput("arguments too large".into()),
            "invalid_input",
            "invalid_input: arguments too large",
        ),
        (
            Refusal::InvalidInput("input at `/a`: unknown field".into()),
            "invalid_input",
            "invalid_input: input at `/a`: unknown field",
        ),
        (
            Refusal::UnknownWorkflow,
            "unknown_workflow",
            "unknown_workflow",
        ),
        (
            Refusal::NoActiveVersion,
            "no_active_version",
            "no_active_version",
        ),
        (
            Refusal::WorkflowNotEnabled,
            "workflow_not_enabled",
            "workflow_not_enabled",
        ),
        (
            Refusal::WorkflowPaused,
            "workflow_paused",
            "workflow_paused",
        ),
        (Refusal::PersonaPaused, "persona_paused", "persona_paused"),
        (
            Refusal::PersonaUnavailable,
            "persona_unavailable",
            "persona_unavailable",
        ),
        (Refusal::NotCallable, "not_callable", "not_callable"),
        (Refusal::Unauthorized, "unauthorized", "unauthorized"),
        (
            Refusal::RunsPerDayReached,
            "runs_per_day_reached",
            "runs_per_day_reached",
        ),
    ] {
        let record = format!(r#"{{"error":"{name}","reason":"{reason}"}}"#);
        row(FailureCode::CallRefused(refusal), &record, name, 1);
    }
    // Named in the path only: the run's cause stays a plain failure.
    for (code, name) in [
        (
            FailureCode::CallArgumentsInvalid,
            "invalid_workflow_call_arguments",
        ),
        (FailureCode::CallMissing, "workflow_call_missing"),
        (FailureCode::CallConflict, "workflow_call_conflict"),
        (
            FailureCode::Transform(TransformError::Unavailable),
            "transform_unavailable",
        ),
        (
            FailureCode::Transform(TransformError::InvalidTask),
            "transform_invalid_task",
        ),
        (
            FailureCode::Transform(TransformError::SandboxError),
            "transform_error",
        ),
        (
            FailureCode::Transform(TransformError::TimeLimit),
            "transform_time_limit",
        ),
        (
            FailureCode::Transform(TransformError::MemoryLimit),
            "transform_memory_limit",
        ),
        (
            FailureCode::Transform(TransformError::OutputLimit),
            "transform_output_limit",
        ),
        (
            FailureCode::Transform(TransformError::WorkerCrashed),
            "transform_worker_crashed",
        ),
        (
            FailureCode::TransformResultInvalid,
            "transform_result_invalid",
        ),
        (
            FailureCode::TaskWaitingForInvalid,
            "task_waiting_for_invalid",
        ),
        (FailureCode::TaskAfterInvalid, "task_after_invalid"),
        (FailureCode::TaskNotFound, "task_not_found"),
        (FailureCode::SeenKeyInvalid, "seen_key_invalid"),
        (
            FailureCode::TaskUpdateRefused(TaskUpdateRefusal::RevisionChanged),
            "task_revision_changed",
        ),
        (
            FailureCode::TaskUpdateRefused(TaskUpdateRefusal::RevisionExhausted),
            "task_revision_exhausted",
        ),
        (
            FailureCode::TaskUpdateRefused(TaskUpdateRefusal::TransitionRefused),
            "task_transition_refused",
        ),
    ] {
        row(code, &format!(r#"{{"error":"{name}"}}"#), "failure", 1);
    }
    row(
        FailureCode::TaskAmbiguous {
            candidates: vec!["t1".into(), "t2".into()],
            matches: 2,
        },
        r#"{"candidates":["t1","t2"],"error":"task_ambiguous","matches":2}"#,
        "failure",
        1,
    );

    // A failed decision: the record holds what the call spent, the state and the cause follow
    // the model's error, and the word under `error` is not a stable code.
    let mut states = vec!["failed"; rows.len()];
    for (error, name, state, cause, streak) in [
        (ModelError::Timeout, "Timeout", "timed_out", "timeout", 1),
        (
            ModelError::Unavailable,
            "Unavailable",
            "failed",
            "outside_service_unavailable",
            0,
        ),
        (
            ModelError::InvalidResponse,
            "InvalidResponse",
            "failed",
            "invalid_response",
            1,
        ),
        (
            ModelError::OutputTooLarge,
            "OutputTooLarge",
            "failed",
            "invalid_response",
            1,
        ),
    ] {
        let code = FailureCode::NoDecision {
            error,
            model: "m".into(),
            usage: json!({"input_tokens": 2, "output_tokens": 1}),
            elapsed_ms: 7,
        };
        let record = format!(
            r#"{{"elapsed_ms":7,"error":"{name}","model":"m","usage":{{"input_tokens":2,"output_tokens":1}}}}"#
        );
        rows.push((code, record, cause.to_owned(), streak));
        states.push(state);
    }

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("codes.db");
    let store = Store::open(&path).unwrap();
    for index in 0..rows.len() {
        store
            .execute_batch_for_test(format!(
                "INSERT INTO definition_version VALUES ('workflow','w{index}',1,'fixture','{{}}');
                 INSERT INTO workflow(id,mode,state,active_version) VALUES ('w{index}','parallel','enabled',1);
                 INSERT INTO run(id,workflow_id,definition_version,state,admission_sequence,
                     claim_owner,claim_generation,claim_expiry,next_node,remaining_allowance_ms)
                 VALUES ('r{index}','w{index}',1,'running',{index}+1,'o',1,100000,'s',50);"
            ))
            .await;
    }
    let clock = Arc::new(ControlledClock::new(
        std::time::UNIX_EPOCH + std::time::Duration::from_millis(10),
    ));
    let at = RunPosition {
        next_node: "s".into(),
        iteration: 0,
        remaining_ms: 50,
    };
    let reader = rusqlite::Connection::open(&path).unwrap();
    for (index, (code, record, cause, streak)) in rows.into_iter().enumerate() {
        let name = code.name().to_owned();
        let token = ClaimToken::new(format!("r{index}"), "o".into(), 1).unwrap();
        let started = clock.monotonic_now();
        let driven = finish_with_code(&store, &token, &at, started, clock.clone(), &code)
            .await
            .unwrap();
        assert!(matches!(driven, Driven::Finished), "{name}");
        let written: (String, String, String, i64) = reader
            .query_row(
                "SELECT r.state, r.failure_cause, n.result, w.failure_streak FROM run r
                 JOIN node_result n ON n.run_id=r.id JOIN workflow w ON w.id=r.workflow_id
                 WHERE r.id=?1",
                [format!("r{index}")],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        let state = states[index].to_owned();
        assert_eq!(written, (state, cause, record, streak), "{name}");
    }
}
