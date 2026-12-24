//! `/api/v1/apps`: the owner's bar of pages, the same for all his devices, and its badges.

use std::collections::BTreeSet;

use assistant_api::apps::{AppsBadges, AppsSeen, AppsWrite};
use assistant_api::web::Diagnostic;
use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::de::DeserializeOwned;

use super::{HostState, problem};
use crate::apps::Written;

/// Five hundred pages and their looks fit; anything larger is not this body.
const MOST_BYTES: usize = 256 * 1024;

fn read<T: DeserializeOwned>(body: Result<Bytes, BytesRejection>) -> Option<T> {
    body.ok()
        .filter(|body| body.len() <= MOST_BYTES)
        .and_then(|body| serde_json::from_slice(&body).ok())
}

fn failed(error: String) -> Response {
    tracing::error!(error, "the bar of pages could not be read or written");
    problem::internal()
}

pub(super) async fn get(State(state): State<HostState>) -> Response {
    let Some(data) = state.data_dir.as_deref() else {
        return problem::internal();
    };
    match crate::apps::read(data) {
        Ok(apps) => Json(apps).into_response(),
        Err(error) => failed(error),
    }
}

/// `400 invalid` for what cannot be a bar, `409 apps_changed` when another device wrote first.
pub(super) async fn put(
    State(state): State<HostState>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let Some(data) = state.data_dir.as_deref() else {
        return problem::internal();
    };
    let Some(write) = read::<AppsWrite>(body) else {
        return problem::malformed();
    };
    let told = |status, code: &str, message: &str| {
        let why = Diagnostic {
            code: code.to_owned(),
            path: String::new(),
            step_id: None,
            message: message.to_owned(),
        };
        problem::problem(status, code, vec![why])
    };
    match crate::apps::write(data, write) {
        Ok(Written::Applied(apps)) => Json(apps).into_response(),
        Ok(Written::Stale) => told(
            StatusCode::CONFLICT,
            "apps_changed",
            "the bar changed since it was read; read it again before writing",
        ),
        Ok(Written::Refused(why)) => told(StatusCode::BAD_REQUEST, "invalid", why),
        Err(error) => failed(error),
    }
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
            let seen = crate::apps::seen(data);
            let badges = news
                .into_iter()
                .map(|(page, keys)| {
                    let had = seen.get(&page);
                    let unseen = |key: &&String| had.is_none_or(|had| !had.contains(key));
                    let count = keys.iter().filter(unseen).count();
                    (page, count)
                })
                .collect();
            Json(AppsBadges { badges }).into_response()
        }
        Err(error) => failed(error),
    }
}

pub(super) async fn seen(
    State(state): State<HostState>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let Some(data) = state.data_dir.as_deref() else {
        return problem::internal();
    };
    let Some(opened) = read::<AppsSeen>(body) else {
        return problem::malformed();
    };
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
        None => crate::apps::mark_seen(data, &opened, there),
    };
    match kept {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => problem::malformed(),
        Err(error) => failed(error),
    }
}
