//! The paired browsers on the owner's page: `/api/v1/admin/devices`, all Owner routes. A paired
//! browser mints and cancels pairing links, lists the browsers, and disconnects one or all the
//! others. Also what a disconnection needs elsewhere: closing the event streams already open.

use std::time::Duration;

use assistant_api::admin::{
    AdminDevice, AdminDevices, DevicesDisconnected, PairingLink, PendingLink,
};
use axum::Json;
use axum::body::Body;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;

use super::handlers::{now_ms, rfc3339};
use super::{Caller, HostState, browser, problem};
use crate::auth;
use crate::pairing::{Disconnected, PairingStore};

/// How often an open stream checks its session: a revocation from the command line, another
/// process, and the session's own expiry are seen only this way.
const STREAM_CHECK: Duration = Duration::from_secs(5);

/// A longer description is not a browser's.
const MAX_USER_AGENT: usize = 512;

/// The first word found wins: Edge, Opera and Samsung's browser also say Chrome, which also says
/// Safari.
const BROWSERS: [(&str, &str); 11] = [
    ("Edg/", "Edge"),
    ("EdgA/", "Edge"),
    ("EdgiOS/", "Edge"),
    ("OPR/", "Opera"),
    ("SamsungBrowser/", "Samsung Internet"),
    ("FxiOS/", "Firefox"),
    ("Firefox/", "Firefox"),
    ("CriOS/", "Chrome"),
    ("Chrome/", "Chrome"),
    ("Chromium/", "Chromium"),
    ("Safari/", "Safari"),
];
/// Android also says Linux, and an iPhone says Mac OS X.
const SYSTEMS: [(&str, &str); 7] = [
    ("iPhone", "iPhone"),
    ("iPad", "iPad"),
    ("Android", "Android"),
    ("CrOS", "ChromeOS"),
    ("Windows", "Windows"),
    ("Macintosh", "Mac"),
    ("Linux", "Linux"),
];

/// A short name for the browser behind `headers`, made only of the words above: nothing the
/// browser sent is kept or shown.
pub(super) fn browser_name(headers: &HeaderMap) -> Option<String> {
    let agent = headers.get(header::USER_AGENT)?.to_str().ok()?;
    if agent.len() > MAX_USER_AGENT {
        return None;
    }
    let find = |words: &[(&str, &'static str)]| {
        words
            .iter()
            .find(|(word, _)| agent.contains(word))
            .map(|(_, name)| *name)
    };
    match (find(&BROWSERS), find(&SYSTEMS)) {
        (Some(browser), Some(system)) => Some(format!("{browser} sur {system}")),
        (Some(browser), None) => Some(browser.to_owned()),
        (None, Some(system)) => Some(format!("Navigateur sur {system}")),
        (None, None) => None,
    }
}

fn seconds_left(expires_at: i64, now: i64) -> i64 {
    (expires_at - now).max(0) / 1000
}

/// Runs `operation` with the caller's session secret. `None` from it is a session revoked since
/// the credential check: `401`, as for any other request of that browser.
async fn as_owner<T: Send + 'static>(
    state: &HostState,
    headers: &HeaderMap,
    operation: impl FnOnce(&mut PairingStore, &str, i64) -> anyhow::Result<Option<T>> + Send + 'static,
) -> Result<T, Box<Response>> {
    let Some(secret) = auth::session_cookie(headers).map(str::to_owned) else {
        return Err(Box::new(problem::unauthenticated()));
    };
    let done = browser::browser_operation(state.browser_db.clone(), move |store| {
        operation(store, &secret, now_ms())
    })
    .await;
    match done {
        Ok(Some(value)) => Ok(value),
        Ok(None) => Err(Box::new(problem::unauthenticated())),
        Err(_) => Err(Box::new(problem::internal())),
    }
}

/// `GET /api/v1/admin/devices`: the paired browsers and the links not used yet.
pub(super) async fn list(State(state): State<HostState>, headers: HeaderMap) -> Response {
    let listed = as_owner(&state, &headers, |store, secret, now| {
        Ok(store.list(secret, now)?.map(|listing| AdminDevices {
            devices: listing
                .devices
                .into_iter()
                .map(|device| AdminDevice {
                    id: device.id,
                    name: device.name,
                    paired_at: rfc3339(device.paired_at),
                    last_used_at: device.last_used_at.map(rfc3339),
                    expires_at: rfc3339(device.expires_at),
                    current: device.current,
                })
                .collect(),
            pending_links: listing
                .links
                .into_iter()
                .map(|link| PendingLink {
                    id: link.id,
                    expires_in_seconds: seconds_left(link.expires_at, now),
                })
                .collect(),
        }))
    })
    .await;
    match listed {
        Ok(listed) => Json(listed).into_response(),
        Err(refusal) => *refusal,
    }
}

