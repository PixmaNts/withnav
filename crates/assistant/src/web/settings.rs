//! `GET` and `PUT /api/v1/admin/settings`: the owner's Telegram and automatic-task settings,
//! read from and written to `config/telegram.json` and `config/bosco.json` under a file
//! revision. Both are Owner routes: the cookie, the CSRF header and the origin are checked like
//! the other administration routes.
//!
//! `GET` and `PUT /api/v1/admin/retention`: how long the detail of finished runs is kept, stored
//! in `engine.db` with a revision of its own and applied at once.

use assistant_api::admin::{
    AdminAutomaticBackupsWrite, AdminClockConfirmation, AdminConversationWrite, AdminPublicAccess,
    AdminPublicAccessValues, AdminPublicAccessWrite, AdminRetentionWrite, AdminSettingsWrite,
    AdminTimeZone, AdminTimeZoneWrite, AdminZone, AdminZoneWorkflow,
};
use assistant_api::web::{Diagnostic, WorkflowQuery};
use assistant_core::time::zone;
use assistant_engine::{ClockConfirmed, Engine, RetentionSaved};
use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use std::path::{Path, PathBuf};
use time::OffsetDateTime;

use super::{HostState, direct_origins, problem};
use crate::public_access::PublicAccess;
use crate::settings::{
    APPLIES_RESTART, AccessWriteOutcome, BackupsWriteOutcome, ConversationWriteOutcome,
    SettingsWriteOutcome, TimeZoneWriteOutcome,
};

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
        Ok(SettingsWriteOutcome::Applied(settings)) => {
            // In effect at once: cards follow the new quiet hours, the channel is replaced.
            match crate::telegram::configured_quiet_hours(config_dir) {
                Ok(quiet) => state.engine.set_quiet_hours(quiet),
                Err(error) => tracing::warn!(%error, "the quiet hours are not taken up"),
            }
            if let Some(runtime) = &state.telegram {
                runtime.apply().await;
            }
            state.engine.notify_board_changed();
            Json(settings).into_response()
        }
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

/// The zone, every zone the owner may choose with its offset now, and the active schedules
/// written in another one.
fn time_zone_state(engine: &Engine, config_dir: &Path) -> Result<AdminTimeZone, String> {
    let (timezone, revision) = crate::settings::read_time_zone(config_dir)?;
    let now = OffsetDateTime::now_utc();
    let zones = zone::names()
        .filter_map(|name| {
            let offset = zone::named_zone(name)?.1.offset_at(now)?;
            Some(AdminZone {
                name: name.to_owned(),
                offset_minutes: offset.whole_seconds() / 60,
            })
        })
        .collect();
    let mut differing = Vec::new();
    let mut query = WorkflowQuery::default();
    loop {
        let page = engine
            .workflows(&query)
            .map_err(|error| error.to_string())?;
        differing.extend(page.items.into_iter().filter_map(|workflow| {
            let cron = workflow.cron?;
            (workflow.state == "enabled" && cron.timezone != timezone).then_some(
                AdminZoneWorkflow {
                    id: workflow.id,
                    timezone: cron.timezone,
                },
            )
        }));
        query.cursor = page.next_cursor;
        if query.cursor.is_none() {
            break;
        }
    }
    Ok(AdminTimeZone {
        revision,
        timezone: timezone.to_owned(),
        zones,
        differing,
    })
}

async fn time_zone_response(engine: Engine, config_dir: PathBuf) -> Response {
    match tokio::task::spawn_blocking(move || time_zone_state(&engine, &config_dir)).await {
        Ok(Ok(state)) => Json(state).into_response(),
        Ok(Err(error)) => {
            tracing::error!(%error, "reading the time zone setting failed");
            problem::internal()
        }
        Err(_) => problem::internal(),
    }
}

/// `GET /api/v1/admin/timezone`.
pub(super) async fn get_time_zone(State(state): State<HostState>) -> Response {
    let Some(config_dir) = state.config_dir.clone() else {
        return problem::internal();
    };
    time_zone_response(state.engine.clone(), config_dir).await
}

/// `PUT /api/v1/admin/timezone`: applies at once. `400 invalid` for a name no schedule would
/// accept, `409 settings_changed` when `bosco.json` moved.
pub(super) async fn put_time_zone(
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
    let Ok(request) = serde_json::from_slice::<AdminTimeZoneWrite>(&body) else {
        return problem::malformed();
    };
    let _guard = state.settings_lock.lock().await;
    match crate::settings::write_time_zone(&config_dir, &request) {
        Ok(TimeZoneWriteOutcome::Applied(zone)) => {
            if let Err(error) = state.engine.set_owner_zone(zone).await {
                tracing::error!(%error, "applying the time zone failed; it applies at next start");
                return problem::internal();
            }
            time_zone_response(state.engine.clone(), config_dir).await
        }
        Ok(TimeZoneWriteOutcome::Stale { current }) => conflict(
            "settings_changed",
            "",
            format!("bosco.json is at revision {current}; read it again before writing"),
        ),
        Ok(TimeZoneWriteOutcome::Refused(errors)) => {
            problem::problem(StatusCode::BAD_REQUEST, "invalid", errors)
        }
        Err(error) => {
            tracing::error!(%error, "writing the time zone failed");
            problem::internal()
        }
    }
}

