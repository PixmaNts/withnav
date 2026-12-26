//! The paired browsers on the owner's page: `/api/v1/admin/devices`, all Owner routes. A paired
//! browser mints and cancels pairing links, lists the browsers, and disconnects one or all the
//! others. Also what a disconnection needs elsewhere: closing the event streams already open.

use assistant_core::time::instant;
use std::net::IpAddr;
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
use futures_util::{Stream, StreamExt, stream};
use tokio::sync::watch;
use tokio::time::Instant;

use super::handlers::now_ms;
use super::no_authentication::no_session;
use super::{Caller, HostState, browser, problem};
use crate::auth;
use crate::pairing::{Disconnected, Minted, Newcomer, PairingStore};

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
fn browser_name(headers: &HeaderMap) -> Option<String> {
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

/// What is kept of the browser behind `headers`, whose client address is `address`.
pub(super) fn newcomer(headers: &HeaderMap, address: Option<IpAddr>) -> Newcomer {
    Newcomer {
        name: browser_name(headers),
        address,
    }
}

fn seconds_left(expires_at: i64, now: i64) -> i64 {
    (expires_at - now).max(0) / 1000
}

/// Runs `operation` with the caller's session secret. `None` from it is a session revoked since
/// the credential check: `401`, as for any other request of that browser. While authentication is
/// off nobody has a session: `409 authentication_off`.
pub(super) async fn as_owner<T: Send + 'static>(
    state: &HostState,
    headers: &HeaderMap,
    operation: impl FnOnce(&mut PairingStore, &str, i64) -> anyhow::Result<Option<T>> + Send + 'static,
) -> Result<T, Box<Response>> {
    if state.open_as.is_some() {
        return Err(Box::new(no_session()));
    }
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
                    paired_at: instant::text_or_empty(device.paired_at),
                    last_used_at: device.last_used_at.map(instant::text_or_empty),
                    expires_at: instant::text_or_empty(device.expires_at),
                    current: device.current,
                    opened_with: device.opened_with.map(|way| way.as_str().to_owned()),
                    opened_from: device.opened_from,
                    last_from: device.last_from,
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

/// `POST /api/v1/admin/devices/links`: `201` with a new code, never given again, or `409
/// too_many_links` when codes printed by the command line hold every place. The page makes the
/// link, from the address the owner is browsing with.
pub(super) async fn mint(State(state): State<HostState>, headers: HeaderMap) -> Response {
    let minted = as_owner(&state, &headers, |store, secret, now| {
        Ok(store.mint_link(secret, now)?.map(|minted| match minted {
            Minted::Link(link) => Some(PairingLink {
                id: link.id,
                code: link.code,
                expires_in_seconds: seconds_left(link.expires_at, now),
            }),
            Minted::Full => None,
        }))
    })
    .await;
    match minted {
        Ok(Some(link)) => (StatusCode::CREATED, Json(link)).into_response(),
        Ok(None) => problem::problem(StatusCode::CONFLICT, "too_many_links", vec![]),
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
    let revocations = state.revocations.clone();
    match as_owner(&state, &headers, move |store, secret, now| {
        let done = store.disconnect(secret, &id, now)?;
        revocations.send_replace(());
        Ok(done)
    })
    .await
    {
        Ok(Disconnected::Done) => StatusCode::NO_CONTENT.into_response(),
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
    let revocations = state.revocations.clone();
    match as_owner(&state, &headers, move |store, secret, now| {
        let done = store.disconnect_others(secret, now)?;
        revocations.send_replace(());
        Ok(done)
    })
    .await
    {
        Ok((disconnected, links_cancelled)) => Json(DevicesDisconnected {
            disconnected,
            links_cancelled,
        })
        .into_response(),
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
    let path = state.browser_db.clone();
    let check = move || {
        let (path, secret) = (path.clone(), secret.clone());
        async move {
            let valid = browser::browser_operation(path, move |store| {
                store.session_valid(&secret, now_ms())
            })
            .await;
            // A session that cannot be checked is not trusted: the browser opens the stream again.
            matches!(valid, Ok(true))
        }
    };
    let (parts, body) = response.into_parts();
    let body = while_valid(
        body.into_data_stream(),
        state.revocations.subscribe(),
        check,
    );
    Response::from_parts(parts, Body::from_stream(body))
}

/// `inner` while `check` answers true: asked before anything is delivered, after each revocation
/// and every [`STREAM_CHECK`]. `inner` is not read while an answer is awaited, so its items wait
/// there: they follow a valid answer, and none follows a refusal.
fn while_valid<S, F>(
    inner: S,
    revocations: watch::Receiver<()>,
    check: impl Fn() -> F + Send + 'static,
) -> impl Stream<Item = S::Item> + Send
where
    S: Stream + Send + Unpin + 'static,
    F: Future<Output = bool> + Send,
{
    let state = (inner, revocations, check, None::<Instant>);
    stream::unfold(
        state,
        |(mut inner, mut revocations, check, mut due)| async move {
            loop {
                let Some(at) = due else {
                    // Seen before the check reads the store: a later revocation asks again.
                    revocations.borrow_and_update();
                    if !check().await {
                        return None;
                    }
                    due = Some(Instant::now() + STREAM_CHECK);
                    continue;
                };
                // In this order, so that an item ready together with a revocation waits.
                tokio::select! {
                    biased;
                    // The sender is gone only with the host.
                    Ok(()) = revocations.changed() => due = None,
                    () = tokio::time::sleep_until(at) => due = None,
                    item = inner.next() => {
                        return item.map(|item| (item, (inner, revocations, check, due)));
                    }
                }
            }
        },
    )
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

    /// A stream of `events` under [`while_valid`], whose checks are answered by hand.
    struct Guarded {
        events: futures_util::stream::BoxStream<'static, u32>,
        revoke: watch::Sender<()>,
        answers: tokio::sync::mpsc::UnboundedSender<bool>,
    }

    fn guarded(events: impl Stream<Item = u32> + Send + Unpin + 'static) -> Guarded {
        let (revoke, revocations) = watch::channel(());
        let (answers, asked) = tokio::sync::mpsc::unbounded_channel();
        let asked = std::sync::Arc::new(tokio::sync::Mutex::new(asked));
        let events = while_valid(events, revocations, move || {
            let asked = asked.clone();
            async move { asked.lock().await.recv().await.unwrap_or(false) }
        })
        .boxed();
        Guarded {
            events,
            revoke,
            answers,
        }
    }

    impl Guarded {
        /// What comes within a second of the paused clock, `None` for nothing.
        async fn next(&mut self) -> Option<Option<u32>> {
            tokio::time::timeout(Duration::from_secs(1), self.events.next())
                .await
                .ok()
        }
    }

    // Given a stream with events ready, whose first check has not answered
    // When it is read
    // Then nothing comes; a valid answer then gives every event in order, a refusal none
    #[tokio::test(start_paused = true)]
    async fn a_stream_delivers_nothing_before_its_first_check() {
        for valid in [true, false] {
            let mut stream = guarded(futures_util::stream::iter([1, 2, 3]));
            assert_eq!(stream.next().await, None);
            stream.answers.send(valid).unwrap();
            let rest: Vec<u32> = stream.events.collect().await;
            assert_eq!(rest, if valid { vec![1, 2, 3] } else { vec![] });
        }
    }

    // Given an open stream that was valid
    // When a revocation is announced, or its check is due again, while events are ready
    // Then they wait for the answer: all of them after a valid one, none after a refusal
    #[tokio::test(start_paused = true)]
    async fn a_stream_holds_its_events_while_it_is_checked_again() {
        for (announced, valid) in [(true, true), (true, false), (false, true), (false, false)] {
            let (send, mut events) = tokio::sync::mpsc::unbounded_channel();
            let mut stream = guarded(futures_util::stream::poll_fn(move |cx| {
                events.poll_recv(cx)
            }));
            stream.answers.send(true).unwrap();
            send.send(1).unwrap();
            assert_eq!(stream.next().await, Some(Some(1)));
            if announced {
                stream.revoke.send_replace(());
            } else {
                tokio::time::advance(STREAM_CHECK).await;
            }
            send.send(2).unwrap();
            send.send(3).unwrap();
            assert_eq!(stream.next().await, None, "{announced} {valid}");
            stream.answers.send(valid).unwrap();
            if valid {
                assert_eq!(stream.next().await, Some(Some(2)));
                assert_eq!(stream.next().await, Some(Some(3)));
            } else {
                assert_eq!(stream.next().await, Some(None));
            }
        }
    }
}