/// `POST /api/v1/admin/devices/links`: `201` with a new code, never given again. The page makes
/// the link, from the address the owner is browsing with.
pub(super) async fn mint(State(state): State<HostState>, headers: HeaderMap) -> Response {
    let minted = as_owner(&state, &headers, |store, secret, now| {
        Ok(store.mint_link(secret, now)?.map(|link| PairingLink {
            id: link.id,
            code: link.code,
            expires_in_seconds: seconds_left(link.expires_at, now),
        }))
    })
    .await;
    match minted {
        Ok(link) => (StatusCode::CREATED, Json(link)).into_response(),
        Err(refusal) => *refusal,
    }
}

/// `DELETE /api/v1/admin/devices/links/{id}`: `204`, or `404` for a link used, expired or
/// cancelled already.
pub(super) async fn cancel(
    State(state): State<HostState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
) -> Response {
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    match as_owner(&state, &headers, move |store, secret, now| {
        store.cancel_link(secret, &id, now)
    })
    .await
    {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => problem::not_found(),
        Err(refusal) => *refusal,
    }
}

/// `DELETE /api/v1/admin/devices/{id}`: `204`, `404` for no such browser, `409 current_device`
/// for the caller's own, which signs out through `/api/v1/logout`.
pub(super) async fn disconnect(
    State(state): State<HostState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
) -> Response {
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    match as_owner(&state, &headers, move |store, secret, now| {
        store.disconnect(secret, &id, now)
    })
    .await
    {
        Ok(Disconnected::Done) => {
            state.revocations.send_replace(());
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(Disconnected::Current) => {
            problem::problem(StatusCode::CONFLICT, "current_device", vec![])
        }
        Ok(Disconnected::Unknown) => problem::not_found(),
        Err(refusal) => *refusal,
    }
}

/// `POST /api/v1/admin/devices/disconnect-others`: `200` with what was removed. Every pending
/// link goes too, or a browser just disconnected could come back with one.
pub(super) async fn disconnect_others(
    State(state): State<HostState>,
    headers: HeaderMap,
) -> Response {
    match as_owner(&state, &headers, |store, secret, now| {
        store.disconnect_others(secret, now)
    })
    .await
    {
        Ok((disconnected, links_cancelled)) => {
            state.revocations.send_replace(());
            Json(DevicesDisconnected {
                disconnected,
                links_cancelled,
            })
            .into_response()
        }
        Err(refusal) => *refusal,
    }
}

/// `response`, a stream, ended once the session that asked for it is revoked or expires: its
/// credential was checked only when it opened. The bearer's has no session to lose.
pub(super) fn until_revoked(
    state: &HostState,
    caller: Caller,
    headers: &HeaderMap,
    response: Response,
) -> Response {
    let Caller::Cookie { .. } = caller else {
        return response;
    };
    let Some(secret) = auth::session_cookie(headers).map(str::to_owned) else {
        return problem::unauthenticated();
    };
    let mut revocations = state.revocations.subscribe();
    let path = state.browser_db.clone();
    let revoked = async move {
        loop {
            // First at once: the session may have gone while the stream was being opened.
            let secret = secret.clone();
            let valid = browser::browser_operation(path.clone(), move |store| {
                store.session_valid(&secret, now_ms())
            })
            .await;
            // A session that cannot be checked is not trusted: the browser opens the stream again.
            if !matches!(valid, Ok(true)) {
                return;
            }
            // The sender is gone only with the host.
            tokio::select! {
                _ = revocations.changed() => {}
                () = tokio::time::sleep(STREAM_CHECK) => {}
            }
        }
    };
    let (parts, body) = response.into_parts();
    let body = body.into_data_stream().take_until(Box::pin(revoked));
    Response::from_parts(parts, Body::from_stream(body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn name(agent: &str) -> Option<String> {
        let mut headers = HeaderMap::new();
        headers.insert(header::USER_AGENT, HeaderValue::from_str(agent).unwrap());
        browser_name(&headers)
    }

    // Given the descriptions common browsers send, each naming several others
    // When they are read
    // Then the name is the browser's own and its system's
    #[test]
    fn common_browsers_are_named_after_themselves() {
        for (agent, expected) in [
            (
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36 Edg/140.0.0.0",
                "Edge sur Windows",
            ),
            (
                "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1",
                "Safari sur iPhone",
            ),
            (
                "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) CriOS/140.0 Mobile/15E148 Safari/604.1",
                "Chrome sur iPhone",
            ),
            (
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Safari/605.1.15",
                "Safari sur Mac",
            ),
            (
                "Mozilla/5.0 (Android 15; Mobile; rv:140.0) Gecko/140.0 Firefox/140.0",
                "Firefox sur Android",
            ),
            ("Something (Linux)", "Navigateur sur Linux"),
            ("Firefox/1", "Firefox"),
        ] {
            assert_eq!(name(agent).as_deref(), Some(expected));
        }
        assert_eq!(name("curl/8.0"), None);
        assert_eq!(browser_name(&HeaderMap::new()), None);
    }
}
