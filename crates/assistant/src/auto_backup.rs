//! The nightly backups the host writes on its own, into the page's folder and by the page's code
//! (docs/adr/0040-automatic-backups.md).
//!
//! One is due once per date of the owner's calendar, from the hour he chose, and also as soon as
//! the last hour has passed while the backups were on without a success since: a host that is
//! always off at that hour still makes one a day. The dates served are
//! remembered as a set, never as a latest one: a clock that jumped ahead then came back, or a
//! change of zone, neither repeats a date nor silences the following ones. A failed attempt is
//! made again an hour later, then every six hours and at the next chosen hour.
//!
//! What the last attempts came to is kept in `data/automatic-backups.json`, which no backup
//! copies: a restored home has no backup of its own yet and starts its own series.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use assistant_api::admin::{AdminAutomaticBackups, AdminBackupFailure};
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

/// The state file, in the data directory. Backups leave it out.
pub(crate) const STATE_FILE: &str = "automatic-backups.json";
/// How often the loop looks whether a backup is due. A change of settings, of zone or of the
/// clock is followed within this time.
const LOOK: Duration = Duration::from_secs(60);
const HOUR_MS: i64 = 60 * 60 * 1000;
/// How long after a first failed attempt the next one is made.
const RETRY_MS: i64 = HOUR_MS;
/// How long after the following ones: a full copy that keeps failing is not worth one an hour.
const LATER_RETRY_MS: i64 = 6 * HOUR_MS;
/// How many failures in a row are told to the owner.
const TOLD_FAILURES: u32 = 2;
/// How long without a success is told to the owner.
const SILENCE_MS: i64 = 3 * 24 * HOUR_MS;
/// How long the silence must have been seen before it is told: a host that was off for a week,
/// or whose clock jumped ahead, is about to make the backup it misses.
const SILENCE_SEEN_MS: i64 = HOUR_MS;
/// The dates remembered as served: far more than a wrong clock and zone changes bring back.
const DAYS_KEPT: usize = 64;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Stored {
    /// The local dates that have their backup, in the order they were made.
    days: Vec<String>,
    /// Unix milliseconds, like every instant here.
    last_success: Option<i64>,
    last_failure: Option<Failure>,
    /// Failed attempts since the last success.
    failures: u32,
    /// The attempt being made: found by another process, it was cut off.
    running: Option<Attempt>,
    /// Since when the host has known the backups to be on.
    enabled_since: Option<i64>,
    /// The chosen hour this host saw pass on a date that already had its backup, made up for
    /// earlier that day: given up, or every following backup would be made at midnight.
    passed_over: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Failure {
    at: i64,
    reason: String,
    message: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Attempt {
    at: i64,
    day: String,
}

impl Stored {
    fn succeeded(&mut self, at: i64, day: String) {
        if !self.days.contains(&day) {
            self.days.push(day);
        }
        let excess = self.days.len().saturating_sub(DAYS_KEPT);
        self.days.drain(..excess);
        self.last_success = Some(at);
        self.failures = 0;
        self.running = None;
    }

    fn failed(&mut self, at: i64, reason: &str, message: String) {
        self.last_failure = Some(Failure {
            at,
            reason: reason.to_owned(),
            message,
        });
        self.failures = self.failures.saturating_add(1);
        self.running = None;
    }

    /// Settles an attempt nobody is making any more: a success when its backup is complete on
    /// disk (the process stopped before recording it), else a failure.
    fn settle_interrupted(&mut self, dirs: &AssistantDirs) {
        let Some(attempt) = self.running.take() else {
            return;
        };
        if backup::automatic_days(dirs).contains(&attempt.day) {
            self.succeeded(attempt.at, attempt.day);
        } else {
            self.failed(
                attempt.at,
                "interrupted",
                "the host stopped while the backup was written".to_owned(),
            );
        }
    }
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

/// Whether a backup succeeded between `hour` and `now`; one dated ahead by a wrong clock did not.
fn succeeded_since(stored: &Stored, hour: OffsetDateTime, now: OffsetDateTime) -> bool {
    stored
        .last_success
        .is_some_and(|at| (unix_ms(hour)..=unix_ms(now)).contains(&at))
}

/// When the next attempt is made, `now` when one is due: at the hour of the first local date
/// without a backup, today included; before it, when today has none, if yesterday's hour passed
/// while the backups were on and nothing succeeded since. A failure puts it off.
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
    let retry = stored
        .last_failure
        .as_ref()
        // A failure dated ahead comes from a wrong clock and delays nothing.
        .filter(|failure| stored.failures > 0 && failure.at <= unix_ms(now))
        .and_then(|failure| {
            let wait = if stored.failures == 1 {
                RETRY_MS
            } else {
                LATER_RETRY_MS
            };
            let after_wait = instant(failure.at.saturating_add(wait))?;
            let next_hour = schedule.next_after(instant(failure.at)?, zone).ok();
            Some(next_hour.map_or(after_wait, |hour| after_wait.min(hour)))
        })
        .unwrap_or(now);
    let today = to_local(now, zone).ok()?.date();
    let missed = || {
        let hour = schedule.on(today.previous_day()?, zone).ok()?;
        let was_on = stored
            .enabled_since
            .is_some_and(|since| since <= unix_ms(hour) || since > unix_ms(now));
        (was_on && stored.passed_over != Some(unix_ms(hour)) && !succeeded_since(stored, hour, now))
            .then_some(())
    };
    let mut day = today;
    for _ in 0..=DAYS_KEPT {
        if !stored.days.contains(&day.to_string())
            && let Ok(at) = schedule.on(day, zone)
        {
            let at = if day == today && missed().is_some() {
                now
            } else {
                at.max(now)
            };
            return Some(at.max(retry));
        }
        day = day.next_day()?;
    }
    None
}

/// The hour of today to give up ([`Stored::passed_over`]): passed now, on a date served before it.
fn hour_to_pass_over(
    settings: &BackupSettings,
    stored: &Stored,
    now: OffsetDateTime,
    zone: &dyn Zone,
) -> Option<i64> {
    let today = to_local(now, zone).ok()?.date();
    let hour = schedule(settings)?.on(today, zone).ok()?;
    (settings.enabled
        && hour <= now
        && stored.days.contains(&today.to_string())
        && !succeeded_since(stored, hour, now)
        && stored.passed_over != Some(unix_ms(hour)))
    .then(|| unix_ms(hour))
}

fn unix_ms(at: OffsetDateTime) -> i64 {
    i64::try_from(at.unix_timestamp_nanos() / 1_000_000).unwrap_or(i64::MAX)
}

fn instant(ms: i64) -> Option<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000).ok()
}

