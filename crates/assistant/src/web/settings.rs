//! `GET` and `PUT /api/v1/admin/settings`: the owner's Telegram and automatic-task settings,
//! read from and written to `config/telegram.json` and `config/assistant.json` under a file
//! revision. Both are Owner routes: the cookie, the CSRF header and the origin are checked like
//! the other administration routes.
//!
//! `GET` and `PUT /api/v1/admin/retention`: how long the detail of finished runs is kept, stored
//! in `engine.db` with a revision of its own and applied at once.

use assistant_api::admin::{
    AdminClockConfirmation, AdminConversationWrite, AdminRetentionWrite, AdminSettingsWrite,
};
use assistant_api::web::Diagnostic;
use assistant_engine::{ClockConfirmed, RetentionSaved};
use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

use super::{HostState, problem};
use crate::settings::{ConversationWriteOutcome, SettingsWriteOutcome};

/// A settings body holds two small objects; anything larger is not this body.
const MAX_SETTINGS_BODY_BYTES: usize = 64 * 1024;

/// `GET /api/v1/admin/settings`: the Telegram settings when `config/telegram.json` exists, the
/// automatic-task bounds, the file revision and when a save applies.
pub(super) async fn get(State(state): State<HostState>) -> Response {
    let Some(config_dir) = state.config_dir.as_deref() else {
        return problem::internal();
    };
    match crate::settings::read(config_dir) {
        Ok(settings) => Json(settings).into_response(),
        Err(error) => {
            tracing::error!(%error, "reading the owner's settings failed");
            problem::internal()
        }
    }
}

/// `PUT /api/v1/admin/settings`: replace both sections at the revision read. A bad field is
/// `400 invalid` naming it, a moved revision `409 settings_changed`; both files are written
/// together, so a failure of the second leaves the first unchanged.
pub(super) async fn put(
    State(state): State<HostState>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let Some(config_dir) = state.config_dir.as_deref() else {
        return problem::internal();
    };
    let Ok(body) = body else {
        return problem::malformed();
    };
    if body.len() > MAX_SETTINGS_BODY_BYTES || !super::pause::json_object(&body) {
        return problem::malformed();
    }
    let Ok(request) = serde_json::from_slice::<AdminSettingsWrite>(&body) else {
        return problem::malformed();
    };
    let _guard = state.settings_lock.lock().await;
    match crate::settings::write(config_dir, &request) {
        Ok(SettingsWriteOutcome::Applied(settings)) => Json(settings).into_response(),
        Ok(SettingsWriteOutcome::Stale { current }) => problem::problem(
            StatusCode::CONFLICT,
            "settings_changed",
            vec![Diagnostic {
                code: "settings_changed".to_owned(),
                path: String::new(),
                step_id: None,
                message: format!(
                    "settings are at revision {current}; read them again before writing"
                ),
            }],
        ),
        Ok(SettingsWriteOutcome::Refused(errors)) => {
            problem::problem(StatusCode::BAD_REQUEST, "invalid", errors)
        }
        Err(error) => {
            tracing::error!(%error, "writing the owner's settings failed");
            problem::internal()
        }
    }
}

/// `GET /api/v1/admin/conversations`: the settings of `config.json` each conversation reads.
pub(super) async fn get_conversations(State(state): State<HostState>) -> Response {
    let Some(config_dir) = state.config_dir.clone() else {
        return problem::internal();
    };
    match tokio::task::spawn_blocking(move || crate::settings::read_conversations(&config_dir))
        .await
    {
        Ok(Ok(settings)) => Json(settings).into_response(),
        Ok(Err(error)) => unreadable(&error.to_string()),
        Err(_) => problem::internal(),
    }
}

/// `PUT /api/v1/admin/conversations`: `400 invalid` naming the field, `409 settings_changed` on a
/// moved revision, `409 confirmation_required` when the review changes to `off` or `on` without
/// `confirm_review`.
pub(super) async fn put_conversations(
    State(state): State<HostState>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let Some(config_dir) = state.config_dir.clone() else {
        return problem::internal();
    };
    let Ok(body) = body else {
        return problem::malformed();
    };
    if body.len() > MAX_SETTINGS_BODY_BYTES || !super::pause::json_object(&body) {
        return problem::malformed();
    }
    let Ok(request) = serde_json::from_slice::<AdminConversationWrite>(&body) else {
        return problem::malformed();
    };
    // Off the runtime: the file's lock may be held by another process.
    let written = tokio::task::spawn_blocking(move || {
        crate::settings::write_conversations(&config_dir, &request)
    })
    .await;
    match written {
        Ok(Ok(ConversationWriteOutcome::Applied(settings))) => Json(settings).into_response(),
        Ok(Ok(ConversationWriteOutcome::Stale { current })) => problem::problem(
            StatusCode::CONFLICT,
            "settings_changed",
            vec![Diagnostic {
                code: "settings_changed".to_owned(),
                path: String::new(),
                step_id: None,
                message: format!("config.json is at revision {current}; read it again"),
            }],
        ),
        Ok(Ok(ConversationWriteOutcome::Refused(errors))) => {
            problem::problem(StatusCode::BAD_REQUEST, "invalid", errors)
        }
        Ok(Ok(ConversationWriteOutcome::Unconfirmed)) => {
            problem::problem(StatusCode::CONFLICT, "confirmation_required", vec![])
        }
        Ok(Err(error)) => unreadable(&error.to_string()),
        Err(_) => problem::internal(),
    }
}

