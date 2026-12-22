//! The owner cancels one run (class Owner): `GET /api/v1/runs/{id}/cancellation` says what it
//! would act on, `POST /api/v1/runs/{id}/cancel` does it. The request names nothing it read:
//! whatever the run became meanwhile, the owner wants it stopped, and the answer says whether it
//! ended or ends after its current step. Store faults answer `503 unavailable` without detail.

use assistant_engine::RunCancelOutcome;
use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

use super::{HostState, problem};

fn unavailable() -> Response {
    problem::problem(StatusCode::SERVICE_UNAVAILABLE, "unavailable", vec![])
}

/// `200 {state, cancel_requested, sentences, refusal}`, `404` when no such run exists.
pub(super) async fn read(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
) -> Response {
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    let engine = state.engine.clone();
    match tokio::task::spawn_blocking(move || engine.run_cancellation(&id)).await {
        Ok(Ok(Some(read))) => Json(read).into_response(),
        Ok(Ok(None)) => problem::not_found(),
        Ok(Err(error)) => {
            tracing::error!(%error, "reading a run cancellation failed");
            unavailable()
        }
        Err(_) => unavailable(),
    }
}

/// No body, or `{}`: `200 {state, cancel_requested}`, the same when the run was already asked to
/// stop; `400 malformed` for any other body; `404`; `409 run_finished` with nothing written.
pub(super) async fn cancel(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    if let Err(refused) = super::conversations::empty_body(body) {
        return *refused;
    }
    match state.engine.cancel_run(&id).await {
        Ok(RunCancelOutcome::Accepted(run)) => Json(run).into_response(),
        Ok(RunCancelOutcome::Finished) => {
            problem::problem(StatusCode::CONFLICT, "run_finished", vec![])
        }
        Ok(RunCancelOutcome::Missing) => problem::not_found(),
        Err(error) => {
            tracing::error!(%error, "cancelling a run failed");
            unavailable()
        }
    }
}