/// `PUT /api/v1/admin/backups`: when the nightly backups are written and how many are kept,
/// followed at the host's next look. `400 invalid` naming the field, `409 settings_changed` when
/// `bosco.json` moved.
pub(super) async fn put_backups(
    State(state): State<HostState>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let (Some(config_dir), Some(backups)) = (state.config_dir.clone(), state.automatic_backups())
    else {
        return problem::internal();
    };
    let Ok(body) = body else {
        return problem::malformed();
    };
    if body.len() > MAX_SETTINGS_BODY_BYTES || !super::pause::json_object(&body) {
        return problem::malformed();
    }
    let Ok(request) = serde_json::from_slice::<AdminAutomaticBackupsWrite>(&body) else {
        return problem::malformed();
    };
    let _guard = state.settings_lock.lock().await;
    let written = tokio::task::spawn_blocking(move || {
        let outcome = crate::settings::write_backups(&config_dir, &request)?;
        Ok::<_, String>((outcome, backups.view()?))
    })
    .await;
    match written {
        Ok(Ok((BackupsWriteOutcome::Applied, view))) => Json(view).into_response(),
        Ok(Ok((BackupsWriteOutcome::Stale { current }, _))) => conflict(
            "settings_changed",
            "",
            format!("bosco.json is at revision {current}; read it again before writing"),
        ),
        Ok(Ok((BackupsWriteOutcome::Refused(errors), _))) => {
            problem::problem(StatusCode::BAD_REQUEST, "invalid", errors)
        }
        Ok(Err(error)) => {
            tracing::error!(%error, "writing the automatic backups' settings failed");
            problem::internal()
        }
        Err(_) => problem::internal(),
    }
}

/// The two settings as saved, beside what this host runs with and what the command line holds.
fn public_access_state(state: &HostState, config_dir: &Path) -> Result<AdminPublicAccess, String> {
    let (saved, revision) = crate::settings::read_public_access(config_dir)?;
    let problems: Vec<_> = [
        saved.public_origin.as_ref().err(),
        saved.trusted_proxies.as_ref().err(),
    ]
    .into_iter()
    .flatten()
    .cloned()
    .collect();
    let values = |access: &PublicAccess| AdminPublicAccessValues {
        public_origin: access.public_origin.clone(),
        trusted_proxies: access
            .trusted_proxies
            .iter()
            .map(ToString::to_string)
            .collect(),
    };
    let shown = values(&PublicAccess {
        public_origin: saved.public_origin.clone().unwrap_or_default(),
        trusted_proxies: saved.trusted_proxies.clone().unwrap_or_default(),
    });
    let flags = &state.access.flags;
    let from_command = [
        (flags.public_origin.is_some(), "public_origin"),
        (!flags.trusted_proxies.is_empty(), "trusted_proxies"),
    ];
    Ok(AdminPublicAccess {
        revision,
        public_origin: shown.public_origin,
        trusted_proxies: shown.trusted_proxies,
        problem: (!problems.is_empty()).then(|| problems.join("; ")),
        running: values(&state.access.running),
        from_command: from_command
            .iter()
            .filter(|(given, _)| *given)
            .map(|(_, name)| (*name).to_owned())
            .collect(),
        listen: state.access.listen.to_string(),
        direct_origins: direct_origins(state.access.listen),
        restart_needed: saved
            .with(flags)
            .is_ok_and(|next| next != state.access.running),
        applies: APPLIES_RESTART.to_owned(),
    })
}

fn public_access_response(state: &HostState, config_dir: &Path) -> Response {
    match public_access_state(state, config_dir) {
        Ok(access) => Json(access).into_response(),
        Err(error) => {
            tracing::error!(%error, "reading the public address setting failed");
            problem::internal()
        }
    }
}

/// `GET /api/v1/admin/public-access`.
pub(super) async fn get_public_access(State(state): State<HostState>) -> Response {
    let Some(config_dir) = state.config_dir.clone() else {
        return problem::internal();
    };
    public_access_response(&state, &config_dir)
}

/// `PUT /api/v1/admin/public-access`: the public address and the trusted proxies, read at the next
/// start. `400 invalid` naming each wrong value, `409 settings_changed` when `bosco.json`
/// moved.
pub(super) async fn put_public_access(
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
    let Ok(request) = serde_json::from_slice::<AdminPublicAccessWrite>(&body) else {
        return problem::malformed();
    };
    let _guard = state.settings_lock.lock().await;
    match crate::settings::write_public_access(&config_dir, &request) {
        Ok(AccessWriteOutcome::Applied) => public_access_response(&state, &config_dir),
        Ok(AccessWriteOutcome::Stale { current }) => conflict(
            "settings_changed",
            "",
            format!("bosco.json is at revision {current}; read it again before writing"),
        ),
        Ok(AccessWriteOutcome::Refused(errors)) => {
            problem::problem(StatusCode::BAD_REQUEST, "invalid", errors)
        }
        Err(error) => {
            tracing::error!(%error, "writing the public address setting failed");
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
        Ok(Ok(ConversationWriteOutcome::Applied(settings))) => {
            // Open conversations take it up at their next message.
            if let Some(conversations) = &state.conversations {
                let saved = conversations.host.edits.lock().await;
                conversations.host.put_all_in_service(saved).await;
            }
            Json(settings).into_response()
        }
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
