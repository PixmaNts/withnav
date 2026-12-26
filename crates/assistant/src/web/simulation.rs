//! The owner's offline preview of a pending workflow modification (class Owner):
//! `POST /api/v1/cards/{id}/preview` replays the candidate on its most recent retained events in
//! a private copy and answers the bounded report. Nothing is activated, persisted or executed
//! outside that copy; only one preview runs at a time per host.

use assistant_api::web::{
    CardPreview, CardPreviewEvent, CardPreviewOutcome, CardPreviewOutput, CardPreviewPartialReason,
    CardPreviewRequest, CardPreviewSeenEffect, CardPreviewSeenMode, CardPreviewTaskAction,
    CardPreviewTaskEffect, Diagnostic, MAX_TEST_CASES, TestCasesRequest,
};
use assistant_core::time::instant;
use assistant_engine::{
    EngineError, ReplayEventOutcome, ReplayEventReport, ReplayInputUnavailable, ReplayOutcome,
    ReplayPartialReason, ReplayReport, ReplayTaskEffectKind, TestCasesOutcome,
};
use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection};
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

use super::{Caller, HostState, problem};

/// Default number of most recent retained events a preview replays.
const DEFAULT_PREVIEW_LIMIT: u32 = 10;
/// The most bytes a preview body (its 64-hex binding and optional limit) may take.
const MAX_PREVIEW_BYTES: usize = 1024;
/// `POST /api/v1/cards/{id}/preview`: `200` with the bounded offline report (or no events),
/// `404 not_found` for an unknown card, `409` for a changed binding, stale base, invalid change,
/// non-pending or expired card, `422` for another card kind (`not_modification`), an unavailable
/// retained input (`input_unavailable`), oversized state (`state_too_large`) or an out-of-bounds
/// limit (`invalid`), `400 malformed` for any other body, `409 preview_in_progress` while another
/// preview runs on this host, `500 internal` for a store fault.
pub(super) async fn preview(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    // The Owner class already refuses a bearer; kept here so a preview is never built without it.
    if matches!(caller, Caller::Bearer) {
        return problem::forbidden("owner_only");
    }
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    let Ok(body) = body else {
        return problem::malformed();
    };
    if body.len() > MAX_PREVIEW_BYTES {
        return problem::malformed();
    }
    // One JSON object: serde would also fill the struct from a positional array. Unknown and
    // duplicate fields are refused by the closed body type, read from the bytes so a duplicate is
    // never folded first.
    if body.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return problem::malformed();
    }
    let Ok(CardPreviewRequest { binding, limit }) =
        serde_json::from_slice::<CardPreviewRequest>(&body)
    else {
        return problem::malformed();
    };
    if binding.len() != 64
        || !binding
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return problem::malformed();
    }
    let limit = limit.unwrap_or(DEFAULT_PREVIEW_LIMIT);
    let Ok(permit) = state.previews.clone().try_acquire_owned() else {
        return problem::problem(StatusCode::CONFLICT, "preview_in_progress", vec![]);
    };
    let response = match state
        .engine
        .replay_pending_modification(&id, &binding, limit)
        .await
    {
        Ok(outcome) => preview_response(outcome),
        Err(EngineError::Invalid(errors)) => {
            problem::problem(StatusCode::UNPROCESSABLE_ENTITY, "invalid", errors)
        }
        Err(error) => {
            tracing::error!(%error, "previewing a pending modification failed");
            problem::internal()
        }
    };
    drop(permit);
    response
}

