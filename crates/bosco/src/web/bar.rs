//! `/api/v1/bar`: the owner's bar of pages, the same for all his devices, and its badges.

use std::collections::BTreeSet;

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use bosco_api::bar::{BarBadges, BarSeen, BarWrite};

use super::problem::Refusal;
use super::request::object;
use super::{HostState, problem};
use crate::bar::Written;

/// Five hundred pages and their looks fit; anything larger is not this body.
const MOST_BYTES: usize = 256 * 1024;

fn failed(error: String) -> Response {
    tracing::error!(error, "the bar of pages could not be read or written");
    problem::internal()
}

pub(super) async fn get(State(state): State<HostState>) -> Response {
    let Some(data) = state.data_dir.as_deref() else {
        return problem::internal();
    };
    match crate::bar::read(data) {
        Ok(bar) => Json(bar).into_response(),
        Err(error) => failed(error),
    }
}

/// `400 invalid` for what cannot be a bar, `409 bar_changed` when another device wrote first.
pub(super) async fn put(
    State(state): State<HostState>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let Some(data) = state.data_dir.as_deref() else {
        return Err(problem::internal().into());
    };
    let write: BarWrite = object(body, MOST_BYTES)?;
    Ok(match crate::bar::write(data, write) {
        Ok(Written::Applied(bar)) => Json(bar).into_response(),
        Ok(Written::Stale) => problem::issue(
            StatusCode::CONFLICT,
            "bar_changed",
            "the bar changed since it was read; read it again before writing",
        ),
        Ok(Written::Refused(why)) => problem::issue(StatusCode::BAD_REQUEST, "invalid", why),
        Err(error) => failed(error),
    })
}

/// For each page whose view names what is new, how many of those he has not seen.
pub(super) async fn badges(State(state): State<HostState>) -> Response {
    let Some(data) = state.data_dir.as_deref() else {
        return problem::internal();
    };
    let news = match &state.conversations {
        Some(conversations) => conversations.extensions().news().await,
        None => Ok(Default::default()),
    };
    match news {
        Ok(news) => {
            let seen = crate::bar::seen(data);
            let badges = news
                .into_iter()
                .map(|(page, keys)| {
                    let had = seen.get(&page);
                    let unseen = |key: &&String| had.is_none_or(|had| !had.contains(key));
                    let count = keys.iter().filter(unseen).count();
                    (page, count)
                })
                .collect();
            Json(BarBadges { badges }).into_response()
        }
        Err(error) => failed(error),
    }
}

pub(super) async fn seen(
    State(state): State<HostState>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let Some(data) = state.data_dir.as_deref() else {
        return Err(problem::internal().into());
    };
    let opened: BarSeen = object(body, MOST_BYTES)?;
    let there = || {
        let mut pages: BTreeSet<String> = state
            .engine
            .kept_displays()
            .ok()?
            .into_iter()
            .map(|kept| kept.id)
            .collect();
        if let Some(conversations) = &state.conversations {
            for item in conversations.extensions().list().ok()? {
                let views = item.views.into_iter();
                pages.extend(views.map(|view| format!("{}/{}", item.id, view.name)));
            }
        }
        Some(pages)
    };
    let kept = match &state.conversations {
        Some(conversations) => conversations.extensions().seen(&opened, there).await,
        None => crate::bar::mark_seen(data, &opened, there),
    };
    Ok(match kept {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => problem::malformed(),
        Err(error) => failed(error),
    })
}
