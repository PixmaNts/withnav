//! The host's health, and a browser's session: opening it with a pairing code, reading it, ending
//! it.

use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use bosco_core::api::web::{PairExchange, Session};
use bosco_core::time::instant;

use super::no_authentication::no_session;
use super::problem::{self, Refusal};
use super::request::{Object, off_runtime};
use super::{Caller, HostState, browser, foreign_origin};
use crate::auth;
use crate::health::now_ms;
use crate::pairing::SESSION_TTL;
use crate::public_access::Client;

pub(super) async fn health() -> impl IntoResponse {
    Json(serde_json::json!({"status": "ok"}))
}

pub(super) async fn health_detail(
    State(state): State<HostState>,
) -> Result<impl IntoResponse, Refusal> {
    let engine = state.engine.clone();
    let (Some(config_dir), Some(data_dir)) = (state.config_dir.clone(), state.data_dir.clone())
    else {
        return Err(problem::internal().into());
    };
    let health_now = engine.current_time_ms();
    // What this host does, whatever the file says since it started.
    let authentication = crate::health::authentication(state.open_as.is_some());
    let detail = off_runtime(move || crate::health::HealthDetail {
        authentication,
        ..crate::health::detail(engine.database_path(), &config_dir, &data_dir, health_now)
    })
    .await?;
    Ok(Json(detail))
}

pub(super) async fn exchange(
    State(state): State<HostState>,
    Extension(client): Extension<Client>,
    headers: HeaderMap,
    Object(PairExchange { code }): Object<PairExchange>,
) -> Result<Response, Refusal> {
    if foreign_origin(&headers, &state.origins) {
        return Err(problem::origin(&headers).into());
    }
    if state.open_as.is_some() {
        return Err(no_session().into());
    }
    let newcomer = super::devices::newcomer(&headers, client.address);
    let revocations = state.revocations.clone();
    let paired = browser::browser_operation(state.browser_db.clone(), move |store| {
        let paired = store.exchange_for(&code, &newcomer, now_ms())?;
        // A new browser may have taken the place of the oldest one.
        revocations.send_replace(());
        Ok(paired)
    })
    .await?;
    let Some((secret, _)) = paired else {
        return Err(problem::unauthenticated().into());
    };
    let secure = state.secure_cookies || client.https;
    Ok(cookie(&secret, SESSION_TTL / 1000, secure))
}

/// `204` setting the session cookie; an empty secret with age 0 clears it.
pub(super) fn cookie(secret: &str, max_age: i64, secure: bool) -> Response {
    let mut response = StatusCode::NO_CONTENT.into_response();
    let mut value = HeaderValue::from_str(&format!(
        "{}={secret}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age}{}",
        auth::SESSION_COOKIE,
        if secure { "; Secure" } else { "" },
    ))
    .expect("a session secret is hex");
    value.set_sensitive(true);
    response.headers_mut().insert(header::SET_COOKIE, value);
    response
}

pub(super) async fn session(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
) -> impl IntoResponse {
    let zone = || state.engine.owner_zone().0.to_owned();
    Json(match caller {
        Caller::Bearer => Session::Bearer,
        Caller::Anyone => Session::NoAuthentication { timezone: zone() },
        Caller::Cookie { expires_at } => Session::Cookie {
            expires_at: instant::text_or_empty(expires_at),
            timezone: zone(),
        },
    })
}

pub(super) async fn logout(
    State(state): State<HostState>,
    Extension(client): Extension<Client>,
    headers: HeaderMap,
) -> Result<Response, Refusal> {
    if state.open_as.is_some() {
        return Err(no_session().into());
    }
    let Some(secret) = auth::session_cookie(&headers).map(str::to_owned) else {
        return Err(problem::unauthenticated().into());
    };
    let revocations = state.revocations.clone();
    browser::browser_operation(state.browser_db.clone(), move |store| {
        store.revoke(&secret)?;
        revocations.send_replace(());
        Ok(())
    })
    .await?;
    Ok(cookie("", 0, state.secure_cookies || client.https))
}
