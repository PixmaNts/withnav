//! The nightly backups the host writes on its own, into the page's folder and by the page's code
//! (docs/adr/0040-automatic-backups.md). One is due when none succeeded since the chosen hour last
//! passed, so a host off at that hour makes it at its next start. A failed one is tried again an
//! hour later.

use assistant_core::time::instant;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use assistant_api::admin::{AdminAutomaticBackups, AdminBackupFailure};
use assistant_api::web::BackupOutage;
use assistant_core::time::schedule::Daily;
use assistant_core::time::zone::{Zone, to_local};
use assistant_engine::Engine;
use serde::{Deserialize, Serialize};
use time::format_description::well_known::Rfc3339;
use time::{OffsetDateTime, Time};
use tokio::sync::Semaphore;

use crate::AssistantDirs;
use crate::backup::{self, PageBackupError};
use crate::private_file::write_private;
use crate::settings::{BackupSettings, read_backups};

/// The state file, in the data directory. Backups leave it out: a restored home has no backup of
/// its own yet.
pub(crate) const STATE_FILE: &str = "automatic-backups.json";
/// How often the loop looks whether a backup is due. A change of settings, of zone or of the
/// clock is followed within this time.
const LOOK: Duration = Duration::from_secs(60);
const RETRY_MS: i64 = 60 * 60 * 1000;

/// What the attempts came to, in Unix milliseconds.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Stored {
    last_success: Option<i64>,
    /// Kept once a later attempt succeeded, for the page.
    last_failure: Option<Failure>,
    /// Whether the last attempt failed.
    failing: bool,
}

#[derive(Serialize, Deserialize)]
struct Failure {
    at: i64,
    reason: String,
    message: String,
}

/// The schedule of the chosen hour. An hour that does not exist one day is when the clocks change,
/// one that exists twice is the first.
fn schedule(settings: &BackupSettings) -> Option<Daily> {
    let minutes = crate::telegram::hh_mm_minutes(&settings.at)?;
    let (hour, minute) = (
        u8::try_from(minutes / 60).ok()?,
        u8::try_from(minutes % 60).ok()?,
    );
    Some(Daily {
        at: Time::from_hms(hour, minute, 0).ok()?,
    })
}

/// When the next attempt is made: `now` when one is due.
fn next_attempt(
    settings: &BackupSettings,
    stored: &Stored,
    now: OffsetDateTime,
    zone: &dyn Zone,
) -> Option<OffsetDateTime> {
    if !settings.enabled {
        return None;
    }
    let schedule = schedule(settings)?;
    let today = to_local(now, zone).ok()?.date();
    // Today's chosen hour once it passed, else yesterday's.
    let passed = [Some(today), today.previous_day()]
        .into_iter()
        .filter_map(|day| schedule.on(day?, zone).ok())
        .find(|hour| *hour <= now)?;
    // A success a wrong clock dated ahead does not silence the nights until that date.
    let done = stored
        .last_success
        .is_some_and(|at| (unix_ms(passed)..=unix_ms(now)).contains(&at));
    if done {
        return schedule.next_after(now, zone).ok();
    }
    let retry = stored
        .last_failure
        .as_ref()
        .filter(|failure| stored.failing && failure.at <= unix_ms(now))
        .and_then(|failure| instant::from_ms(failure.at.saturating_add(RETRY_MS)));
    Some(retry.map_or(now, |retry| retry.max(now)))
}

fn unix_ms(at: OffsetDateTime) -> i64 {
    instant::to_ms(at).unwrap_or(i64::MAX)
}

/// RFC 3339 in UTC, to the second.
fn text(at: OffsetDateTime) -> Option<String> {
    let at = at.to_offset(time::UtcOffset::UTC);
    at.replace_nanosecond(0).ok()?.format(&Rfc3339).ok()
}

