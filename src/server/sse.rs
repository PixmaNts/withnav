//! `GET /v1/sessions/:id/events`: the session's sequenced events as SSE, `id:` = event `seq`,
//! resumed with `Last-Event-ID`. The framing (replay, live, resync, keep-alive) is the shared
//! one of [`withnav_session_http::sse`]; this handler only resolves the session and maps errors.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use ulid::Ulid;
use withnav_session_http::sse::{parse_last_event_id, sse_from_subscription};

use crate::error::ServerError;
use crate::server::routes::error_response;
use crate::server::session::AppState;

/// `GET /v1/sessions/:id/events`: subscribe to the session's event stream.
pub async fn get_events(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let session_id: Ulid = match id.parse() {
        Ok(parsed) => parsed,
        Err(_) => return error_response(ServerError::SessionNotFound(id)),
    };
    let cursor = parse_last_event_id(&headers);

    match state.subscribe(session_id, cursor).await {
        Ok(subscription) => sse_from_subscription(subscription).into_response(),
        Err(err) => error_response(err),
    }
}