/// The answer for a preview outcome; refusals use stable problem codes.
fn preview_response(outcome: ReplayOutcome) -> Response {
    match outcome {
        ReplayOutcome::Preview(report) => Json(render(*report)).into_response(),
        ReplayOutcome::NoHistory {
            card_id,
            binding,
            workflow_id,
            base_version,
            base_hash,
            proposed_version,
            proposed_hash,
            snapshot_ms,
        } => Json(CardPreview {
            card_id,
            binding,
            workflow: workflow_id,
            base_version,
            base_hash,
            proposed_version,
            proposed_hash,
            snapshot_at: instant::text_or_empty(snapshot_ms),
            history_truncated: false,
            partial: false,
            truncated: false,
            events: Vec::new(),
        })
        .into_response(),
        ReplayOutcome::InputUnavailable { reason, .. } => problem::problem(
            StatusCode::UNPROCESSABLE_ENTITY,
            "input_unavailable",
            vec![Diagnostic {
                code: input_reason_code(reason).to_owned(),
                path: "events".to_owned(),
                step_id: None,
                message: "a selected retained event cannot be replayed as it was admitted"
                    .to_owned(),
            }],
        ),
        ReplayOutcome::MissingCard => problem::not_found(),
        ReplayOutcome::NotChangeCard
        | ReplayOutcome::NotWorkflowChange
        | ReplayOutcome::NotModification => {
            problem::problem(StatusCode::UNPROCESSABLE_ENTITY, "not_modification", vec![])
        }
        ReplayOutcome::NotPending { .. } => {
            problem::problem(StatusCode::CONFLICT, "card_not_pending", vec![])
        }
        ReplayOutcome::Expired => problem::problem(StatusCode::CONFLICT, "card_expired", vec![]),
        ReplayOutcome::Changed => problem::problem(StatusCode::CONFLICT, "card_changed", vec![]),
        ReplayOutcome::StaleBase => problem::problem(StatusCode::CONFLICT, "stale_base", vec![]),
        ReplayOutcome::Invalidated => {
            problem::problem(StatusCode::CONFLICT, "change_invalid", vec![])
        }
        ReplayOutcome::StateTooLarge => {
            problem::problem(StatusCode::UNPROCESSABLE_ENTITY, "state_too_large", vec![])
        }
    }
}

/// The closed code for an input that cannot be replayed as admitted.
fn input_reason_code(reason: ReplayInputUnavailable) -> &'static str {
    match reason {
        ReplayInputUnavailable::MissingPayload => "missing_payload",
        ReplayInputUnavailable::InvalidEventTime => "invalid_event_time",
        ReplayInputUnavailable::ChangedContent => "changed_content",
    }
}

/// The wire report of a replay: versions, snapshot time and bounded events only.
fn render(report: ReplayReport) -> CardPreview {
    CardPreview {
        card_id: report.card_id,
        binding: report.binding,
        workflow: report.workflow_id,
        base_version: report.base_version,
        base_hash: report.base_hash,
        proposed_version: report.proposed_version,
        proposed_hash: report.proposed_hash,
        snapshot_at: instant::text_or_empty(report.snapshot_ms),
        history_truncated: report.history_truncated,
        partial: report.partial,
        truncated: report.truncated,
        events: report.events.into_iter().map(render_event).collect(),
    }
}

/// One event's bounded report; only its kind and time, outcome and effects leave the engine.
fn render_event(event: ReplayEventReport) -> CardPreviewEvent {
    CardPreviewEvent {
        admission_sequence: event.admission_sequence,
        occurred: event.occurred,
        kind: event.kind,
        outcome: match event.outcome {
            ReplayEventOutcome::Completed => CardPreviewOutcome::Completed,
            ReplayEventOutcome::Failed { step_id, code } => CardPreviewOutcome::Failed {
                step: step_id,
                code,
            },
            ReplayEventOutcome::WouldAsk { step_id, options } => CardPreviewOutcome::WouldAsk {
                step: step_id,
                options,
            },
            ReplayEventOutcome::Partial { step_id, reason } => CardPreviewOutcome::Partial {
                step: step_id,
                reason: match reason {
                    ReplayPartialReason::Tool => CardPreviewPartialReason::Tool,
                    ReplayPartialReason::Model => CardPreviewPartialReason::Model,
                    ReplayPartialReason::Persona => CardPreviewPartialReason::Persona,
                    ReplayPartialReason::Transform => CardPreviewPartialReason::Transform,
                    ReplayPartialReason::WouldWait => CardPreviewPartialReason::WouldWait,
                    ReplayPartialReason::Unsupported => CardPreviewPartialReason::Unsupported,
                },
            },
        },
        outputs: event
            .outputs
            .into_iter()
            .map(|output| CardPreviewOutput {
                name: output.name,
                value: output.value,
            })
            .collect(),
        tasks: event
            .tasks
            .into_iter()
            .map(|task| CardPreviewTaskEffect {
                id: task.id,
                action: match task.action {
                    ReplayTaskEffectKind::Created => CardPreviewTaskAction::Created,
                    ReplayTaskEffectKind::Updated => CardPreviewTaskAction::Updated,
                },
                state: task.state,
            })
            .collect(),
        seen: event
            .seen
            .into_iter()
            .map(|seen| {
                let mode = if seen.adds_key() {
                    CardPreviewSeenMode::Add
                } else {
                    CardPreviewSeenMode::Check
                };
                CardPreviewSeenEffect {
                    set: seen.set,
                    mode,
                    result: seen.result,
                }
            })
            .collect(),
        truncated: event.truncated,
    }
}

