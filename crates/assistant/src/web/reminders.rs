//! The owner's reminders and their firings: `GET /api/v1/reminders` and `/api/v1/reminder-firings` (Read),
//! `POST /api/v1/reminders`, `POST /api/v1/reminders/{id}/cancel` and `POST /api/v1/reminder-firings/{id}/ack`
//! (Owner). A reminder set here is the owner's; one a persona set names it and its conversation.
//! The host's reminder worker fires them; these routes only read and change what is stored.

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use assistant_engine::{CancelReminder, EngineError, NewReminder, ReminderCreator};

use super::request::params;
use super::request::{NO_OWN_LIMIT, empty_body, object};
use super::{
    HostState,
    problem::{self, Refusal},
};

/// `?state=active` (the default) or `all` for reminders; `unread` (the default) or `all` for
/// firings.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StateQuery {
    #[serde(default)]
    state: Option<String>,
}

/// `POST /api/v1/reminders` body: what to remind of and when; any other field is malformed.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnerReminder {
    label: String,
    #[serde(default)]
    in_minutes: Option<u64>,
    #[serde(default)]
    at: Option<String>,
    #[serde(default)]
    every_minutes: Option<u64>,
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

/// `GET /api/v1/reminders[?state=active|all]`: `{"reminders": [...]}`, newest first, at most 200.
pub(super) async fn list(
    State(state): State<HostState>,
    query: Result<Query<StateQuery>, QueryRejection>,
) -> Response {
    let Some(active) = only(query, "active") else {
        return problem::malformed();
    };
    match read(&state, move |e| e.reminders(active, None)).await {
        Ok(reminders) => Json(serde_json::json!({ "reminders": reminders })).into_response(),
        Err(error) => problem::engine_failure(error, "listing reminders failed"),
    }
}

/// `GET /api/v1/reminder-firings[?state=unread|all]`: `{"firings": [...]}`, newest first, at most 200.
pub(super) async fn firings(
    State(state): State<HostState>,
    query: Result<Query<StateQuery>, QueryRejection>,
) -> Response {
    let Some(unread) = only(query, "unread") else {
        return problem::malformed();
    };
    match read(&state, move |e| e.firings(unread, None)).await {
        Ok(firings) => Json(serde_json::json!({ "firings": firings })).into_response(),
        Err(error) => problem::engine_failure(error, "listing firings failed"),
    }
}

/// `POST /api/v1/reminders`: the owner's reminder. `201` with it; `422 invalid` per refused field.
pub(super) async fn create(
    State(state): State<HostState>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let reminder: OwnerReminder = object(body, NO_OWN_LIMIT)?;
    let reminder = NewReminder {
        label: reminder.label,
        in_minutes: reminder.in_minutes,
        at: reminder.at,
        every_minutes: reminder.every_minutes,
    };
    Ok(
        match state
            .engine
            .create_reminder(ReminderCreator::Owner, reminder)
            .await
        {
            Ok(reminder) => (StatusCode::CREATED, Json(reminder)).into_response(),
            Err(error) => problem::engine_failure(error, "setting a reminder failed"),
        },
    )
}

/// `POST /api/v1/reminders/{id}/cancel`, empty body: stops any reminder, the owner's or a persona's.
/// `200` with it; `409 reminder_not_active` once it fired or was cancelled; `404`.
pub(super) async fn cancel(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let id = params(id)?;
    empty_body(body)?;
    Ok(match state.engine.cancel_reminder(&id, None).await {
        Ok(CancelReminder::Cancelled(reminder)) => Json(reminder).into_response(),
        Ok(CancelReminder::NotActive(_)) => {
            problem::problem(StatusCode::CONFLICT, "reminder_not_active", vec![])
        }
        Ok(CancelReminder::Missing) => problem::not_found(),
        Err(error) => problem::engine_failure(error, "cancelling a reminder failed"),
    })
}

/// `POST /api/v1/reminder-firings/{id}/ack`, empty body: the owner read the firing. `200` with it,
/// again with the same answer when already read; `404`.
pub(super) async fn acknowledge(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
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
        return Err(problem::not_found().into());
    };
    empty_body(body)?;
    let read = if message {
        state.engine.acknowledge_message(id).await
    } else {
        state.engine.acknowledge_firing(id).await
    };
    Ok(match read {
        Ok(Some(firing)) => Json(firing).into_response(),
        Ok(None) => problem::not_found(),
        Err(error) => problem::engine_failure(error, "acknowledging a firing failed"),
    })
}
