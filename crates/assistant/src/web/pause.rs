//! The owner's pause and resume of any workflow (class Owner): `GET /api/v1/workflows/{id}/pause`
//! reads it, `POST .../pause` and `.../resume` (empty body) change it. Each answers the workflow
//! as it is after the request; doing either twice is the same as once.

use assistant_api::web::WorkflowPause;
use assistant_engine::EngineError;
use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection};
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};

use super::problem::Refusal;
use super::request::{empty_body, params};
use super::{HostState, problem};

fn answer(outcome: Result<Option<WorkflowPause>, EngineError>) -> Response {
    match outcome {
        Ok(Some(pause)) => Json(pause).into_response(),
        Ok(None) => problem::not_found(),
        Err(error) => {
            tracing::error!(%error, "a workflow pause failed");
            problem::unavailable()
        }
    }
}

pub(super) async fn read(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
) -> Result<Response, Refusal> {
    let id = params(id)?;
    let engine = state.engine.clone();
    Ok(
        match tokio::task::spawn_blocking(move || engine.workflow_pause(&id)).await {
            Ok(outcome) => answer(outcome),
            Err(_) => problem::unavailable(),
        },
    )
}

pub(super) async fn pause(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let id = params(id)?;
    empty_body(body)?;
    Ok(answer(state.engine.pause_workflow(&id).await))
}

pub(super) async fn resume(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let id = params(id)?;
    empty_body(body)?;
    Ok(answer(state.engine.resume_workflow(&id).await))
}