/// The most bytes a test-case body may take: at most 20 cases with their events and fixtures.
const MAX_TEST_CASES_BYTES: usize = 256 * 1024;

/// `POST /api/v1/cards/{id}/test-cases` (class Owner): runs 1 to 20 test cases against the
/// workflow proposal the pending card stands for, privately with canned results, and answers the
/// bounded report; `{"rerun": true}` runs again the cases last run on the proposal. `404
/// not_found` for an unknown card, `409` for a non-pending, expired, stale or invalid proposal,
/// `409 no_kept_cases` for a re-run with nothing kept, `422 not_workflow_change` for another
/// card kind, `422 invalid` for an out-of-bounds case count, a name over 120 characters or an
/// unknown expected state, `400 malformed` for any other body, `409 preview_in_progress` while
/// another test run holds the engine's slot.
pub(super) async fn test_cases(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    if matches!(caller, Caller::Bearer) {
        return problem::forbidden("owner_only");
    }
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    let Ok(body) = body else {
        return problem::malformed();
    };
    if body.len() > MAX_TEST_CASES_BYTES
        || body.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{')
    {
        return problem::malformed();
    }
    let Ok(TestCasesRequest { cases, rerun }) = serde_json::from_slice::<TestCasesRequest>(&body)
    else {
        return problem::malformed();
    };
    // Exactly one of the two: cases to run, or the kept cases to run again.
    if rerun == cases.is_some() {
        return problem::malformed();
    }
    let cases = cases.unwrap_or_default();
    if !rerun && (cases.is_empty() || cases.len() > MAX_TEST_CASES) {
        return problem::problem(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid",
            vec![Diagnostic {
                code: "cases".to_owned(),
                path: "cases".to_owned(),
                step_id: None,
                message: "between 1 and 20".to_owned(),
            }],
        );
    }
    let outcome = if rerun {
        state.engine.rerun_test_cases(&id).await
    } else {
        state.engine.test_proposal(&id, &cases).await
    };
    match outcome {
        Ok(TestCasesOutcome::Ran(report)) => Json(*report).into_response(),
        Ok(TestCasesOutcome::MissingCard) => problem::not_found(),
        Ok(TestCasesOutcome::NotChangeCard | TestCasesOutcome::NotWorkflowChange) => {
            problem::problem(
                StatusCode::UNPROCESSABLE_ENTITY,
                "not_workflow_change",
                vec![],
            )
        }
        Ok(TestCasesOutcome::NotPending { .. }) => {
            problem::problem(StatusCode::CONFLICT, "card_not_pending", vec![])
        }
        Ok(TestCasesOutcome::Expired) => {
            problem::problem(StatusCode::CONFLICT, "card_expired", vec![])
        }
        Ok(TestCasesOutcome::StaleBase) => {
            problem::problem(StatusCode::CONFLICT, "stale_base", vec![])
        }
        Ok(TestCasesOutcome::Invalidated) => {
            problem::problem(StatusCode::CONFLICT, "change_invalid", vec![])
        }
        Ok(TestCasesOutcome::Busy) => {
            problem::problem(StatusCode::CONFLICT, "preview_in_progress", vec![])
        }
        Ok(TestCasesOutcome::NoKeptCases) => {
            problem::problem(StatusCode::CONFLICT, "no_kept_cases", vec![])
        }
        Err(EngineError::Invalid(errors)) => {
            problem::problem(StatusCode::UNPROCESSABLE_ENTITY, "invalid", errors)
        }
        Err(error) => {
            tracing::error!(%error, "running test cases failed");
            problem::internal()
        }
    }
}
