//! RFC 9457 problem responses with the web API's stable codes.

use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bosco_core::api::web::{Diagnostic, PROBLEM_CONTENT_TYPE, Problem};
use bosco_engine::EngineError;

/// Why a route stops short of its work, handed back with `?` or `return Err`; its `Ok` is what
/// the work came to. An engine's refusal and a failed task become one by `?` alone. Boxed, since
/// a response is large.
#[derive(Debug)]
pub struct Refusal(Box<Response>);

impl From<Response> for Refusal {
    fn from(response: Response) -> Self {
        Self(Box::new(response))
    }
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        *self.0
    }
}

/// `422 invalid` with the engine's diagnostics, else `500 internal`, the error logged with the
/// place that asked.
impl From<EngineError> for Refusal {
    #[track_caller]
    fn from(error: EngineError) -> Self {
        let at = std::panic::Location::caller();
        engine_failure(error, &format!("an engine operation failed at {at}")).into()
    }
}

impl From<tokio::task::JoinError> for Refusal {
    #[track_caller]
    fn from(error: tokio::task::JoinError) -> Self {
        let at = std::panic::Location::caller();
        tracing::error!(%error, %at, "a request's work stopped");
        internal().into()
    }
}

impl From<super::browser::BrowserError> for Refusal {
    fn from(_: super::browser::BrowserError) -> Self {
        internal().into()
    }
}

/// `500 internal` for a failure the caller can do nothing about, logged under `what`.
pub(super) fn failed<E: std::fmt::Display>(what: &'static str) -> impl FnOnce(E) -> Refusal {
    move |error| {
        tracing::error!(%error, "{what}");
        internal().into()
    }
}

/// A problem response: `application/problem+json`, never cached.
pub(crate) fn problem(status: StatusCode, code: &str, errors: Vec<Diagnostic>) -> Response {
    respond(Problem {
        status: status.as_u16(),
        title: status.canonical_reason().unwrap_or("Error").to_owned(),
        code: code.to_owned(),
        errors,
        question: None,
    })
}

/// A refusal of one diagnostic, whose code is the problem's.
pub(crate) fn issue(status: StatusCode, code: &str, message: impl Into<String>) -> Response {
    let diagnostic = Diagnostic {
        code: code.into(),
        path: String::new(),
        step_id: None,
        message: message.into(),
    };
    problem(status, code, vec![diagnostic])
}

fn respond(body: Problem) -> Response {
    let status = StatusCode::from_u16(body.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut response = (
        status,
        serde_json::to_vec(&body).expect("a problem serializes"),
    )
        .into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(PROBLEM_CONTENT_TYPE),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

pub(crate) fn not_found() -> Response {
    problem(StatusCode::NOT_FOUND, "not_found", vec![])
}

pub(crate) fn unauthenticated() -> Response {
    problem(StatusCode::UNAUTHORIZED, "unauthenticated", vec![])
}

/// `409` with `code` alone.
pub(crate) fn conflict(code: &str) -> Response {
    problem(StatusCode::CONFLICT, code, vec![])
}

pub(crate) fn forbidden(code: &str) -> Response {
    problem(StatusCode::FORBIDDEN, code, vec![])
}

/// `403 origin`: the page is open at an address the host does not accept. The usual cause is a
/// setting, so the refusal names it, with what the browser sent.
pub(crate) fn origin(headers: &HeaderMap) -> Response {
    let received = match headers.get(header::ORIGIN).map(HeaderValue::to_str) {
        Some(Ok(origin)) => format!("{:?}", origin.chars().take(256).collect::<String>()),
        Some(Err(_)) => "an unreadable Origin".to_owned(),
        None => "no Origin".to_owned(),
    };
    issue(
        StatusCode::FORBIDDEN,
        "origin",
        format!(
            "received {received}, which is not the address this host accepts changes from: \
                 set public_access.public_origin in config/bosco.json, or start serve with \
                 --public-origin"
        ),
    )
}

pub(crate) fn malformed() -> Response {
    problem(StatusCode::BAD_REQUEST, "malformed", vec![])
}

pub(crate) fn internal() -> Response {
    problem(StatusCode::INTERNAL_SERVER_ERROR, "internal", vec![])
}

/// What a failed engine operation answers: `422 invalid` with the engine's diagnostics, else
/// `500 internal`, the error logged under `what`.
pub(crate) fn engine_failure(error: EngineError, what: &str) -> Response {
    match error {
        EngineError::Invalid(errors) => {
            problem(StatusCode::UNPROCESSABLE_ENTITY, "invalid", errors)
        }
        error => {
            tracing::error!(%error, "{what}");
            internal()
        }
    }
}

/// `503 unavailable`: the store did not answer; the client may ask again.
pub(crate) fn unavailable() -> Response {
    problem(StatusCode::SERVICE_UNAVAILABLE, "unavailable", vec![])
}

/// `503 conversations_unavailable`: this host serves no persona.
pub(crate) fn conversations_unavailable() -> Response {
    problem(
        StatusCode::SERVICE_UNAVAILABLE,
        "conversations_unavailable",
        vec![],
    )
}

/// `409 settings_changed`: what the write names moved since it was read; `message` says what.
pub(crate) fn settings_changed(message: impl Into<String>) -> Response {
    issue(StatusCode::CONFLICT, "settings_changed", message)
}

pub(crate) fn rate_limited(retry_after_secs: u64) -> Response {
    let mut response = problem(StatusCode::TOO_MANY_REQUESTS, "rate_limited", vec![]);
    response
        .headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from(retry_after_secs));
    response
}
