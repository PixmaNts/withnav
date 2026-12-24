//! The owner's timers and their notices: `GET /api/v1/timers` and `/api/v1/notices` (Read),
//! `POST /api/v1/timers`, `POST /api/v1/timers/{id}/cancel` and `POST /api/v1/notices/{id}/ack`
//! (Owner). A timer set here is the owner's; one a persona set names it and its conversation.
//! The host's timer worker fires them; these routes only read and change what is stored.

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use assistant_engine::{CancelTimer, EngineError, NewTimer, TimerCreator};

use super::{HostState, problem};

/// `?state=active` (the default) or `all` for timers; `unread` (the default) or `all` for
/// notices.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StateQuery {
    #[serde(default)]
    state: Option<String>,
}

/// `POST /api/v1/timers` body: what to remind of and when; any other field is malformed.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnerTimer {
    label: String,
    #[serde(default)]
    in_minutes: Option<u64>,
    #[serde(default)]
    at: Option<String>,
    #[serde(default)]
    every_minutes: Option<u64>,
}

fn failure(error: EngineError, what: &str) -> Response {
    match error {
        EngineError::Invalid(errors) => {
            problem::problem(StatusCode::UNPROCESSABLE_ENTITY, "invalid", errors)
        }
        other => {
            tracing::error!(error = %other, "{what} failed");
            problem::internal()
        }
    }
}

/// Runs a read off the async threads.
async fn read<T: Send + 'static>(
    state: &HostState,
    read: impl FnOnce(&assistant_engine::Engine) -> Result<T, EngineError> + Send + 'static,
) -> Result<T, EngineError> {
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || read(&engine))
        .await
        .unwrap_or_else(|_| Err(EngineError::Store("the read stopped".into())))
}

fn only(query: Result<Query<StateQuery>, QueryRejection>, default: &str) -> Option<bool> {
    let Ok(Query(query)) = query else {
        return None;
    };
    match query.state.as_deref().unwrap_or(default) {
        "all" => Some(false),
        word if word == default => Some(true),
        _ => None,
    }
}

/// `GET /api/v1/timers[?state=active|all]`: `{"timers": [...]}`, newest first, at most 200.
pub(super) async fn list(
    State(state): State<HostState>,
    query: Result<Query<StateQuery>, QueryRejection>,
) -> Response {
    let Some(active) = only(query, "active") else {
        return problem::malformed();
    };
    match read(&state, move |e| e.timers(active, None)).await {
        Ok(timers) => Json(serde_json::json!({ "timers": timers })).into_response(),
        Err(error) => failure(error, "listing timers"),
    }
}

/// `GET /api/v1/notices[?state=unread|all]`: `{"notices": [...]}`, newest first, at most 200.
pub(super) async fn notices(
    State(state): State<HostState>,
    query: Result<Query<StateQuery>, QueryRejection>,
) -> Response {
    let Some(unread) = only(query, "unread") else {
        return problem::malformed();
    };
    match read(&state, move |e| e.notices(unread, None)).await {
        Ok(notices) => Json(serde_json::json!({ "notices": notices })).into_response(),
        Err(error) => failure(error, "listing notices"),
    }
}

/// `POST /api/v1/timers`: the owner's timer. `201` with it; `422 invalid` per refused field.
pub(super) async fn create(
    State(state): State<HostState>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let Ok(body) = body else {
        return problem::malformed();
    };
    let Ok(timer) = serde_json::from_slice::<OwnerTimer>(&body) else {
        return problem::malformed();
    };
    let timer = NewTimer {
        label: timer.label,
        in_minutes: timer.in_minutes,
        at: timer.at,
        every_minutes: timer.every_minutes,
    };
    match state.engine.create_timer(TimerCreator::Owner, timer).await {
        Ok(timer) => (StatusCode::CREATED, Json(timer)).into_response(),
        Err(error) => failure(error, "setting a timer"),
    }
}

/// `POST /api/v1/timers/{id}/cancel`, empty body: stops any timer, the owner's or a persona's.
/// `200` with it; `409 timer_not_active` once it fired or was cancelled; `404`.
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
    match state.engine.cancel_timer(&id, None).await {
        Ok(CancelTimer::Cancelled(timer)) => Json(timer).into_response(),
        Ok(CancelTimer::NotActive(_)) => {
            problem::problem(StatusCode::CONFLICT, "timer_not_active", vec![])
        }
        Ok(CancelTimer::Missing) => problem::not_found(),
        Err(error) => failure(error, "cancelling a timer"),
    }
}

/// `POST /api/v1/notices/{id}/ack`, empty body: the owner read the notice. `200` with it,
/// again with the same answer when already read; `404`.
pub(super) async fn acknowledge(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    // « m12 » is a message of an extension, a bare number a reminder's firing.
    let Some((message, id)) = id
        .ok()
        .and_then(|Path(id)| {
            let digits = id.strip_prefix('m');
            let number = digits.unwrap_or(&id).parse::<i64>().ok()?;
            Some((digits.is_some(), number))
        })
        .filter(|(_, id)| *id > 0)
    else {
        return problem::not_found();
    };
    if let Err(refused) = super::conversations::empty_body(body) {
        return *refused;
    }
    let read = if message {
        state.engine.acknowledge_message(id).await
    } else {
        state.engine.acknowledge_notice(id).await
    };
    match read {
        Ok(Some(notice)) => Json(notice).into_response(),
        Ok(None) => problem::not_found(),
        Err(error) => failure(error, "acknowledging a notice"),
    }
}
