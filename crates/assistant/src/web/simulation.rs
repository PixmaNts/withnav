//! The owner's tries of a proposed workflow (class Owner):
//! `POST /api/v1/proposals/{id}/preview` replays a modification on its most recent retained events in
//! a private copy and answers the bounded report. Nothing is activated, persisted or executed
//! outside that copy; only one preview runs at a time per host.

use assistant_api::web::{
    Diagnostic, MAX_TEST_CASES, ProposalPreview, ProposalPreviewEvent, ProposalPreviewOutcome,
    ProposalPreviewOutput, ProposalPreviewPartialReason, ProposalPreviewRequest,
    ProposalPreviewSeenEffect, ProposalPreviewSeenMode, ProposalPreviewTaskAction,
    ProposalPreviewTaskEffect, TestCasesRequest,
};
use assistant_core::time::instant;
use assistant_engine::{
    ReplayEventOutcome, ReplayEventReport, ReplayInputUnavailable, ReplayOutcome,
    ReplayPartialReason, ReplayReport, ReplayTaskEffectKind, TestCasesOutcome,
};
use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection};
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

use super::problem::Refusal;
use super::request::object;
use super::request::params;
use super::{Caller, HostState, problem};

/// Default number of most recent retained events a preview replays.
const DEFAULT_PREVIEW_LIMIT: u32 = 10;
/// The most bytes a preview body (its optional limit) may take.
const MAX_PREVIEW_BYTES: usize = 1024;
/// `POST /api/v1/proposals/{id}/preview`: `200` with the bounded offline report (or no events),
/// `404 not_found` for no open proposal, `409 change_invalid` when it can no longer be accepted,
/// `422` for one that modifies no workflow (`not_modification`), an unavailable retained input
/// (`input_unavailable`), oversized state (`state_too_large`) or an out-of-bounds limit
/// (`invalid`), `400 malformed` for any other body, `409 preview_in_progress` while another
/// preview runs on this host, `500 internal` for a store fault.
pub(super) async fn preview(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    // The Owner class already refuses a bearer; kept here so a preview is never built without it.
    if matches!(caller, Caller::Bearer) {
        return Err(problem::forbidden("owner_only").into());
    }
    let id = params(id)?;
    let ProposalPreviewRequest { limit } =
        object::<ProposalPreviewRequest>(body, MAX_PREVIEW_BYTES)?;
    let limit = limit.unwrap_or(DEFAULT_PREVIEW_LIMIT);
    let Ok(permit) = state.previews.clone().try_acquire_owned() else {
        return Err(problem::problem(StatusCode::CONFLICT, "preview_in_progress", vec![]).into());
    };
    let response = match state.engine.replay_pending_modification(&id, limit).await {
        Ok(outcome) => preview_response(outcome),
        Err(error) => problem::engine_failure(error, "previewing a pending modification failed"),
    };
    drop(permit);
    Ok(response)
}