/// A `config.json` that cannot be read or parsed is left as it is and reported.
fn unreadable(error: &str) -> Response {
    tracing::warn!(%error, "config.json cannot be used");
    problem::problem(
        StatusCode::CONFLICT,
        "config_unreadable",
        vec![Diagnostic {
            code: "config_unreadable".to_owned(),
            path: String::new(),
            step_id: None,
            message: error.to_owned(),
        }],
    )
}

/// `GET /api/v1/admin/retention`: the setting, the last purge and the runs erased so far.
pub(super) async fn get_retention(State(state): State<HostState>) -> Response {
    match tokio::task::spawn_blocking(move || state.engine.retention()).await {
        Ok(Ok(retention)) => Json(retention).into_response(),
        Ok(Err(error)) => {
            tracing::error!(%error, "reading the retention setting failed");
            problem::internal()
        }
        Err(_) => problem::internal(),
    }
}

fn conflict(code: &str, path: &str, message: String) -> Response {
    problem::problem(
        StatusCode::CONFLICT,
        code,
        vec![Diagnostic {
            code: code.to_owned(),
            path: path.to_owned(),
            step_id: None,
            message,
        }],
    )
}

/// `PUT /api/v1/admin/retention`: save the setting at the revision read. A duration that would
/// erase runs at once is `409 retention_unconfirmed`, its diagnostic's message the number of
/// runs, until `confirmed_runs` covers them: nothing is erased without the owner knowing how much.
pub(super) async fn put_retention(
    State(state): State<HostState>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let Ok(body) = body else {
        return problem::malformed();
    };
    if body.len() > MAX_SETTINGS_BODY_BYTES || !super::pause::json_object(&body) {
        return problem::malformed();
    }
    let Ok(request) = serde_json::from_slice::<AdminRetentionWrite>(&body) else {
        return problem::malformed();
    };
    match state.engine.save_retention(&request).await {
        Ok(RetentionSaved::Applied(retention)) => Json(retention).into_response(),
        Ok(RetentionSaved::Stale(current)) => conflict(
            "settings_changed",
            "",
            format!(
                "the retention setting is at revision {}; read it again before writing",
                current.revision
            ),
        ),
        Ok(RetentionSaved::Unconfirmed(runs)) => {
            conflict("retention_unconfirmed", "/confirmed_runs", runs.to_string())
        }
        Ok(RetentionSaved::Refused(errors)) => {
            problem::problem(StatusCode::BAD_REQUEST, "invalid", errors)
        }
        Err(error) => {
            tracing::error!(%error, "saving the retention setting failed");
            problem::internal()
        }
    }
}

/// `POST /api/v1/admin/retention/resume`: the owner confirms the machine's date he was shown, and
/// the suspended purge goes on at once. `409 clock_moved` when the clock left that date since.
pub(super) async fn resume_retention(
    State(state): State<HostState>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let Ok(body) = body else {
        return problem::malformed();
    };
    if body.len() > MAX_SETTINGS_BODY_BYTES || !super::pause::json_object(&body) {
        return problem::malformed();
    }
    let Ok(request) = serde_json::from_slice::<AdminClockConfirmation>(&body) else {
        return problem::malformed();
    };
    match state.engine.confirm_clock(&request.clock_at).await {
        Ok(ClockConfirmed::Resumed(retention)) => Json(retention).into_response(),
        Ok(ClockConfirmed::Moved) => conflict(
            "clock_moved",
            "/clock_at",
            "the machine's date changed since it was shown; read it again".to_owned(),
        ),
        Ok(ClockConfirmed::Unreadable) => problem::malformed(),
        Err(error) => {
            tracing::error!(%error, "confirming the machine's date failed");
            problem::internal()
        }
    }
}
