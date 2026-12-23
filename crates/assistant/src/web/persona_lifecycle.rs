//! The owner's pause, deletion and restore of a whole persona, over
//! [`crate::persona_lifecycle`]. All are Owner routes: they name folders of this machine, and
//! what depends on a persona, which the read-only bearer has no use for.

use std::path::PathBuf;

use axum::Extension;
use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;

use super::conversations::{Params, empty_body, host, owner_only, params, served};
use super::{Caller, HostState, problem};
use crate::persona_lifecycle::{self as lifecycle, DeleteError, DismissError, RestoreError};

fn diagnostic(code: &str, path: &str, message: String) -> assistant_api::web::Diagnostic {
    assistant_api::web::Diagnostic {
        code: code.to_owned(),
        path: path.to_owned(),
        step_id: None,
        message,
    }
}

fn refused(status: StatusCode, code: &str, path: &str, message: String) -> Response {
    problem::problem(status, code, vec![diagnostic(code, path, message)])
}

fn delete_problem(error: DeleteError) -> Response {
    let message = error.to_string();
    match error {
        DeleteError::Protected => refused(StatusCode::CONFLICT, "persona_protected", "", message),
        DeleteError::Unconfirmed => refused(
            StatusCode::UNPROCESSABLE_ENTITY,
            "confirmation_mismatch",
            "/confirm",
            message,
        ),
        DeleteError::Changed => {
            refused(StatusCode::CONFLICT, "deletion_changed", "/folder", message)
        }
        DeleteError::InUse(blockers) => problem::problem(
            StatusCode::CONFLICT,
            "persona_in_use",
            blockers
                .into_iter()
                .map(|blocker| {
                    let names: Vec<&str> = blocker
                        .items
                        .iter()
                        .map(|item| item.title.as_str())
                        .collect();
                    let message = if names.is_empty() {
                        blocker.message
                    } else {
                        format!("{} ({})", blocker.message, names.join(", "))
                    };
                    diagnostic(blocker.code, "", message)
                })
                .collect(),
        ),
        DeleteError::Failed(error) => {
            tracing::error!(%error, "a persona deletion failed");
            problem::internal()
        }
    }
}

macro_rules! try_response {
    ($value:expr) => {
        match $value {
            Ok(value) => value,
            Err(refused) => return *refused,
        }
    };
}

/// Runs `work` to its end even when the browser drops the request: half a deletion would
/// otherwise wait for the next start.
pub(super) async fn to_the_end(work: impl Future<Output = Response> + Send + 'static) -> Response {
    match tokio::spawn(work).await {
        Ok(response) => response,
        Err(error) => {
            tracing::error!(%error, "an operation of the owner stopped");
            problem::internal()
        }
    }
}

async fn set_paused(
    state: HostState,
    caller: Caller,
    raw: Params<String>,
    body: Result<Bytes, BytesRejection>,
    paused: bool,
) -> Response {
    try_response!(owner_only(caller));
    let (persona, _) = try_response!(params(raw).and_then(|id| served(&state, &id)));
    try_response!(empty_body(body));
    let engine = state.engine.clone();
    let done = if paused {
        engine
            .pause_persona(persona.id())
            .await
            .map(|()| Default::default())
    } else {
        engine.resume_persona(persona.id()).await
    };
    match done {
        Ok(resumed) => {
            // A run that never started is its source's own driver's, which may sleep up to a
            // minute: driven here at once. A run is claimed once, whoever drives it.
            for source in resumed.sources {
                let engine = engine.clone();
                tokio::spawn(async move {
                    if let Err(error) = engine.drive_source_runs(&source).await {
                        tracing::error!(%error, source, "driving the runs a pause held failed");
                    }
                });
            }
            Json(json!({
                "persona": persona.id(),
                "paused": paused,
                "released_runs": resumed.released_runs,
            }))
            .into_response()
        }
        Err(error) => {
            tracing::error!(%error, persona = persona.id(), "pausing or resuming failed");
            problem::internal()
        }
    }
}

/// `POST /api/v1/personas/{persona}/pause`, empty body: nothing new starts as the persona, at
/// once and across restarts; a running turn goes on. `200` whether or not it was paused.
pub(super) async fn pause(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw: Params<String>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    set_paused(state, caller, raw, body, true).await
}

/// `POST /api/v1/personas/{persona}/resume`, empty body: what waited for the persona may start,
/// `released_runs` of them runs of events received during the pause.
pub(super) async fn resume(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw: Params<String>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    set_paused(state, caller, raw, body, false).await
}