/// RFC 3339 in UTC, to the second.
fn text(at: OffsetDateTime) -> Option<String> {
    let at = at.to_offset(time::UtcOffset::UTC);
    at.replace_nanosecond(0).ok()?.format(&Rfc3339).ok()
}

fn read_state(data_dir: &Path) -> Stored {
    match std::fs::read(data_dir.join(STATE_FILE)) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            tracing::warn!(%error, "{STATE_FILE} is unreadable and starts again");
            Stored::default()
        }),
        Err(error) => {
            if error.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(%error, "{STATE_FILE} cannot be read");
            }
            Stored::default()
        }
    }
}

/// When the last automatic backup of the home at `data_dir` succeeded, for health.
pub(crate) fn last_success(data_dir: &Path) -> Option<String> {
    text(instant(read_state(data_dir).last_success?)?)
}

/// The nightly backups of one home.
pub struct AutoBackups {
    dirs: Arc<AssistantDirs>,
    engine: Engine,
    /// Shared with the page: one backup is written or deleted at a time.
    busy: Arc<Semaphore>,
    /// Read from the file at first use, then the authority: a full disk may refuse the file.
    stored: Mutex<Option<Stored>>,
    /// Since when a silence long enough to be told has been seen.
    silent_since: Mutex<Option<i64>>,
}

impl AutoBackups {
    pub(crate) fn new(dirs: Arc<AssistantDirs>, engine: Engine, busy: Arc<Semaphore>) -> Self {
        Self {
            dirs,
            engine,
            busy,
            stored: Mutex::new(None),
            silent_since: Mutex::new(None),
        }
    }

    fn now(&self) -> OffsetDateTime {
        instant(self.engine.current_time_ms()).unwrap_or(OffsetDateTime::UNIX_EPOCH)
    }

