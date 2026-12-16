//! The owner's pause and resume of a workflow woken only by the webhook source (class Owner):
//! `GET /api/v1/workflows/{id}/pause?action=pause|resume` previews the transition and returns
//! the token that confirms exactly it; `POST /api/v1/workflows/{id}/pause` and `/resume` confirm
//! it with that token and the acknowledgement the preview names.
//!
//! A confirmation is never retried here: after an unclear answer the client reads the preview
//! again. A pause does not stop runs already started; a resume does not re-enable a stopped
//! source, release legacy held runs or resume a paused persona. Store faults answer `503
//! unavailable` without detail.

use assistant_api::web::WorkflowPauseRequest;
use assistant_engine::{WorkflowPauseAction, WorkflowPauseOutcome};
use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use super::{HostState, problem};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Action {
    Pause,
    Resume,
}

impl From<Action> for WorkflowPauseAction {
    fn from(action: Action) -> Self {
        match action {
            Action::Pause => Self::Pause,
            Action::Resume => Self::Resume,
        }
    }
}

/// `?action=pause` or `?action=resume`, and nothing else.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PreviewQuery {
    action: Action,
}

fn unavailable() -> Response {
    problem::problem(StatusCode::SERVICE_UNAVAILABLE, "unavailable", vec![])
}

/// `GET /api/v1/workflows/{id}/pause?action=pause|resume`: `200` with the preview, `400
/// malformed` for any other query, `404` when no such workflow exists, `503 unavailable`.
pub(super) async fn preview(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    query: Result<Query<PreviewQuery>, QueryRejection>,
) -> Response {
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    let Ok(Query(PreviewQuery { action })) = query else {
        return problem::malformed();
    };
    let engine = state.engine.clone();
    match tokio::task::spawn_blocking(move || engine.preview_workflow_pause(&id, action.into()))
        .await
    {
        Ok(Ok(Some(preview))) => Json(preview).into_response(),
        Ok(Ok(None)) => problem::not_found(),
        Ok(Err(error)) => {
            tracing::error!(%error, "previewing a workflow pause failed");
            unavailable()
        }
        Err(_) => unavailable(),
    }
}

/// `POST /api/v1/workflows/{id}/pause`.
pub(super) async fn pause(
    state: State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    confirm(state, id, body, WorkflowPauseAction::Pause).await
}

/// `POST /api/v1/workflows/{id}/resume`.
pub(super) async fn resume(
    state: State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    confirm(state, id, body, WorkflowPauseAction::Resume).await
}

/// The body's first JSON token opens an object. A derived struct otherwise also deserializes
/// from a positional array (`["<token>", "<ack>"]`), which the contract does not accept; checked
/// on the bytes rather than through `serde_json::Value`, whose map keeps one of two duplicate
/// keys silently.
pub(super) fn json_object(body: &[u8]) -> bool {
    body.iter()
        .find(|b| !matches!(b, b' ' | b'\t' | b'\n' | b'\r'))
        == Some(&b'{')
}

/// `{"preview_token", "acknowledge"}` with the endpoint's acknowledgement: `200
/// {"revision","paused"}` once committed; `400 malformed` for any other body; `404`; `409
/// already_paused`, `not_paused` or `preview_changed` with nothing written (read the preview
/// again); `503 unavailable`.
async fn confirm(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
    action: WorkflowPauseAction,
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
    // A derived struct also rejects a field given twice.
    let Ok(WorkflowPauseRequest {
        preview_token,
        acknowledge,
    }) = serde_json::from_slice(&body)
    else {
        return problem::malformed();
    };
    if acknowledge != action.acknowledgement() {
        return problem::malformed();
    }
    match state
        .engine
        .apply_workflow_pause(&id, action, &preview_token.0)
        .await
    {
        Ok(WorkflowPauseOutcome::Applied(applied)) => Json(applied).into_response(),
        Ok(WorkflowPauseOutcome::Stale(preview)) => {
            let refused = |code: &str| preview.blockers.iter().any(|b| b.code == code);
            let code = match action {
                WorkflowPauseAction::Pause if refused("already_paused") => "already_paused",
                WorkflowPauseAction::Resume if refused("not_paused") => "not_paused",
                _ => "preview_changed",
            };
            problem::problem(StatusCode::CONFLICT, code, vec![])
        }
        Ok(WorkflowPauseOutcome::Missing) => problem::not_found(),
        Ok(WorkflowPauseOutcome::MalformedToken) => problem::malformed(),
        Err(error) => {
            tracing::error!(%error, "confirming a workflow pause failed");
            unavailable()
        }
    }
}
