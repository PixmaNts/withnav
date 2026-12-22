//! Signing in without a link, and the owner's page that turns it on. One way exists besides the
//! pairing link: the owner's e-mail and password, off until a connected browser sets them.
//!
//! - `GET /api/v1/sign-in` tells anybody which ways are open. Another way adds its
//!   [`SignInWay`] there, its [`Opening`](crate::pairing::Opening), and a field to the state of
//!   `GET /api/v1/admin/sign-in`.
//! - Every check of the password goes through the [`PasswordGate`], signing in or not.

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

use assistant_api::admin::{
    AdminPassword, AdminSignIn, DevicesDisconnected, PasswordOff, PasswordSet,
};
use assistant_api::web::{Diagnostic, PasswordSignIn, SignInWay, SignInWays};
use axum::Json;
use axum::body::Bytes;
use axum::extract::{FromRequest, Request, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use serde::de::DeserializeOwned;
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;
use tokio::time::Instant;
use zeroize::Zeroizing;

use super::devices::{as_owner, browser_name};
use super::handlers::{cookie, now_ms};
use super::limit::Slowdown;
use super::no_authentication::no_session;
use super::{HostState, browser, client, foreign_origin, problem};
use crate::pairing::{Access, Account, AccountSet, SESSION_TTL};
use crate::password;

/// Room for a password of the longest size with every byte escaped in JSON, twice.
pub(super) const MAX_BODY: usize = 16 * 1024;
/// The longest address SMTP can carry.
const MAX_EMAIL: usize = 254;
/// Hashes running or waiting. Beyond it a try is refused at once: each one that runs takes 19 MiB,
/// and one that waits would only be answered after its browser gave up.
const PLACES: usize = 8;

/// What every check of a password goes through: failures slow down the next tries of an address,
/// and one hash runs at a time behind a short queue, so that no crowd of requests can take the
/// machine's memory. Nothing here locks the account.
pub(super) struct PasswordGate {
    slowdown: Slowdown,
    places: Arc<Semaphore>,
    turn: Arc<Semaphore>,
}

impl Default for PasswordGate {
    fn default() -> Self {
        Self {
            slowdown: Slowdown::default(),
            places: Arc::new(Semaphore::new(PLACES)),
            turn: Arc::new(Semaphore::new(1)),
        }
    }
}

impl PasswordGate {
    /// Runs `hashing` on a blocking thread when its turn comes; `503 busy` when the queue is full.
    async fn hash<T: Send + 'static>(
        &self,
        hashing: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
    ) -> Result<T, Box<Response>> {
        let Ok(place) = self.places.clone().try_acquire_owned() else {
            let mut busy = problem::problem(StatusCode::SERVICE_UNAVAILABLE, "busy", vec![]);
            busy.headers_mut()
                .insert(header::RETRY_AFTER, header::HeaderValue::from_static("5"));
            return Err(Box::new(busy));
        };
        let turn = self.turn.clone().acquire_owned().await;
        // Both are held by the hash, not by the request: a caller that hangs up frees neither.
        let done = tokio::task::spawn_blocking(move || {
            let _held = (place, turn);
            hashing()
        })
        .await;
        match done {
            Ok(Ok(value)) => Ok(value),
            _ => {
                tracing::error!("hashing the owner's password failed");
                Err(Box::new(problem::internal()))
            }
        }
    }

    /// Whether `password` is the one of `account`, tried from `client`, after the wait its earlier
    /// failures cost.
    async fn check(
        &self,
        client: Option<IpAddr>,
        account: &Account,
        password: String,
    ) -> Result<bool, Box<Response>> {
        match self.slowdown.reserve(client, Instant::now()) {
            Ok(start) => tokio::time::sleep_until(start).await,
            Err(retry_after) => return Err(Box::new(problem::rate_limited(retry_after))),
        }
        let (password, hash) = (Zeroizing::new(password), account.hash.clone());
        self.hash(move || password::verify(&password, &hash)).await
    }
}