    fn lock(&self) -> MutexGuard<'_, Option<Stored>> {
        self.stored.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A copy of the state, read from the file the first time.
    fn stored(&self) -> Stored {
        self.lock()
            .get_or_insert_with(|| {
                let mut stored = read_state(&self.dirs.data_dir);
                stored.settle_interrupted(&self.dirs);
                // The file may have been lost: the folder tells the dates it holds.
                for day in backup::automatic_days(&self.dirs) {
                    if !stored.days.contains(&day) {
                        stored.days.push(day);
                    }
                }
                stored
            })
            .clone()
    }

    /// Changes the state and saves it. Only the one look going on calls it.
    fn change(&self, change: impl FnOnce(&mut Stored)) {
        let mut stored = self.stored();
        change(&mut stored);
        let written = serde_json::to_vec_pretty(&stored)
            .map_err(|error| error.to_string())
            .and_then(|bytes| write_private(&self.dirs.data_dir.join(STATE_FILE), &bytes));
        if let Err(error) = written {
            tracing::warn!(%error, "the automatic backups' state is not saved");
        }
        *self.lock() = Some(stored);
    }

    /// Whether an attempt is due now; takes note on the way of backups turned on or off, and of an
    /// hour given up.
    fn due(&self) -> bool {
        let settings = match read_backups(&self.dirs.config_dir) {
            Ok((settings, _)) => settings,
            Err(error) => {
                tracing::warn!(%error, "no automatic backup while the settings cannot be read");
                return false;
            }
        };
        let now = self.now();
        if settings.enabled != self.stored().enabled_since.is_some() {
            self.change(|stored| {
                stored.enabled_since = settings.enabled.then(|| unix_ms(now));
                stored.failures = 0;
            });
        }
        let zone = self.engine.owner_zone().1;
        if let Some(hour) = hour_to_pass_over(&settings, &self.stored(), now, zone) {
            self.change(|stored| stored.passed_over = Some(hour));
        }
        next_attempt(&settings, &self.stored(), now, zone).is_some_and(|next| next <= now)
    }

