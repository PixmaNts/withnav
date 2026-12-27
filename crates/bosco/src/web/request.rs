//! What a route reads from a request before it does its work: the path's parameters, `If-Match`
//! and a JSON body. A refused body says nothing more, as a parser's error may quote a secret;
//! [`object_told_why`] is for the one that carries none.

use axum::Json;
use axum::body::Bytes;
use axum::extract::Path;
use axum::extract::rejection::{BytesRejection, PathRejection};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bosco_engine::{Engine, EngineError};
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::problem::{self, Refusal};

/// The path's parameters; an unreadable path is `404 not_found`.
pub(super) type Params<T> = Result<Path<T>, PathRejection>;

pub(super) fn params<T>(raw: Params<T>) -> Result<T, Refusal> {
    raw.map(|Path(params)| params)
        .map_err(|_| problem::not_found().into())
}

/// A body as axum hands it over: cut at the router's limit, or unreadable.
pub(super) type Body = Result<Bytes, BytesRejection>;

/// For a body with no limit of its own: only the router's applies.
pub(super) const NO_OWN_LIMIT: usize = usize::MAX;

/// The body as one JSON object of at most `limit` bytes.
pub(super) fn object<T: DeserializeOwned>(body: Body, limit: usize) -> Result<T, Refusal> {
    parsed(&object_bytes(body, limit)?)
}

/// As [`object`], an object that does not fit `T` being told what the parser found: only for a
/// body that carries no secret.
pub(super) fn object_told_why<T: DeserializeOwned>(body: Body) -> Result<T, Refusal> {
    serde_json::from_slice(&object_bytes(body, NO_OWN_LIMIT)?).map_err(|error| {
        problem::issue(StatusCode::BAD_REQUEST, "malformed", error.to_string()).into()
    })
}

fn object_bytes(body: Body, limit: usize) -> Result<Bytes, Refusal> {
    let body = within(body, limit)?;
    // A derived struct also deserializes from a positional array (`["<token>", "<ack>"]`); checked
    // on the bytes rather than through `serde_json::Value`, whose map keeps one of two duplicate
    // keys silently.
    let first = body
        .iter()
        .find(|b| !matches!(b, b' ' | b'\t' | b'\n' | b'\r'));
    if first != Some(&b'{') {
        return Err(problem::malformed().into());
    }
    Ok(body)
}

/// A body that must be empty: no bytes, or the empty JSON object `{}`. Anything else (a field,
/// an array, text) is refused.
pub(super) fn empty_body(body: Body) -> Result<(), Refusal> {
    let body = within(body, NO_OWN_LIMIT)?;
    if body.is_empty() {
        return Ok(());
    }
    match parsed::<serde_json::Map<String, serde_json::Value>>(&body)? {
        object if object.is_empty() => Ok(()),
        _ => Err(problem::malformed().into()),
    }
}

fn within(body: Body, limit: usize) -> Result<Bytes, Refusal> {
    match body {
        Ok(body) if body.len() <= limit => Ok(body),
        _ => Err(problem::malformed().into()),
    }
}

fn parsed<T: DeserializeOwned>(body: &[u8]) -> Result<T, Refusal> {
    serde_json::from_slice(body).map_err(|_| problem::malformed().into())
}

/// The revision `If-Match` names, or the refusal: `428` without it, `400` unreadable.
pub(super) fn if_match(headers: &HeaderMap) -> Result<u64, Refusal> {
    let Some(expected) = headers.get(header::IF_MATCH) else {
        return Err(problem::problem(
            StatusCode::PRECONDITION_REQUIRED,
            "precondition_required",
            vec![],
        )
        .into());
    };
    expected
        .to_str()
        .ok()
        .and_then(|tag| tag.strip_prefix('"')?.strip_suffix('"'))
        .filter(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|digits| digits.parse::<u64>().ok())
        .ok_or_else(|| problem::malformed().into())
}

/// The form of a question's binding and of a webhook token: 64 lowercase hex digits.
pub(super) fn is_digest(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub(super) async fn engine_read<T: Send + 'static>(
    engine: Engine,
    read: impl FnOnce(&Engine) -> Result<T, EngineError> + Send + 'static,
) -> Result<T, Refusal> {
    let failure = |response: Response| Err(response.into());
    match tokio::task::spawn_blocking(move || read(&engine)).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => failure(problem::engine_failure(error, "engine read failed")),
        Err(_) => failure(problem::internal()),
    }
}

pub(super) fn json<T: Serialize>(result: Result<T, Refusal>) -> Response {
    match result {
        Ok(value) => Json(value).into_response(),
        Err(refused) => refused.into_response(),
    }
}

/// A read of one resource: its body, or `404 not_found` when it does not exist.
pub(super) fn found<T: Serialize>(result: Result<Option<T>, Refusal>) -> Response {
    match result {
        Ok(Some(value)) => Json(value).into_response(),
        Ok(None) => problem::not_found(),
        Err(refused) => refused.into_response(),
    }
}