/// The answer for a preview outcome; refusals use stable problem codes.
fn preview_response(outcome: ReplayOutcome) -> Response {
    match outcome {
        ReplayOutcome::Preview(report) => Json(render(*report)).into_response(),
        ReplayOutcome::NoHistory {
            proposal,
            workflow_id,
            base_version,
            proposed_version,
            snapshot_ms,
        } => Json(ProposalPreview {
            proposal,
            workflow: workflow_id,
            base_version,
            proposed_version,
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
        ReplayOutcome::Missing => problem::not_found(),
        ReplayOutcome::NotModification => {
            problem::problem(StatusCode::UNPROCESSABLE_ENTITY, "not_modification", vec![])
        }
        ReplayOutcome::Blocked(why) => {
            problem::problem(StatusCode::CONFLICT, "change_invalid", why)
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
fn render(report: ReplayReport) -> ProposalPreview {
    ProposalPreview {
        proposal: report.proposal,
        workflow: report.workflow_id,
        base_version: report.base_version,
        proposed_version: report.proposed_version,
        snapshot_at: instant::text_or_empty(report.snapshot_ms),
        history_truncated: report.history_truncated,
        partial: report.partial,
        truncated: report.truncated,
        events: report.events.into_iter().map(render_event).collect(),
    }
}

/// One event's bounded report; only its kind and time, outcome and effects leave the engine.
fn render_event(event: ReplayEventReport) -> ProposalPreviewEvent {
    ProposalPreviewEvent {
        admission_sequence: event.admission_sequence,
        occurred: event.occurred,
        kind: event.kind,
        outcome: match event.outcome {
            ReplayEventOutcome::Completed => ProposalPreviewOutcome::Completed,
            ReplayEventOutcome::Failed { step_id, code } => ProposalPreviewOutcome::Failed {
                step: step_id,
                code,
            },
            ReplayEventOutcome::WouldAsk { step_id, options } => ProposalPreviewOutcome::WouldAsk {
                step: step_id,
                options,
            },
            ReplayEventOutcome::Partial { step_id, reason } => ProposalPreviewOutcome::Partial {
                step: step_id,
                reason: match reason {
                    ReplayPartialReason::Tool => ProposalPreviewPartialReason::Tool,
                    ReplayPartialReason::Model => ProposalPreviewPartialReason::Model,
                    ReplayPartialReason::Persona => ProposalPreviewPartialReason::Persona,
                    ReplayPartialReason::Transform => ProposalPreviewPartialReason::Transform,
                    ReplayPartialReason::WouldWait => ProposalPreviewPartialReason::WouldWait,
                    ReplayPartialReason::Unsupported => ProposalPreviewPartialReason::Unsupported,
                },
            },
        },
        outputs: event
            .outputs
            .into_iter()
            .map(|output| ProposalPreviewOutput {
                name: output.name,
                value: output.value,
            })
            .collect(),
        tasks: event
            .tasks
            .into_iter()
            .map(|task| ProposalPreviewTaskEffect {
                id: task.id,
                action: match task.action {
                    ReplayTaskEffectKind::Created => ProposalPreviewTaskAction::Created,
                    ReplayTaskEffectKind::Updated => ProposalPreviewTaskAction::Updated,
                },
                state: task.state,
            })
            .collect(),
        seen: event
            .seen
            .into_iter()
            .map(|seen| {
                let mode = if seen.adds_key() {
                    ProposalPreviewSeenMode::Add
                } else {
                    ProposalPreviewSeenMode::Check
                };
                ProposalPreviewSeenEffect {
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

/// `POST /api/v1/proposals/{id}/test-cases` (class Owner): runs 1 to 20 test cases against the
/// open workflow proposal, privately with canned results, and answers the bounded report;
/// `{"rerun": true}` runs again the cases last run on it. `404 not_found` for no open proposal,
/// `409 change_invalid` when it can no longer be accepted, `409 no_kept_cases` for a re-run with
/// nothing kept, `422 not_workflow_change` for a source, `422 invalid` for an out-of-bounds case
/// count, a name over 120 characters or an unknown expected state, `400 malformed` for any other
/// body, `409 preview_in_progress` while another test run holds the engine's slot.
pub(super) async fn test_cases(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    if matches!(caller, Caller::Bearer) {
        return Err(problem::forbidden("owner_only").into());
    }
    let id = params(id)?;
    let TestCasesRequest { cases, rerun } = object::<TestCasesRequest>(body, MAX_TEST_CASES_BYTES)?;
    // Exactly one of the two: cases to run, or the kept cases to run again.
    if rerun == cases.is_some() {
        return Err(problem::malformed().into());
    }
    let cases = cases.unwrap_or_default();
    if !rerun && (cases.is_empty() || cases.len() > MAX_TEST_CASES) {
        return Err(problem::problem(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid",
            vec![Diagnostic {
                code: "cases".to_owned(),
                path: "cases".to_owned(),
                step_id: None,
                message: "between 1 and 20".to_owned(),
            }],
        )
        .into());
    }
    let outcome = if rerun {
        state.engine.rerun_test_cases(&id).await
    } else {
        state.engine.test_proposal(&id, &cases).await
    };
    Ok(match outcome {
        Ok(TestCasesOutcome::Ran(report)) => Json(*report).into_response(),
        Ok(TestCasesOutcome::Missing) => problem::not_found(),
        Ok(TestCasesOutcome::NotWorkflow) => problem::problem(
            StatusCode::UNPROCESSABLE_ENTITY,
            "not_workflow_change",
            vec![],
        ),
        Ok(TestCasesOutcome::Blocked(why)) => {
            problem::problem(StatusCode::CONFLICT, "change_invalid", why)
        }
        Ok(TestCasesOutcome::Busy) => {
            problem::problem(StatusCode::CONFLICT, "preview_in_progress", vec![])
        }
        Ok(TestCasesOutcome::NoKeptCases) => {
            problem::problem(StatusCode::CONFLICT, "no_kept_cases", vec![])
        }
        Err(error) => problem::engine_failure(error, "running test cases failed"),
    })
}