/// Whether a password may travel to every one of `origins`, the addresses this host takes a
/// browser's changes from.
fn password_allowed(origins: &[String]) -> bool {
    origins.iter().all(|origin| private_transport(origin))
}

/// HTTPS, or plain HTTP to an address that stays on the machine or on a private network, Tailscale
/// included. A name other than `localhost` may lead anywhere, so it does not count as private.
fn private_transport(origin: &str) -> bool {
    if origin.starts_with("https://") {
        return true;
    }
    origin
        .parse::<Uri>()
        .is_ok_and(|uri| uri.host().is_some_and(private_host))
}

/// Whether `host` is this machine or an address of a private network, Tailscale included.
pub(super) fn private_host(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let private_v4 = |ip: Ipv4Addr| {
        let [a, b, ..] = ip.octets();
        // 100.64.0.0/10 is where Tailscale numbers its machines; no public host has one.
        ip.is_loopback() || ip.is_private() || ip.is_link_local() || (a == 100 && b & 0xc0 == 64)
    };
    match host.trim_matches(['[', ']']).parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => private_v4(ip),
        Ok(IpAddr::V6(ip)) => match ip.to_ipv4_mapped() {
            Some(ip) => private_v4(ip),
            None => ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local(),
        },
        Err(_) => false,
    }
}

/// An e-mail as it is compared: case and surrounding spaces do not count.
fn comparable(email: &str) -> String {
    email.trim().to_lowercase()
}

/// An address someone could have: this only catches a slip of the keyboard, nothing is sent to it.
fn plausible(email: &str) -> bool {
    email.len() <= MAX_EMAIL
        && !email.contains(|c: char| c.is_whitespace() || c.is_control())
        && email
            .rsplit_once('@')
            .is_some_and(|(name, domain)| !name.is_empty() && !domain.is_empty())
}

async fn read_body<T: DeserializeOwned>(request: Request) -> Result<T, Box<Response>> {
    let malformed = || Box::new(problem::malformed());
    let body = Bytes::from_request(request, &())
        .await
        .map_err(|_| malformed())?;
    serde_json::from_slice(&body).map_err(|_| malformed())
}

/// The account a browser may sign in with here and now.
async fn open_account(state: &HostState) -> Result<Option<Account>, Box<Response>> {
    if state.open_as.is_some() || !password_allowed(&state.origins) {
        return Ok(None);
    }
    browser::browser_operation(state.browser_db.clone(), |store| store.account())
        .await
        .map_err(|_| Box::new(problem::internal()))
}

/// `GET /api/v1/sign-in`: `{ways: [{kind}]}`, none while authentication is off.
pub(super) async fn ways(State(state): State<HostState>) -> Response {
    match open_account(&state).await {
        Ok(account) => {
            let mut ways = Vec::new();
            if state.open_as.is_none() {
                ways.push(SignInWay::Link);
            }
            ways.extend(account.map(|_| SignInWay::Password));
            Json(SignInWays { ways }).into_response()
        }
        Err(refusal) => *refusal,
    }
}

/// `POST /api/v1/sign-in/password`: `204` with the session cookie, `401 unauthenticated` for a
/// wrong e-mail or a wrong password, `429` or `503` with a delay to respect. `404`, as for a path
/// that does not exist, while the password is off.
pub(super) async fn with_password(State(state): State<HostState>, request: Request) -> Response {
    match sign_in(&state, request).await {
        Ok(response) => response,
        Err(refusal) => *refusal,
    }
}

