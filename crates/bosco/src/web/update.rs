//! Administration › Mises à jour: `GET /api/v1/admin/update` (the channel and the release
//! offered), `POST /api/v1/admin/update/install` (start the detached helper) and
//! `GET /api/v1/admin/update/status` (its progress). Owner routes: the cookie, and for the install
//! the CSRF header and the origin, like every administration write.

use axum::Json;
use axum::extract::{RawQuery, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde::Deserialize;

use super::HostState;
use super::problem::{self, Refusal};
use super::request::Object;
use crate::update::check::InstallRefusal;

/// `{"version": "0.2.0"}` and nothing larger.
const MAX_INSTALL_BODY_BYTES: usize = 1024;

/// The channel, the release offered and whether it is newer; `?refresh=1` asks the releases API
/// again instead of the six-hour cache.
pub(super) async fn view(
    State(state): State<HostState>,
    RawQuery(query): RawQuery,
) -> impl IntoResponse {
    let refresh = query
        .as_deref()
        .is_some_and(|query| query.split('&').any(|pair| pair == "refresh=1"));
    Json(state.updates.view(refresh).await)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct InstallRequest {
    version: String,
}

/// Starts installing the release offered: `202` with the first status, or a refusal naming why.
pub(super) async fn install(
    State(state): State<HostState>,
    Object(request): Object<InstallRequest, MAX_INSTALL_BODY_BYTES>,
) -> Result<impl IntoResponse, Refusal> {
    let refused = |code, why: String| problem::issue(StatusCode::CONFLICT, code, why).into();
    match state.updates.install(&request.version).await {
        Ok(status) => Ok((StatusCode::ACCEPTED, Json(status))),
        Err(InstallRefusal::Unavailable) => Err(refused(
            "update_unavailable",
            "updates are disabled on this host; GET /api/v1/admin/update says why".to_owned(),
        )),
        Err(InstallRefusal::NotOffered) => Err(refused(
            "update_not_offered",
            format!(
                "{} is not the release offered to this host",
                request.version
            ),
        )),
        Err(InstallRefusal::Running) => Err(refused(
            "update_running",
            "an update is already running".to_owned(),
        )),
        Err(InstallRefusal::Launch(error)) => {
            let status = StatusCode::SERVICE_UNAVAILABLE;
            Err(problem::issue(status, "update_launch_failed", error).into())
        }
        Err(InstallRefusal::Status(error)) => {
            Err(problem::failed("writing the update status failed")(error))
        }
    }
}

/// The current update's progress, `{"step": "idle"}` when none was started.
pub(super) async fn status(State(state): State<HostState>) -> impl IntoResponse {
    Json(state.updates.status())
}