fn read_state(data_dir: &Path) -> Stored {
    std::fs::read(data_dir.join(STATE_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// When the last automatic backup of the home at `data_dir` succeeded, for health.
pub(crate) fn last_success(data_dir: &Path) -> Option<String> {
    text(instant::from_ms(read_state(data_dir).last_success?)?)
}

/// The nightly backups of one home.
pub struct AutoBackups {
    dirs: Arc<AssistantDirs>,
    engine: Engine,
    /// Shared with the page: one backup is written or deleted at a time.
    busy: Arc<Semaphore>,
    writing: AtomicBool,
}

impl AutoBackups {
    pub(crate) fn new(dirs: Arc<AssistantDirs>, engine: Engine, busy: Arc<Semaphore>) -> Self {
        Self {
            dirs,
            engine,
            busy,
            writing: AtomicBool::new(false),
        }
    }

    fn now(&self) -> OffsetDateTime {
        instant::from_ms(self.engine.current_time_ms()).unwrap_or(OffsetDateTime::UNIX_EPOCH)
    }

    fn stored(&self) -> Stored {
        read_state(&self.dirs.data_dir)
    }

    fn save(&self, stored: &Stored) {
        let written = serde_json::to_vec_pretty(stored)
            .map_err(|error| error.to_string())
            .and_then(|bytes| write_private(&self.dirs.data_dir.join(STATE_FILE), &bytes));
        if let Err(error) = written {
            tracing::warn!(%error, "the automatic backups' state is not saved");
        }
    }

    fn due(&self) -> bool {
        match read_backups(&self.dirs.config_dir) {
            Ok((settings, _)) => {
                let now = self.now();
                next_attempt(&settings, &self.stored(), now, self.engine.owner_zone().1)
                    .is_some_and(|next| next <= now)
            }
            Err(error) => {
                tracing::warn!(%error, "no automatic backup while the settings cannot be read");
                false
            }
        }
    }

    /// Writes the backup due now, if one still is, then deletes the oldest automatic ones.
    /// Called under the permit.
    fn attempt(&self) {
        if !self.due() {
            return;
        }
        let now = self.now();
        self.writing.store(true, Ordering::Relaxed);
        let written = backup::create_automatic_backup(&self.dirs, now);
        self.writing.store(false, Ordering::Relaxed);
        let mut stored = self.stored();
        stored.failing = written.is_err();
        let written = match written {
            Ok(written) => {
                stored.last_success = Some(unix_ms(now));
                self.save(&stored);
                written
            }
            Err(error) => {
                tracing::warn!(%error, "the automatic backup failed");
                let reason = match &error {
                    PageBackupError::Location(_) => "backup_location",
                    PageBackupError::Failed(_) => "failed",
                };
                stored.last_failure = Some(Failure {
                    at: unix_ms(now),
                    reason: reason.to_owned(),
                    message: error.to_string(),
                });
                self.save(&stored);
                return;
            }
        };
        // Read again: the owner may have changed what is kept while this one was written, or
        // turned the backups off, and then nothing is deleted.
        match read_backups(&self.dirs.config_dir) {
            Ok((settings, _)) if settings.enabled => {
                if let Err(error) =
                    backup::rotate_automatic(&self.dirs, settings.keep, &written.name)
                {
                    tracing::warn!(%error, "old automatic backups are not deleted");
                }
            }
            Ok(_) => {}
            Err(error) => tracing::warn!(%error, "old automatic backups are kept"),
        }
    }

    /// Writes the nightly backup if one is due now, off the runtime, once no other backup is
    /// being written or deleted.
    pub(crate) async fn look(self: Arc<Self>) {
        let this = self.clone();
        let due = tokio::task::spawn_blocking(move || this.due()).await;
        if !due.unwrap_or(false) {
            return;
        }
        let Ok(permit) = self.busy.clone().acquire_owned().await else {
            return;
        };
        let attempt = tokio::task::spawn_blocking(move || {
            self.attempt();
            drop(permit);
        });
        if let Err(error) = attempt.await {
            tracing::error!(%error, "the automatic backup stopped");
        }
    }

    /// Looks every minute whether a backup is due, until the task running it is dropped. The
    /// first look comes a minute after the start, which it does not slow.
    pub(crate) async fn run(self: Arc<Self>) {
        loop {
            tokio::time::sleep(LOOK).await;
            self.clone().look().await;
        }
    }

    /// The last attempt, when it failed and backups are on.
    pub(crate) fn failing(&self) -> Option<BackupOutage> {
        let on = read_backups(&self.dirs.config_dir).is_ok_and(|(settings, _)| settings.enabled);
        let stored = self.stored();
        let failure = stored.last_failure.filter(|_| on && stored.failing)?;
        Some(BackupOutage {
            at: instant::from_ms(failure.at).and_then(text)?,
            reason: failure.reason,
        })
    }

    /// What the page shows.
    pub(crate) fn view(&self) -> Result<AdminAutomaticBackups, String> {
        let (settings, revision) = read_backups(&self.dirs.config_dir)?;
        let stored = self.stored();
        let zone = self.engine.owner_zone().1;
        let next = next_attempt(&settings, &stored, self.now(), zone).and_then(text);
        let shown = |ms: i64| instant::from_ms(ms).and_then(text);
        Ok(AdminAutomaticBackups {
            revision,
            enabled: settings.enabled,
            at: settings.at,
            keep: settings.keep,
            running: self.writing.load(Ordering::Relaxed),
            next,
            last_success: stored.last_success.and_then(shown),
            last_failure: stored.last_failure.and_then(|failure| {
                Some(AdminBackupFailure {
                    at: shown(failure.at)?,
                    reason: failure.reason,
                    message: failure.message,
                })
            }),
        })
    }
}
