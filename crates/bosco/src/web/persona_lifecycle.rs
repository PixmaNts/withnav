//! The owner's pause, deletion and restore of a whole persona, over
//! [`crate::persona_lifecycle`]. All are Owner routes: they name folders of this machine, and
//! what depends on a persona, which the read-only bearer has no use for.

use std::path::PathBuf;
use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;

use super::HostState;
use super::conversations::Served;
use super::problem::{self, Refusal};
use super::request::{ByOwner, Empty, Object, PathOf, off_runtime, to_the_end};
use crate::persona_host::HostCore;
use crate::persona_lifecycle::{self as lifecycle, DeleteError, RestoreError};
use crate::personas::Persona;

fn diagnostic(code: &str, path: &str, message: String) -> bosco_core::api::web::Diagnostic {
    bosco_core::api::web::Diagnostic {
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

async fn set_paused(
    state: HostState,
    persona: Persona,
    paused: bool,
) -> Result<impl IntoResponse, Refusal> {
    let engine = state.engine.clone();
    let done = if paused {
        engine
            .pause_persona(persona.id())
            .await
            .map(|()| Default::default())
    } else {
        engine.resume_persona(persona.id()).await
    };
    let resumed = done.map_err(problem::failed("pausing or resuming a persona failed"))?;
    // A run that never started is its source's own driver's, which may sleep up to a minute:
    // driven here at once. A run is claimed once, whoever drives it.
    for source in resumed.sources {
        let engine = engine.clone();
        tokio::spawn(async move {
            if let Err(error) = engine.drive_source_runs(&source).await {
                tracing::error!(%error, source, "driving the runs a pause held failed");
            }
        });
    }
    Ok(Json(json!({
        "persona": persona.id(),
        "paused": paused,
        "released_runs": resumed.released_runs,
    })))
}

/// Nothing new starts as the persona, at once and across restarts; a running turn goes on. `200`
/// whether or not it was paused.
pub(super) async fn pause(
    _: ByOwner,
    State(state): State<HostState>,
    served: Served,
    _: Empty,
) -> Result<impl IntoResponse, Refusal> {
    set_paused(state, served.persona, true).await
}

/// What waited for the persona may start, `released_runs` of them runs of events received during
/// the pause.
pub(super) async fn resume(
    _: ByOwner,
    State(state): State<HostState>,
    served: Served,
    _: Empty,
) -> Result<impl IntoResponse, Refusal> {
    set_paused(state, served.persona, false).await
}

/// What deleting the persona would erase, move and leave, and what prevents it now. Changes
/// nothing.
pub(super) async fn view(
    _: ByOwner,
    served: Served,
    host: Arc<HostCore>,
) -> Result<Response, Refusal> {
    Ok(match lifecycle::view(&host, &served.persona).await {
        Ok(view) => Json(view).into_response(),
        Err(error) => delete_problem(error),
    })
}

/// What the owner confirms: the persona's id, typed, and the folder shown as erased (`null` when
/// none was). Both are required.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Confirmation {
    confirm: String,
    #[serde(deserialize_with = "Option::<PathBuf>::deserialize")]
    folder: Option<PathBuf>,
}

/// Deletes the persona. `202`: it is gone, and its data is erased before the answer; an erasing
/// that stops is tried again at the next start.
pub(super) async fn delete(
    _: ByOwner,
    served: Served,
    host: Arc<HostCore>,
    Object(confirmation): Object<Confirmation>,
) -> Result<Response, Refusal> {
    // Half a deletion would otherwise be finished at the next start only.
    to_the_end(async move {
        let folder = confirmation.folder.as_deref();
        let deleted = lifecycle::delete(&host, &served.persona, &confirmation.confirm, folder);
        Ok(match deleted.await {
            Ok(deleted) => (StatusCode::ACCEPTED, Json(deleted)).into_response(),
            Err(error) => delete_problem(error),
        })
    })
    .await
}

/// A deleted built-in persona is served again, with its default definition and none of its former
/// data.
pub(super) async fn restore(
    _: ByOwner,
    host: Arc<HostCore>,
    PathOf(id): PathOf,
    _: Empty,
) -> Result<impl IntoResponse, Refusal> {
    match lifecycle::restore(&host, &id).await {
        Ok(()) => Ok(Json(json!({"persona": id}))),
        Err(RestoreError::NotDeleted) => Err(problem::not_found().into()),
        Err(error @ RestoreError::Pending) => {
            let why = error.to_string();
            Err(refused(StatusCode::CONFLICT, "deletion_pending", "", why).into())
        }
        Err(RestoreError::Failed(error)) => Err(problem::failed(
            "restoring a built-in persona failed",
        )(error)),
    }
}

/// The personas created, restored or deleted that wait for a next start, the deletions that
/// failed with their reason, and the built-in personas that can be restored.
pub(super) async fn changes(_: ByOwner, host: Arc<HostCore>) -> Result<impl IntoResponse, Refusal> {
    let read = off_runtime(move || lifecycle::changes(&host)).await?;
    let changes = read.map_err(problem::failed("reading the personas' changes failed"))?;
    Ok(Json(json!({ "changes": changes })))
}