async fn sign_in(state: &HostState, request: Request) -> Result<Response, Box<Response>> {
    let Some(account) = open_account(state).await? else {
        return Err(Box::new(problem::not_found()));
    };
    if foreign_origin(request.headers(), &state.origins) {
        return Err(Box::new(problem::forbidden("origin")));
    }
    let client = client(&request);
    let name = browser_name(request.headers());
    let PasswordSignIn { email, password } = read_body(request).await?;
    // The hash is computed whatever the e-mail, so that a wrong one takes as long.
    let password = state.passwords.check(client, &account, password).await?;
    let email: bool = comparable(&email)
        .as_bytes()
        .ct_eq(comparable(&account.email).as_bytes())
        .into();
    if !(email & password) {
        return Err(Box::new(problem::unauthenticated()));
    }
    let revocations = state.revocations.clone();
    let opened = browser::browser_operation(state.browser_db.clone(), move |store| {
        let opened = store.open_with_password(&account, name.as_deref(), now_ms())?;
        // A new browser may have taken the place of the oldest one.
        revocations.send_replace(());
        Ok(opened)
    })
    .await;
    match opened {
        Ok(Some(secret)) => {
            state.passwords.slowdown.forget(client);
            Ok(cookie(&secret, SESSION_TTL / 1000, state.secure_cookies))
        }
        Ok(None) => Err(Box::new(problem::unauthenticated())),
        Err(_) => Err(Box::new(problem::internal())),
    }
}

/// `GET /api/v1/admin/sign-in`: what the owner turned on, without the e-mail.
pub(super) async fn state(State(state): State<HostState>, headers: HeaderMap) -> Response {
    match as_owner(&state, &headers, |store, secret, now| {
        store.account_access(secret, now)
    })
    .await
    {
        Ok(access) => Json(AdminSignIn {
            password: AdminPassword {
                on: access.account.is_some(),
                allowed_here: password_allowed(&state.origins),
                current_password_needed: current_needed(&access),
            },
        })
        .into_response(),
        Err(refusal) => *refusal,
    }
}

fn current_needed(access: &Access) -> bool {
    access.account.is_some() && !access.from_terminal
}

fn invalid(errors: Vec<Diagnostic>) -> Box<Response> {
    Box::new(problem::problem(
        StatusCode::UNPROCESSABLE_ENTITY,
        "invalid",
        errors,
    ))
}

fn field(path: &str, code: &str, message: &str) -> Diagnostic {
    Diagnostic {
        code: code.to_owned(),
        path: path.to_owned(),
        step_id: None,
        message: message.to_owned(),
    }
}

/// Refuses the change unless this browser needs no current password or gave the right one.
async fn check_current(
    state: &HostState,
    client: Option<IpAddr>,
    access: &Access,
    current: Option<String>,
) -> Result<(), Box<Response>> {
    let (Some(account), true) = (&access.account, current_needed(access)) else {
        return Ok(());
    };
    let Some(current) = current else {
        return Err(invalid(vec![field(
            "/current_password",
            "required",
            "the current password is needed",
        )]));
    };
    if !state.passwords.check(client, account, current).await? {
        return Err(Box::new(problem::forbidden("wrong_current_password")));
    }
    state.passwords.slowdown.forget(client);
    Ok(())
}

/// `PUT /api/v1/admin/sign-in/password`: turns the password on, or changes it and disconnects the
/// other browsers. `200` with what was removed; `409 plain_http` where a password would travel in
/// clear, `409 account_changed` when another browser changed it meanwhile.
pub(super) async fn set_password(State(state): State<HostState>, request: Request) -> Response {
    match set(&state, request).await {
        Ok(response) => response,
        Err(refusal) => *refusal,
    }
}

