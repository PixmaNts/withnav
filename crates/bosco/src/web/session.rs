//! The host's health, and a browser's session: opening it with a pairing code, reading it, ending
//! it.

use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use bosco_api::web::{PairExchange, Session};
use bosco_core::time::instant;

use super::no_authentication::no_session;
use super::request::{NO_OWN_LIMIT, object};
use super::{
    Caller, HostState, browser, foreign_origin,
    problem::{self, Refusal},
};
use crate::auth;
use crate::pairing::SESSION_TTL;
use crate::public_access::Client;

pub(crate) fn now_ms() -> i64 {
    instant::to_ms(time::OffsetDateTime::now_utc()).unwrap_or(i64::MAX)
}

pub(super) async fn health() -> Response {
    Json(serde_json::json!({"status": "ok"})).into_response()
}

pub(super) async fn health_detail(State(state): State<HostState>) -> Response {
    let engine = state.engine.clone();
    let (Some(config_dir), Some(data_dir)) = (state.config_dir.clone(), state.data_dir.clone())
    else {
        return problem::internal();
    };
    let health_now = engine.current_time_ms();
    // What this host does, whatever the file says since it started.
    let authentication = crate::health::authentication(state.open_as.is_some());
    match tokio::task::spawn_blocking(move || crate::health::HealthDetail {
        authentication,
        ..crate::health::detail(engine.database_path(), &config_dir, &data_dir, health_now)
    })
    .await
    {
        Ok(detail) => Json(detail).into_response(),
        Err(_) => problem::internal(),
    }
}

pub(super) async fn exchange(
    State(state): State<HostState>,
    Extension(client): Extension<Client>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    if foreign_origin(&headers, &state.origins) {
        return Err(problem::origin(&headers).into());
    }
    if state.open_as.is_some() {
        return Err(no_session().into());
    }
    // A body over the limit or cut short is malformed input, like bad JSON.
    let PairExchange { code } = object::<PairExchange>(body, NO_OWN_LIMIT)?;
    let newcomer = super::devices::newcomer(&headers, client.address);
    let revocations = state.revocations.clone();
    let outcome = browser::browser_operation(state.browser_db.clone(), move |store| {
        let paired = store.exchange_for(&code, &newcomer, now_ms())?;
        // A new browser may have taken the place of the oldest one.
        revocations.send_replace(());
        Ok(paired)
    })
    .await;
    Ok(match outcome {
        Ok(Some((secret, _))) => cookie(
            &secret,
            SESSION_TTL / 1000,
            state.secure_cookies || client.https,
        ),
        Ok(None) => problem::unauthenticated(),
        Err(_) => problem::internal(),
    })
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
) -> Response {
    Json(match caller {
        Caller::Bearer => Session::Bearer,
        Caller::Anyone => Session::NoAuthentication {
            timezone: state.engine.owner_zone().0.to_owned(),
        },
        Caller::Cookie { expires_at } => Session::Cookie {
            expires_at: instant::text_or_empty(expires_at),
            timezone: state.engine.owner_zone().0.to_owned(),
        },
    })
    .into_response()
}

pub(super) async fn logout(
    State(state): State<HostState>,
    Extension(client): Extension<Client>,
    headers: HeaderMap,
) -> Response {
    if state.open_as.is_some() {
        return no_session();
    }
    let Some(secret) = auth::session_cookie(&headers).map(str::to_owned) else {
        return problem::unauthenticated();
    };
    let revocations = state.revocations.clone();
    match browser::browser_operation(state.browser_db.clone(), move |store| {
        store.revoke(&secret)?;
        revocations.send_replace(());
        Ok(())
    })
    .await
    {
        Ok(()) => cookie("", 0, state.secure_cookies || client.https),
        Err(_) => problem::internal(),
    }
}
