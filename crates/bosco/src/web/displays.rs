//! The displays the owner keeps: listing them, saying how an answer can be kept, keeping,
//! changing, reading again and removing one. A refresh is answered at once and goes on by itself:
//! the model may take minutes, longer than a proxy waits.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use bosco_core::api::web::{AnswerRef, KeepRequest, KeptChange, KeptDisplay};
use bosco_engine::ChangeKept;

use super::HostState;
use super::problem::{self, Refusal};
use super::request::{Empty, Object, PathOf, QueryOf};
use crate::displays::refresh::Refresh;
use crate::displays::{Kept, keep, offer};
use crate::persona_host::HostCore;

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

/// Every kept display, in the order they were kept.
pub(super) async fn list(State(state): State<HostState>) -> Result<impl IntoResponse, Refusal> {
    let (running, kept) = beside(&state, || state.engine.kept_displays());
    let kept: Vec<_> = kept?.into_iter().map(|kept| live(&running, kept)).collect();
    Ok(Json(serde_json::json!({ "displays": kept })))
}

/// The conversation of the answer could not be read: nothing was done.
fn unread() -> Refusal {
    problem::issue(
        StatusCode::SERVICE_UNAVAILABLE,
        "conversation_unread",
        "the conversation could not be read: try again",
    )
    .into()
}

/// How this drawn answer can be kept. Nothing is read again to say so.
pub(super) async fn offered(
    host: Arc<HostCore>,
    QueryOf(source): QueryOf<AnswerRef>,
) -> Result<impl IntoResponse, Refusal> {
    match offer(&host, &source).await {
        Ok(Some((offer, ..))) => Ok(Json(offer)),
        Ok(None) => Err(problem::not_found().into()),
        Err(_) => Err(unread()),
    }
}

/// `201` with the display kept; `422 invalid` per refused field, `mode` among them when this
/// answer cannot be kept that way; `404` without such an answer.
pub(super) async fn create(
    host: Arc<HostCore>,
    Object(request): Object<KeepRequest>,
) -> Result<impl IntoResponse, Refusal> {
    match keep(&host, request).await? {
        Kept::Yes(kept) => Ok((StatusCode::CREATED, Json(kept))),
        Kept::Missing => Err(problem::not_found().into()),
        Kept::Unread => Err(unread()),
    }
}

/// Another name or place.
pub(super) async fn change(
    State(state): State<HostState>,
    PathOf(id): PathOf,
    Object(KeptChange { name, place }): Object<KeptChange>,
) -> Result<impl IntoResponse, Refusal> {
    let (running, changing) = beside(&state, || {
        state
            .engine
            .change_kept_display(&id, ChangeKept { name, place })
    });
    let kept = changing.await?.ok_or_else(problem::not_found)?;
    Ok(Json(live(&running, kept)))
}

/// `202` once the reading started, or goes on already; the list then says what came of it.
/// `409 a_copy` for a dated copy.
pub(super) async fn refresh(
    State(state): State<HostState>,
    host: Arc<HostCore>,
    PathOf(id): PathOf,
    _: Empty,
) -> Result<impl IntoResponse, Refusal> {
    let (kept, _) = state
        .engine
        .kept_display(&id)?
        .ok_or_else(problem::not_found)?;
    if kept.mode == "as_is" {
        return Err(problem::conflict("a_copy").into());
    }
    if let Some(refresh) = Refresh::start(&host, &id) {
        tokio::spawn(refresh.run());
    }
    let refreshing = KeptDisplay {
        refreshing: true,
        ..kept
    };
    Ok((StatusCode::ACCEPTED, Json(refreshing)))
}

/// Its question is no longer asked.
pub(super) async fn remove(
    State(state): State<HostState>,
    PathOf(id): PathOf,
) -> Result<StatusCode, Refusal> {
    if !state.engine.remove_kept_display(&id).await? {
        return Err(problem::not_found().into());
    }
    Ok(StatusCode::NO_CONTENT)
}
