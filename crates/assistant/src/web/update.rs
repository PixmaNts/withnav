//! Administration › Mises à jour: `GET /api/v1/admin/update` (the channel and the release
//! offered), `POST /api/v1/admin/update/install` (start the detached helper) and
//! `GET /api/v1/admin/update/status` (its progress). Owner routes: the cookie, and for the install
//! the CSRF header and the origin, like every administration write.

use assistant_api::web::Diagnostic;
use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::extract::{RawQuery, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use super::{HostState, problem};
use crate::update::check::InstallRefusal;

/// `{"version": "0.2.0"}` and nothing larger.
const MAX_INSTALL_BODY_BYTES: usize = 1024;

/// The channel, the release offered and whether it is newer; `?refresh=1` asks the releases API
/// again instead of the six-hour cache.
pub(super) async fn view(State(state): State<HostState>, RawQuery(query): RawQuery) -> Response {
    let refresh = query
        .as_deref()
        .is_some_and(|query| query.split('&').any(|pair| pair == "refresh=1"));
    Json(state.updates.view(refresh).await).into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InstallRequest {
    version: String,
}

/// Starts installing the release offered: `202` with the first status, or a refusal naming why.
pub(super) async fn install(
    State(state): State<HostState>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let Ok(body) = body else {
        return problem::malformed();
    };
    if body.len() > MAX_INSTALL_BODY_BYTES || !super::pause::json_object(&body) {
        return problem::malformed();
    }
    let Ok(request) = serde_json::from_slice::<InstallRequest>(&body) else {
        return problem::malformed();
    };
    let refusal = |status: StatusCode, code: &str, message: String| {
        problem::problem(
            status,
            code,
            vec![Diagnostic {
                code: code.to_owned(),
                path: String::new(),
                step_id: None,
                message,
            }],
        )
    };
    match state.updates.install(&request.version).await {
        Ok(status) => (StatusCode::ACCEPTED, Json(status)).into_response(),
        Err(InstallRefusal::Unavailable) => refusal(
            StatusCode::CONFLICT,
            "update_unavailable",
            "updates are disabled on this host; GET /api/v1/admin/update says why".to_owned(),
        ),
        Err(InstallRefusal::NotOffered) => refusal(
            StatusCode::CONFLICT,
            "update_not_offered",
            format!(
                "{} is not the release offered to this host",
                request.version
            ),
        ),
        Err(InstallRefusal::Running) => refusal(
            StatusCode::CONFLICT,
            "update_running",
            "an update is already running".to_owned(),
        ),
        Err(InstallRefusal::Launch(error)) => refusal(
            StatusCode::SERVICE_UNAVAILABLE,
            "update_launch_failed",
            error,
        ),
        Err(InstallRefusal::Status(error)) => {
            tracing::error!(%error, "writing the update status failed");
            problem::internal()
        }
    }
}

/// The current update's progress, `{"step": "idle"}` when none was started.
pub(super) async fn status(State(state): State<HostState>) -> Response {
    Json(state.updates.status()).into_response()
}