    /// Writes the backup due now, if one still is, then deletes the oldest automatic ones.
    /// Called under the permit.
    fn attempt(&self) {
        if self.stored().running.is_some() {
            // The attempt before this one ended without a word: its thread panicked.
            self.change(|stored| stored.settle_interrupted(&self.dirs));
        }
        if !self.due() {
            return;
        }
        let now = self.now();
        let Ok(local) = to_local(now, self.engine.owner_zone().1) else {
            return;
        };
        let (at, day) = (unix_ms(now), local.date().to_string());
        self.change(|stored| {
            stored.running = Some(Attempt {
                at,
                day: day.clone(),
            });
        });
        let written = match backup::create_automatic_backup(&self.dirs, now, &day) {
            Ok(written) => written,
            Err(error) => {
                tracing::warn!(%error, "the automatic backup failed");
                let reason = match &error {
                    PageBackupError::Space { .. } => "insufficient_space",
                    PageBackupError::Location(_) => "backup_location",
                    PageBackupError::Failed(_) => "failed",
                };
                self.change(|stored| stored.failed(at, reason, error.to_string()));
                return;
            }
        };
        self.change(|stored| stored.succeeded(at, day));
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

    /// What the page shows.
    pub(crate) fn view(&self) -> Result<AdminAutomaticBackups, String> {
        let (settings, revision) = read_backups(&self.dirs.config_dir)?;
        let stored = self.stored();
        let zone = self.engine.owner_zone().1;
        let next = next_attempt(&settings, &stored, self.now(), zone).and_then(text);
        let shown = |ms: i64| instant(ms).and_then(text);
        Ok(AdminAutomaticBackups {
            revision,
            enabled: settings.enabled,
            at: settings.at,
            keep: settings.keep,
            running: stored.running.is_some(),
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

    /// The problem to tell the owner now, with the key that makes it told once until the next
    /// success. The line names no path.
    pub(crate) fn problem(&self) -> Option<(String, String)> {
        let stored = self.stored();
        let since = stored.enabled_since?;
        let now = self.engine.current_time_ms();
        let last = stored.last_success.map_or(since, |at| at.max(since));
        let silent = now.saturating_sub(last) >= SILENCE_MS;
        let silence_told = {
            let mut seen = self
                .silent_since
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *seen = silent.then(|| seen.unwrap_or(now));
            seen.is_some_and(|at| now.saturating_sub(at) >= SILENCE_SEEN_MS)
        };
        let what = if stored.failures >= TOLD_FAILURES {
            let reason = stored.last_failure.as_ref().map(|failure| &*failure.reason);
            format!(
                "{} échecs de suite ({})",
                stored.failures,
                reason_french(reason.unwrap_or_default())
            )
        } else if silence_told {
            "aucune réussie depuis 3 jours".to_owned()
        } else {
            return None;
        };
        let last = stored
            .last_success
            .and_then(instant)
            .and_then(|at| to_local(at, self.engine.owner_zone().1).ok())
            .map_or_else(
                || "aucune n’a encore réussi".to_owned(),
                |at| {
                    format!(
                        "dernière réussie le {:02}/{:02}/{} à {:02}:{:02}",
                        at.day(),
                        u8::from(at.month()),
                        at.year(),
                        at.hour(),
                        at.minute()
                    )
                },
            );
        Some((
            format!("backup:{since}:{}", stored.last_success.unwrap_or(0)),
            format!(
                "Sauvegardes automatiques : {what} ; {last}. Voir Administration › Réglages › Sauvegardes."
            ),
        ))
    }
}

fn reason_french(reason: &str) -> &'static str {
    match reason {
        "insufficient_space" => "espace disque insuffisant",
        "backup_location" => "dossier des sauvegardes inutilisable",
        "interrupted" => "Bosco s’est arrêté pendant l’écriture",
        _ => "erreur pendant la copie",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> (tempfile::TempDir, Arc<AssistantDirs>, Engine) {
        let root = tempfile::tempdir().unwrap();
        let dirs = Arc::new(AssistantDirs::under(root.path()).unwrap());
        dirs.create().unwrap();
        let engine = Engine::open(dirs.engine_db()).unwrap();
        (root, dirs, engine)
    }

    // Given a state left by a process that stopped during an attempt, with a folder without a
    //   manifest, then with the complete backup
    // When another process reads it
    // Then the first is a failure tried again an hour after it began, whose remains are removed
    //   by the next attempt; the second counts as the success it was
    #[tokio::test]
    async fn an_attempt_cut_off_by_a_stop_is_settled_at_the_next_start() {
        let (root, dirs, engine) = home();
        let backups =
            || AutoBackups::new(dirs.clone(), engine.clone(), Arc::new(Semaphore::new(1)));
        let now = engine.current_time_ms();
        let attempt = |at: i64, day: &str| Attempt {
            at,
            day: day.to_owned(),
        };
        backups().change(|stored| {
            stored.enabled_since = Some(now);
            stored.running = Some(attempt(now, "2026-12-01"));
        });
        let remains = root
            .path()
            .join("backups/backup-auto-20261201-020000-ABCDEF");
        std::fs::create_dir_all(remains.join("config")).unwrap();

        let second = backups();
        let stored = second.stored();
        assert_eq!(stored.failures, 1);
        assert_eq!(stored.last_failure.unwrap().reason, "interrupted");
        assert!(!second.due(), "not again at once, whatever restarts");
        let written =
            backup::create_automatic_backup(&dirs, OffsetDateTime::now_utc(), "2026-12-02")
                .unwrap();
        assert!(!remains.exists() && written.directory.exists());

        second.change(|stored| stored.running = Some(attempt(now, "2026-12-02")));
        let stored = backups().stored();
        assert_eq!((stored.failures, stored.last_success), (0, Some(now)));
        assert_eq!(stored.days, ["2026-12-02"]);
    }

    // Given a home whose state file was lost, with today's backup in the folder
    // When the host starts
    // Then that date still counts as served
    #[tokio::test]
    async fn the_folder_tells_the_dates_a_lost_state_forgot() {
        let (_root, dirs, engine) = home();
        backup::create_automatic_backup(&dirs, OffsetDateTime::now_utc(), "2026-12-02").unwrap();
        std::fs::write(dirs.data_dir.join(STATE_FILE), "{").unwrap();
        let backups = AutoBackups::new(dirs, engine, Arc::new(Semaphore::new(1)));
        assert_eq!(backups.stored().days, ["2026-12-02"]);
    }
}
