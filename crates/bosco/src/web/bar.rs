//! `/api/v1/bar`: the owner's bar of pages, the same for all his devices, and its badges.

use std::collections::BTreeSet;
use std::path::Path;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use bosco_core::api::bar::{BarBadges, BarSeen, BarWrite};

use super::HostState;
use super::problem::{self, Refusal};
use super::request::Object;
use crate::bar::Written;

/// Five hundred pages and their looks fit; anything larger is not this body.
const MOST_BYTES: usize = 256 * 1024;

const UNREAD: &str = "the bar of pages could not be read or written";

/// Where the bar is kept.
fn data_dir(state: &HostState) -> Result<&Path, Refusal> {
    let data_dir = state.data_dir.as_deref();
    data_dir.ok_or_else(|| problem::internal().into())
}

pub(super) async fn get(State(state): State<HostState>) -> Result<impl IntoResponse, Refusal> {
    let bar = crate::bar::read(data_dir(&state)?).map_err(problem::failed(UNREAD))?;
    Ok(Json(bar))
}

/// `400 invalid` for what cannot be a bar, `409 bar_changed` when another device wrote first.
pub(super) async fn put(
    State(state): State<HostState>,
    Object(write): Object<BarWrite, MOST_BYTES>,
) -> Result<impl IntoResponse, Refusal> {
    match crate::bar::write(data_dir(&state)?, write).map_err(problem::failed(UNREAD))? {
        Written::Applied(bar) => Ok(Json(bar)),
        Written::Stale => Err(problem::issue(
            StatusCode::CONFLICT,
            "bar_changed",
            "the bar changed since it was read; read it again before writing",
        )
        .into()),
        Written::Refused(why) => {
            Err(problem::issue(StatusCode::BAD_REQUEST, "invalid", why).into())
        }
    }
}

/// For each page whose view names what is new, how many of those he has not seen.
pub(super) async fn badges(State(state): State<HostState>) -> Result<impl IntoResponse, Refusal> {
    let data = data_dir(&state)?;
    let news = match &state.conversations {
        Some(conversations) => conversations.apps().news().await,
        None => Ok(Default::default()),
    };
    let seen = crate::bar::seen(data);
    let badges = news
        .map_err(problem::failed(UNREAD))?
        .into_iter()
        .map(|(page, keys)| {
            let had = seen.get(&page);
            let unseen = |key: &&String| had.is_none_or(|had| !had.contains(key));
            let count = keys.iter().filter(unseen).count();
            (page, count)
        })
        .collect();
    Ok(Json(BarBadges { badges }))
}

pub(super) async fn seen(
    State(state): State<HostState>,
    Object(opened): Object<BarSeen, MOST_BYTES>,
) -> Result<StatusCode, Refusal> {
    let data = data_dir(&state)?;
    let there = || {
        let mut pages: BTreeSet<String> = state
            .engine
            .kept_displays()
            .ok()?
            .into_iter()
            .map(|kept| kept.id)
            .collect();
        if let Some(conversations) = &state.conversations {
            for item in conversations.apps().list().ok()? {
                let views = item.views.into_iter();
                pages.extend(views.map(|view| format!("{}/{}", item.id, view.name)));
            }
        }
        Some(pages)
    };
    let kept = match &state.conversations {
        Some(conversations) => conversations.apps().seen(&opened, there).await,
        None => crate::bar::mark_seen(data, &opened, there),
    };
    if !kept.map_err(problem::failed(UNREAD))? {
        return Err(problem::malformed().into());
    }
    Ok(StatusCode::NO_CONTENT)
}
