//! The displays the owner keeps: `GET /api/v1/displays` (Read) lists them, `GET
//! /api/v1/displays/offer` says how an answer can be kept, and the Owner routes keep, change,
//! read again and remove one. A refresh is answered at once and goes on by itself: the model may
//! take minutes, longer than a proxy waits.

use std::sync::Arc;

use assistant_api::web::{AnswerRef, KeepRequest, KeptChange, KeptDisplay};
use assistant_engine::{ChangeKept, EngineError};
use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::de::DeserializeOwned;

use super::{HostState, problem};
use crate::displays::refresh::Refresh;
use crate::displays::{Kept, keep, offer};
use crate::persona_host::HostCore;

fn failure(error: EngineError) -> Response {
    match error {
        EngineError::Invalid(errors) => {
            problem::problem(StatusCode::UNPROCESSABLE_ENTITY, "invalid", errors)
        }
        error => {
            tracing::error!(%error, "the kept displays");
            problem::internal()
        }
    }
}

fn host(state: &HostState) -> Result<Arc<HostCore>, Box<Response>> {
    let conversations = state.conversations.as_ref();
    conversations
        .map(|conversations| Arc::clone(&conversations.host))
        .ok_or_else(|| {
            Box::new(problem::problem(
                StatusCode::SERVICE_UNAVAILABLE,
                "conversations_unavailable",
                vec![],
            ))
        })
}

fn parsed<T: DeserializeOwned>(body: Result<Bytes, BytesRejection>) -> Result<T, Box<Response>> {
    let body = body.map_err(|_| Box::new(problem::malformed()))?;
    serde_json::from_slice(&body).map_err(|_| Box::new(problem::malformed()))
}

/// What `read` gives, after the displays being read again ([`crate::displays::refresh::Running::beside`]).
fn beside<T>(state: &HostState, read: impl FnOnce() -> T) -> (Vec<String>, T) {
    match &state.conversations {
        Some(conversations) => conversations.host.refreshing.beside(read),
        None => (vec![], read()),
    }
}

/// `kept` with whether it is being read again.
fn live(running: &[String], mut kept: KeptDisplay) -> KeptDisplay {
    kept.refreshing = running.contains(&kept.id);
    kept
}

macro_rules! or_respond {
    ($result:expr) => {
        match $result {
            Ok(value) => value,
            Err(response) => return *response,
        }
    };
}

/// `GET /api/v1/displays`: every kept display, in the order they were kept.
pub(super) async fn list(State(state): State<HostState>) -> Response {
    let (running, kept) = beside(&state, || state.engine.kept_displays());
    match kept {
        Ok(kept) => {
            let kept: Vec<_> = kept.into_iter().map(|kept| live(&running, kept)).collect();
            Json(serde_json::json!({ "displays": kept })).into_response()
        }
        Err(error) => failure(error),
    }
}

/// `GET /api/v1/displays/offer?persona&conversation&call`: how this drawn answer can be kept.
/// Nothing is read again to say so. `404` when there is no such answer.
pub(super) async fn offered(
    State(state): State<HostState>,
    source: Result<Query<AnswerRef>, QueryRejection>,
) -> Response {
    let Ok(Query(source)) = source else {
        return problem::malformed();
    };
    let host = or_respond!(host(&state));
    match offer(&host, &source).await {
        Ok(Some((offer, ..))) => Json(offer).into_response(),
        Ok(None) => problem::not_found(),
        Err(_) => unread(),
    }
}

/// The conversation of the answer could not be read: nothing was done.
fn unread() -> Response {
    problem::problem(
        StatusCode::SERVICE_UNAVAILABLE,
        "conversation_unread",
        vec![assistant_api::web::Diagnostic {
            code: "conversation_unread".into(),
            path: String::new(),
            step_id: None,
            message: "the conversation could not be read: try again".into(),
        }],
    )
}

/// `POST /api/v1/displays`: `201` with the display kept; `422 invalid` per refused field, `mode`
/// among them when this answer cannot be kept that way; `404` without such an answer.
pub(super) async fn create(
    State(state): State<HostState>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let request: KeepRequest = or_respond!(parsed(body));
    let host = or_respond!(host(&state));
    match keep(&host, request).await {
        Ok(Kept::Yes(kept)) => (StatusCode::CREATED, Json(kept)).into_response(),
        Ok(Kept::Missing) => problem::not_found(),
        Ok(Kept::Unread) => unread(),
        Err(error) => failure(error),
    }
}

/// `PATCH /api/v1/displays/{id}`: another name or place. `200` with it; `422`; `404`.
pub(super) async fn change(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    let KeptChange { name, place } = or_respond!(parsed(body));
    let (running, changing) = beside(&state, || {
        state
            .engine
            .change_kept_display(&id, ChangeKept { name, place })
    });
    match changing.await {
        Ok(Some(kept)) => Json(live(&running, kept)).into_response(),
        Ok(None) => problem::not_found(),
        Err(error) => failure(error),
    }
}

/// `POST /api/v1/displays/{id}/refresh`, empty body: `202` once the reading started, or goes on
/// already; the list then says what came of it. `409 a_copy` for a dated copy; `404`.
pub(super) async fn refresh(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    or_respond!(super::conversations::empty_body(body));
    let host = or_respond!(host(&state));
    let kept = match state.engine.kept_display(&id) {
        Ok(Some((kept, _))) => kept,
        Ok(None) => return problem::not_found(),
        Err(error) => return failure(error),
    };
    if kept.mode == "as_is" {
        return problem::problem(StatusCode::CONFLICT, "a_copy", vec![]);
    }
    if let Some(refresh) = Refresh::start(&host, &id) {
        tokio::spawn(refresh.run());
    }
    (
        StatusCode::ACCEPTED,
        Json(KeptDisplay {
            refreshing: true,
            ..kept
        }),
    )
        .into_response()
}

/// `DELETE /api/v1/displays/{id}`: `204`; its question is no longer asked. `404`.
pub(super) async fn remove(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
) -> Response {
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    match state.engine.remove_kept_display(&id).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => problem::not_found(),
        Err(error) => failure(error),
    }
}
