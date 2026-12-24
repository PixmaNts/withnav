//! The owner retires a workflow and brings it back (class Owner): `GET
//! /api/v1/workflows/{id}/retirement` says what the action the workflow's state offers would act
//! on, and `POST /api/v1/workflows/{id}/retire` or `/restore` confirms it with the state and
//! version read, so a page left open in another tab changes nothing by mistake.
//!
//! A confirmation is never retried here: after an unclear answer the client reads again. Store
//! faults answer `503 unavailable` without detail.

use assistant_api::web::{WorkflowRetirementApplied, WorkflowRetirementRequest};
use assistant_engine::{HandStart, WorkflowRetirementAction, WorkflowRetirementOutcome};
use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

use super::{HostState, pause::json_object, problem};

fn unavailable() -> Response {
    problem::problem(StatusCode::SERVICE_UNAVAILABLE, "unavailable", vec![])
}

/// `GET /api/v1/workflows/{id}/retirement`: `200`, `404` when no such workflow exists, `503
/// unavailable`.
pub(super) async fn read(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
) -> Response {
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    let engine = state.engine.clone();
    match tokio::task::spawn_blocking(move || engine.workflow_retirement(&id)).await {
        Ok(Ok(Some(read))) => Json(read).into_response(),
        Ok(Ok(None)) => problem::not_found(),
        Ok(Err(error)) => {
            tracing::error!(%error, "reading a workflow retirement failed");
            unavailable()
        }
        Err(_) => unavailable(),
    }
}

/// `POST /api/v1/workflows/{id}/retire`.
pub(super) async fn retire(
    state: State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    confirm(state, id, body, WorkflowRetirementAction::Retire).await
}

/// `POST /api/v1/workflows/{id}/restore`.
pub(super) async fn restore(
    state: State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    confirm(state, id, body, WorkflowRetirementAction::Restore).await
}

/// `{"state", "active_version"}` as read: `200 {"state"}` once committed; `400 malformed` for any
/// other body; `404`; `409 already_retired`, `not_retired`, `workflow_changed`,
/// `persona_missing` or `paused_with_waiting_runs` with nothing written; `503 unavailable`.
async fn confirm(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
    action: WorkflowRetirementAction,
) -> Response {
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    let Ok(body) = body else {
        return problem::malformed();
    };
    if !json_object(&body) {
        return problem::malformed();
    }
    let Ok(read) = serde_json::from_slice::<WorkflowRetirementRequest>(&body) else {
        return problem::malformed();
    };
    match state
        .engine
        .apply_workflow_retirement(&id, action, read)
        .await
    {
        Ok(WorkflowRetirementOutcome::Applied(state)) => {
            Json(WorkflowRetirementApplied { state }).into_response()
        }
        Ok(WorkflowRetirementOutcome::Refused(code)) => {
            problem::problem(StatusCode::CONFLICT, code, vec![])
        }
        Ok(WorkflowRetirementOutcome::Missing) => problem::not_found(),
        Err(error) => {
            tracing::error!(%error, "confirming a workflow retirement failed");
            unavailable()
        }
    }
}

/// `POST /api/v1/workflows/{id}/run`: the owner starts a scheduled workflow before its hour.
/// `200 {"run_id", "already"}`, `already` when an earlier press stands for this one; `404`;
/// `409 not_scheduled`, `not_in_service`, `paused`, `persona_paused` or
/// `runs_per_day_reached` with nothing written; `503 unavailable`.
pub(super) async fn run_now(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
) -> Response {
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    let started = |run_id: String, already: bool| {
        Json(serde_json::json!({"run_id": run_id, "already": already})).into_response()
    };
    match state.engine.start_by_hand(&id).await {
        Ok(HandStart::Started(run)) => started(run, false),
        Ok(HandStart::Already(run)) => started(run, true),
        Ok(HandStart::Refused(code)) => problem::problem(StatusCode::CONFLICT, code, vec![]),
        Ok(HandStart::Missing) => problem::not_found(),
        Err(error) => {
            tracing::error!(%error, "starting a workflow by hand failed");
            unavailable()
        }
    }
}
