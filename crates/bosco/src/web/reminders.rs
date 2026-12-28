//! The owner's reminders and their firings. A reminder set here is the owner's; one a persona set
//! names it and its conversation. The host's reminder worker fires them; these routes only read
//! and change what is stored.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use bosco_engine::{CancelReminder, NewReminder, ReminderCreator};
use serde::Deserialize;

use super::HostState;
use super::problem::{self, Refusal};
use super::request::{Empty, Object, PathOf, QueryOf, StateFilter, engine_read, found};

/// `POST /api/v1/reminders` body: what to remind of and when; any other field is malformed.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OwnerReminder {
    label: String,
    #[serde(default)]
    in_minutes: Option<u64>,
    #[serde(default)]
    at: Option<String>,
    #[serde(default)]
    every_minutes: Option<u64>,
}

/// Newest first, at most 200; `?state=active` (the default) or `all`.
pub(super) async fn list(
    State(state): State<HostState>,
    QueryOf(filter): QueryOf<StateFilter>,
) -> Result<impl IntoResponse, Refusal> {
    let active = filter.only("active")?;
    let reminders = engine_read(state.engine, move |e| e.reminders(active, None)).await?;
    Ok(Json(serde_json::json!({ "reminders": reminders })))
}

/// Newest first, at most 200; `?state=unread` (the default) or `all`.
pub(super) async fn firings(
    State(state): State<HostState>,
    QueryOf(filter): QueryOf<StateFilter>,
) -> Result<impl IntoResponse, Refusal> {
    let unread = filter.only("unread")?;
    let firings = engine_read(state.engine, move |e| e.firings(unread, None)).await?;
    Ok(Json(serde_json::json!({ "firings": firings })))
}

/// The owner's reminder. `201` with it; `422 invalid` per refused field.
pub(super) async fn create(
    State(state): State<HostState>,
    Object(reminder): Object<OwnerReminder>,
) -> Result<impl IntoResponse, Refusal> {
    let reminder = NewReminder {
        label: reminder.label,
        in_minutes: reminder.in_minutes,
        at: reminder.at,
        every_minutes: reminder.every_minutes,
    };
    let creator = ReminderCreator::Owner;
    let created = state.engine.create_reminder(creator, reminder).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// Stops any reminder, the owner's or a persona's. `409 reminder_not_active` once it fired or
/// was cancelled.
pub(super) async fn cancel(
    State(state): State<HostState>,
    PathOf(id): PathOf,
    _: Empty,
) -> Result<impl IntoResponse, Refusal> {
    match state.engine.cancel_reminder(&id, None).await? {
        CancelReminder::Cancelled(reminder) => Ok(Json(reminder)),
        CancelReminder::NotActive(_) => Err(problem::conflict("reminder_not_active").into()),
        CancelReminder::Missing => Err(problem::not_found().into()),
    }
}

/// The owner read the firing; again with the same answer when already read.
pub(super) async fn acknowledge(
    State(state): State<HostState>,
    PathOf(id): PathOf,
    _: Empty,
) -> Result<impl IntoResponse, Refusal> {
    // « m12 » is a message of an app, a bare number a reminder's firing.
    let digits = id.strip_prefix('m');
    let number = digits.unwrap_or(&id).parse::<i64>().ok();
    let Some(number) = number.filter(|number| *number > 0) else {
        return Err(problem::not_found().into());
    };
    let read = match digits {
        Some(_) => state.engine.acknowledge_message(number).await?,
        None => state.engine.acknowledge_firing(number).await?,
    };
    found(read)
}