/// `GET /api/v1/personas/{persona}/deletion`: what deleting the persona would erase, move and
/// leave, and what prevents it now. Changes nothing.
pub(super) async fn view(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw: Params<String>,
) -> Response {
    try_response!(owner_only(caller));
    let (persona, _) = try_response!(params(raw).and_then(|id| served(&state, &id)));
    let core = try_response!(host(&state));
    match lifecycle::view(&core, &persona).await {
        Ok(view) => Json(view).into_response(),
        Err(error) => delete_problem(error),
    }
}

/// What the owner confirms: the persona's id, typed, and the folder shown as erased (`null` when
/// none was). Both are required.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirmation {
    confirm: String,
    #[serde(deserialize_with = "Option::<PathBuf>::deserialize")]
    folder: Option<PathBuf>,
}

/// `POST /api/v1/personas/{persona}/deletion`: deletes the persona. `202`: it is gone, and its
/// data is erased at the next start, since its conversation database stays open until then.
pub(super) async fn delete(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw: Params<String>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    try_response!(owner_only(caller));
    let (persona, _) = try_response!(params(raw).and_then(|id| served(&state, &id)));
    let core = try_response!(host(&state));
    let Some(confirmation) = body
        .ok()
        .and_then(|body| serde_json::from_slice::<Confirmation>(&body).ok())
    else {
        return problem::malformed();
    };
    to_the_end(async move {
        let folder = confirmation.folder.as_deref();
        match lifecycle::request(&core, &persona, &confirmation.confirm, folder).await {
            Ok(deleted) => (StatusCode::ACCEPTED, Json(deleted)).into_response(),
            Err(error) => delete_problem(error),
        }
    })
    .await
}

/// `DELETE /api/v1/personas/{persona}/deletion`, empty body: keeps a persona whose deletion was
/// not confirmed in this home, or marks as read what a finished deletion left in place. Erases
/// nothing.
pub(super) async fn dismiss(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw: Params<String>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    try_response!(owner_only(caller));
    let id = try_response!(params(raw));
    let core = try_response!(host(&state));
    try_response!(empty_body(body));
    to_the_end(async move {
        match lifecycle::dismiss(&core, &id).await {
            Ok(()) => Json(json!({ "persona": id })).into_response(),
            Err(DismissError::NotDeleted) => problem::not_found(),
            Err(error @ DismissError::Pending) => refused(
                StatusCode::CONFLICT,
                "deletion_pending",
                "",
                error.to_string(),
            ),
            Err(error @ DismissError::ByHand(_)) => {
                refused(StatusCode::CONFLICT, "not_a_file", "", error.to_string())
            }
            Err(DismissError::Failed(error)) => {
                tracing::error!(%error, "dismissing a deletion failed");
                problem::internal()
            }
        }
    })
    .await
}

/// `POST /api/v1/personas/{persona}/restore`, empty body: a deleted built-in persona is served
/// again, with its default definition and none of its former data, from the next start.
pub(super) async fn restore(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw: Params<String>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    try_response!(owner_only(caller));
    let id = try_response!(params(raw));
    let core = try_response!(host(&state));
    try_response!(empty_body(body));
    match lifecycle::restore(&core, &id).await {
        Ok(()) => Json(json!({"persona": id, "pending_restart": ["persona"]})).into_response(),
        Err(RestoreError::NotDeleted) => problem::not_found(),
        Err(error @ RestoreError::Pending) => refused(
            StatusCode::CONFLICT,
            "deletion_pending",
            "",
            error.to_string(),
        ),
        Err(RestoreError::Failed(error)) => {
            tracing::error!(%error, "restoring a built-in persona failed");
            problem::internal()
        }
    }
}

/// `GET /api/v1/persona-changes`: the personas created, restored or deleted that wait for a
/// restart, the deletions that failed with their reason, and the built-in personas that can be
/// restored.
pub(super) async fn changes(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
) -> Response {
    try_response!(owner_only(caller));
    let core = try_response!(host(&state));
    match tokio::task::spawn_blocking(move || lifecycle::changes(&core)).await {
        Ok(Ok(changes)) => Json(json!({ "changes": changes })).into_response(),
        Ok(Err(error)) => {
            tracing::error!(%error, "reading the personas' changes failed");
            problem::internal()
        }
        Err(error) => {
            tracing::error!(%error, "reading the personas' changes stopped");
            problem::internal()
        }
    }
}
