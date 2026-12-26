//! What a route reads from a request before it does its work.
//!
//! A JSON body is read by [`object`], by [`object_or_array`] or, when the route takes none, by
//! [`empty_body`]; the two model replacement routes use axum's `Json`. Routes that pass raw bytes
//! on (a webhook event, an uploaded file) or want not even `{}` check their own. A refused body answers a bare `400 malformed`: a parser's error may quote a
//! secret the body carried.

use axum::body::Bytes;
use axum::extract::Path;
use axum::extract::rejection::{BytesRejection, PathRejection};
use axum::http::{HeaderMap, StatusCode, header};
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

/// For a route with no limit of its own.
pub(super) const ROUTER_LIMIT: usize = usize::MAX;

/// The body as one JSON object of at most `limit` bytes.
pub(super) fn object<T: DeserializeOwned>(body: Body, limit: usize) -> Result<T, Refusal> {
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
    parsed(&body)
}

/// As [`object`], but an array giving the fields of `T` in their order is taken too:
/// `["Buy milk"]` where `{"text":"Buy milk"}` is due. The page sends objects only; refusing the
/// array on the routes that call this would change what they answer.
pub(super) fn object_or_array<T: DeserializeOwned>(body: Body, limit: usize) -> Result<T, Refusal> {
    parsed(&within(body, limit)?)
}

/// [`object_or_array`], its refusal saying what the parser found: only for a body that carries no
/// secret.
pub(super) fn object_or_array_told_why<T: DeserializeOwned>(body: Body) -> Result<T, Refusal> {
    let body = within(body, ROUTER_LIMIT)?;
    serde_json::from_slice(&body).map_err(|error| {
        problem::issue(StatusCode::BAD_REQUEST, "malformed", error.to_string()).into()
    })
}

/// A body that must be empty: no bytes, or the empty JSON object `{}`. Anything else (a field,
/// an array, text) is refused.
pub(super) fn empty_body(body: Body) -> Result<(), Refusal> {
    let body = within(body, ROUTER_LIMIT)?;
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

/// A SHA-256 as the host writes it: 64 lowercase hex digits.
pub(super) fn is_digest(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}
