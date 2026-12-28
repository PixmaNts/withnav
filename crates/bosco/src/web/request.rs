//! What a route reads from a request before it does its work: the path's parameters, the query,
//! `If-Match` and a JSON body, each an extractor that refuses by itself. A refused body says
//! nothing more, as a parser's error may quote a secret; [`object_told_why`] is for the one that
//! carries none.

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection};
use axum::extract::{FromRequest, FromRequestParts, Path, Query, Request};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bosco_engine::{Engine, EngineError};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::Caller;
use super::problem::{self, Refusal};

/// The path's parameters; an unreadable path is `404 not_found`.
pub(super) struct PathOf<T = String>(pub(super) T);

impl<S: Send + Sync, T: DeserializeOwned + Send> FromRequestParts<S> for PathOf<T> {
    type Rejection = Refusal;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Refusal> {
        params(Path::from_request_parts(parts, state).await).map(Self)
    }
}

pub(super) fn params<T>(raw: Result<Path<T>, PathRejection>) -> Result<T, Refusal> {
    raw.map(|Path(params)| params)
        .map_err(|_| problem::not_found().into())
}

/// The query; one that does not fit `T` is `400 malformed`.
pub(super) struct QueryOf<T>(pub(super) T);

impl<S: Send + Sync, T: DeserializeOwned> FromRequestParts<S> for QueryOf<T> {
    type Rejection = Refusal;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Refusal> {
        match Query::from_request_parts(parts, state).await {
            Ok(Query(query)) => Ok(Self(query)),
            Err(_) => Err(problem::malformed().into()),
        }
    }
}

/// `?state=`: a list asks by default for what still matters, `all` for everything.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StateFilter {
    #[serde(default)]
    state: Option<String>,
}

impl StateFilter {
    /// Whether only those of state `narrow`, the default, are asked for.
    pub(super) fn only(&self, narrow: &str) -> Result<bool, Refusal> {
        match self.state.as_deref() {
            None => Ok(true),
            Some("all") => Ok(false),
            Some(word) if word == narrow => Ok(true),
            Some(_) => Err(problem::malformed().into()),
        }
    }
}

/// For a body with no limit of its own: only the router's applies.
pub(super) const NO_OWN_LIMIT: usize = usize::MAX;

/// The body as one JSON object of at most `MAX` bytes.
pub(super) struct Object<T, const MAX: usize = NO_OWN_LIMIT>(pub(super) T);

impl<S: Send + Sync, T: DeserializeOwned, const MAX: usize> FromRequest<S> for Object<T, MAX> {
    type Rejection = Refusal;

    async fn from_request(request: Request, state: &S) -> Result<Self, Refusal> {
        object(Bytes::from_request(request, state).await, MAX).map(Self)
    }
}

pub(super) fn object<T: DeserializeOwned>(
    body: Result<Bytes, BytesRejection>,
    limit: usize,
) -> Result<T, Refusal> {
    parsed(&object_bytes(body, limit)?)
}

/// As [`object`], an object that does not fit `T` being told what the parser found: only for a
/// body that carries no secret.
pub(super) fn object_told_why<T: DeserializeOwned>(
    body: Result<Bytes, BytesRejection>,
) -> Result<T, Refusal> {
    serde_json::from_slice(&object_bytes(body, NO_OWN_LIMIT)?).map_err(|error| {
        problem::issue(StatusCode::BAD_REQUEST, "malformed", error.to_string()).into()
    })
}

fn object_bytes(body: Result<Bytes, BytesRejection>, limit: usize) -> Result<Bytes, Refusal> {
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
pub(super) struct Empty;

impl<S: Send + Sync> FromRequest<S> for Empty {
    type Rejection = Refusal;

    async fn from_request(request: Request, state: &S) -> Result<Self, Refusal> {
        let body = within(Bytes::from_request(request, state).await, NO_OWN_LIMIT)?;
        if body.is_empty() || parsed::<serde_json::Map<_, _>>(&body)?.is_empty() {
            return Ok(Self);
        }
        Err(problem::malformed().into())
    }
}

fn within(body: Result<Bytes, BytesRejection>, limit: usize) -> Result<Bytes, Refusal> {
    match body {
        Ok(body) if body.len() <= limit => Ok(body),
        _ => Err(problem::malformed().into()),
    }
}

fn parsed<T: DeserializeOwned>(body: &[u8]) -> Result<T, Refusal> {
    serde_json::from_slice(body).map_err(|_| problem::malformed().into())
}

/// The revision `If-Match` names, or the refusal: `428` without it, `400` unreadable.
pub(super) struct IfMatch(pub(super) u64);

impl<S: Send + Sync> FromRequestParts<S> for IfMatch {
    type Rejection = Refusal;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Refusal> {
        if_match(&parts.headers).map(Self)
    }
}

fn if_match(headers: &HeaderMap) -> Result<u64, Refusal> {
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

/// The Owner class never admits the bearer; said again on the routes that carry the owner's words
/// or folders, so those are only ever reached behind that guard.
pub(super) struct ByOwner;

impl<S: Send + Sync> FromRequestParts<S> for ByOwner {
    type Rejection = Refusal;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Refusal> {
        match parts.extensions.get::<Caller>() {
            Some(Caller::Cookie { .. } | Caller::Anyone) => Ok(Self),
            _ => Err(problem::forbidden("owner_only").into()),
        }
    }
}

/// The form of a question's binding and of a webhook token: 64 lowercase hex digits.
pub(super) fn is_digest(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Runs `work` to its end even when the browser drops the request: half a deletion, or a claim
/// without its turn, would otherwise stay until the next start.
pub(super) async fn to_the_end<T: Send + 'static>(
    work: impl Future<Output = Result<T, Refusal>> + Send + 'static,
) -> Result<T, Refusal> {
    tokio::spawn(work).await?
}

/// Runs blocking `work`, such as a read of the store, off the async threads.
pub(super) async fn off_runtime<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, Refusal> {
    Ok(tokio::task::spawn_blocking(work).await?)
}

pub(super) async fn engine_read<T: Send + 'static>(
    engine: Engine,
    read: impl FnOnce(&Engine) -> Result<T, EngineError> + Send + 'static,
) -> Result<T, Refusal> {
    Ok(off_runtime(move || read(&engine)).await??)
}

/// A read of one resource: its body, or `404 not_found` when it does not exist.
pub(super) fn found<T>(value: Option<T>) -> Result<Json<T>, Refusal> {
    value.map(Json).ok_or_else(|| problem::not_found().into())
}

pub(super) fn json<T: Serialize>(result: Result<T, Refusal>) -> Response {
    match result {
        Ok(value) => Json(value).into_response(),
        Err(refused) => refused.into_response(),
    }
}
