//! `GET` and `PUT /api/v1/admin/settings`: the automatic-task bounds, read from and written to
//! `config/bosco.json` under a file revision. Both are Owner routes: the cookie, the CSRF header
//! and the origin are checked like the other administration routes. A save that writes nothing
//! is `400 invalid` naming the field, `409 settings_changed` on a moved revision, or one of the
//! two confirmations.
//!
//! `GET` and `PUT /api/v1/admin/retention`: how long the detail of finished runs is kept, stored
//! in `engine.db` with a revision of its own and applied at once.

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use bosco_core::api::admin::{
    AdminAutomaticBackupsWrite, AdminConversationWrite, AdminPublicAccess, AdminPublicAccessValues,
    AdminPublicAccessWrite, AdminRetentionWrite, AdminSettings, AdminTimeZone, AdminTimeZoneWrite,
    AdminZone, AdminZoneWorkflow,
};
use bosco_core::api::web::{Diagnostic, WorkflowQuery};
use bosco_core::time::zone;
use bosco_engine::Engine;
use std::path::{Path, PathBuf};
use time::OffsetDateTime;

use super::problem::Refusal;
use super::request::object;
use super::{HostState, direct_origins, problem};
use crate::administration::Administration;
use crate::public_access::PublicAccess;
use crate::settings::{APPLIES_RESTART, NotSaved};

/// A settings body holds two small objects; anything larger is not this body.
const MAX_SETTINGS_BODY_BYTES: usize = 64 * 1024;

/// `GET /api/v1/admin/settings`: the automatic-task bounds and the file revision.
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

/// `PUT /api/v1/admin/settings`: replace the bounds at the revision read, in effect at once.
pub(super) async fn put(
    State(state): State<HostState>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let request: AdminSettings = object(body, MAX_SETTINGS_BODY_BYTES)?;
    let saved = administration(&state)?.settings(&request).await?;
    Ok(Json(saved).into_response())
}

/// What a save that wrote nothing answers.
impl From<NotSaved> for Refusal {
    #[track_caller]
    fn from(why: NotSaved) -> Self {
        match why {
            NotSaved::Stale(current) => problem::settings_changed(format!(
                "the settings are at revision {current}; read them again before writing"
            )),
            NotSaved::Refused(errors) => {
                problem::problem(StatusCode::BAD_REQUEST, "invalid", errors)
            }
            NotSaved::Unconfirmed => problem::conflict("confirmation_required"),
            NotSaved::WouldErase(runs) => {
                let diagnostic =
                    Diagnostic::new("retention_unconfirmed", "/confirmed_runs", runs.to_string());
                problem::problem(
                    StatusCode::CONFLICT,
                    "retention_unconfirmed",
                    vec![diagnostic],
                )
            }
            NotSaved::Unreadable(error) => unreadable(&error),
            NotSaved::Failed(error) => {
                let at = std::panic::Location::caller();
                tracing::error!(%error, %at, "saving a setting failed");
                problem::internal()
            }
        }
        .into()
    }
}

fn administration(state: &HostState) -> Result<Administration, Refusal> {
    state
        .administration()
        .ok_or_else(|| problem::internal().into())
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

/// `PUT /api/v1/admin/timezone`: applies at once. A name no schedule would accept is refused.
pub(super) async fn put_time_zone(
    State(state): State<HostState>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let request: AdminTimeZoneWrite = object(body, MAX_SETTINGS_BODY_BYTES)?;
    let admin = administration(&state)?;
    admin.time_zone(&request).await?;
    Ok(time_zone_response(admin.engine, admin.config_dir).await)
}

/// `PUT /api/v1/admin/backups`: when the nightly backups are written and how many are kept,
/// followed at the host's next look.
pub(super) async fn put_backups(
    State(state): State<HostState>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let Some(backups) = state.automatic_backups() else {
        return Err(problem::internal().into());
    };
    let request: AdminAutomaticBackupsWrite = object(body, MAX_SETTINGS_BODY_BYTES)?;
    administration(&state)?.backups(&request).await?;
    let view = tokio::task::spawn_blocking(move || backups.view())
        .await?
        .map_err(problem::failed("reading the automatic backups failed"))?;
    Ok(Json(view).into_response())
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
/// start.
pub(super) async fn put_public_access(
    State(state): State<HostState>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let Some(config_dir) = state.config_dir.clone() else {
        return Err(problem::internal().into());
    };
    let request: AdminPublicAccessWrite = object(body, MAX_SETTINGS_BODY_BYTES)?;
    let _guard = state.settings_lock.lock().await;
    crate::settings::write_public_access(&config_dir, &request)?;
    Ok(public_access_response(&state, &config_dir))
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

/// `PUT /api/v1/admin/conversations`: `409 confirmation_required` when the review changes to
/// `off` or `on` without `confirm_review`.
pub(super) async fn put_conversations(
    State(state): State<HostState>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let request: AdminConversationWrite = object(body, MAX_SETTINGS_BODY_BYTES)?;
    let saved = administration(&state)?.conversations(request).await?;
    Ok(Json(saved).into_response())
}

/// A `config.json` that cannot be read or parsed is left as it is and reported.
fn unreadable(error: &str) -> Response {
    tracing::warn!(%error, "config.json cannot be used");
    problem::issue(StatusCode::CONFLICT, "config_unreadable", error.to_owned())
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

/// `PUT /api/v1/admin/retention`: save the setting at the revision read. A duration that would
/// erase runs at once is `409 retention_unconfirmed`, its diagnostic's message the number of
/// runs, until `confirmed_runs` covers them: nothing is erased without the owner knowing how much.
pub(super) async fn put_retention(
    State(state): State<HostState>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let request: AdminRetentionWrite = object(body, MAX_SETTINGS_BODY_BYTES)?;
    let saved = administration(&state)?.retention(&request).await?;
    Ok(Json(saved).into_response())
}