async fn set(state: &HostState, request: Request) -> Result<Response, Box<Response>> {
    if state.open_as.is_some() {
        return Err(Box::new(no_session()));
    }
    let (headers, client) = (request.headers().clone(), client(&request));
    if !password_allowed(&state.origins) {
        return Err(plain_http());
    }
    let body: PasswordSet = read_body(request).await?;
    let access = as_owner(state, &headers, |store, secret, now| {
        store.account_access(secret, now)
    })
    .await?;
    let next = Zeroizing::new(body.password);
    let mut errors = Vec::new();
    let email = body
        .email
        .map(|email| email.trim().to_owned())
        .or_else(|| access.account.as_ref().map(|known| known.email.clone()))
        .filter(|email| plausible(email));
    if email.is_none() {
        errors.push(field("/email", "email", "an e-mail address is needed"));
    }
    if next.chars().count() < password::MIN_CHARS {
        errors.push(field(
            "/password",
            "too_short",
            "a password has at least 12 characters",
        ));
    } else if next.len() > password::MAX_BYTES {
        errors.push(field(
            "/password",
            "too_long",
            "a password has at most 1,024 bytes",
        ));
    }
    let Some(email) = email.filter(|_| errors.is_empty()) else {
        return Err(invalid(errors));
    };
    check_current(state, client, &access, body.current_password).await?;
    let hash = state.passwords.hash(move || password::hash(&next)).await?;
    let revocations = state.revocations.clone();
    let set = as_owner(state, &headers, move |store, secret, now| {
        let next = Account { email, hash };
        let set = store.set_account(secret, access.account.as_ref(), &next, now)?;
        revocations.send_replace(());
        Ok(set)
    })
    .await?;
    match set {
        AccountSet::Done { sessions, codes } => Ok(Json(DevicesDisconnected {
            disconnected: sessions,
            links_cancelled: codes,
        })
        .into_response()),
        AccountSet::Changed => Err(account_changed()),
    }
}

/// A password would travel in clear.
fn plain_http() -> Box<Response> {
    Box::new(problem::problem(StatusCode::CONFLICT, "plain_http", vec![]))
}

fn account_changed() -> Box<Response> {
    Box::new(problem::problem(
        StatusCode::CONFLICT,
        "account_changed",
        vec![],
    ))
}

/// `POST /api/v1/admin/sign-in/password/off`: erases the account. `204`; `404` when it is off
/// already. The current password is asked for as for a change: otherwise turning it off and on
/// again would change it without. `409 plain_http` where asking for it would send it in clear.
pub(super) async fn password_off(State(state): State<HostState>, request: Request) -> Response {
    match turn_off(&state, request).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(refusal) => *refusal,
    }
}

async fn turn_off(state: &HostState, request: Request) -> Result<(), Box<Response>> {
    let (headers, client) = (request.headers().clone(), client(&request));
    let PasswordOff { current_password } = read_body(request).await?;
    let access = as_owner(state, &headers, |store, secret, now| {
        store.account_access(secret, now)
    })
    .await?;
    if current_needed(&access) && !password_allowed(&state.origins) {
        return Err(plain_http());
    }
    check_current(state, client, &access, current_password).await?;
    let Some(account) = access.account else {
        return Err(Box::new(problem::not_found()));
    };
    let removed = as_owner(state, &headers, move |store, secret, now| {
        store.remove_account(secret, &account, now)
    })
    .await?;
    if removed {
        Ok(())
    } else {
        Err(account_changed())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Given every place taken by a hash running or waiting
    // When one more is asked for, then once the callers are gone but not their hashes
    // Then it is refused at once with a delay, until the hashes end
    #[tokio::test]
    async fn a_hash_is_refused_at_once_when_the_queue_is_full() {
        let gate = Arc::new(PasswordGate::default());
        let (release, held) = std::sync::mpsc::channel::<()>();
        let first = tokio::spawn({
            let gate = gate.clone();
            async move { gate.hash(move || Ok(held.recv()?)).await.is_ok() }
        });
        let waiting: Vec<_> = (1..PLACES)
            .map(|_| {
                let gate = gate.clone();
                tokio::spawn(async move { gate.hash(|| Ok(())).await.is_ok() })
            })
            .collect();
        while gate.places.available_permits() > 0 {
            tokio::task::yield_now().await;
        }
        let refused = gate.hash(|| Ok(())).await.unwrap_err();
        assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(refused.headers()[header::RETRY_AFTER], "5");
        assert_eq!(gate.turn.available_permits(), 0);
        for waiting in waiting {
            waiting.abort();
        }
        first.abort();
        let _ = first.await;
        assert_eq!(gate.turn.available_permits(), 0);
        release.send(()).unwrap();
        gate.hash(|| Ok(())).await.unwrap();
    }
}
