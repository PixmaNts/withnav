//! The retention purge as the host runs it: the setting the owner edits, and the worker that
//! erases the detail of finished runs once they are old enough (docs/adr/0035-run-retention.md).

use assistant_core::time::instant;
use std::time::Duration;

use assistant_api::admin::{
    AdminRetention, AdminRetentionPurge, AdminRetentionSuspension, AdminRetentionWrite,
};
use assistant_api::web::Diagnostic;

use super::{Engine, EngineError};
use crate::settings::Retention;
use crate::store::retention::RetentionWrite;

/// How long after a purge the next one starts.
const PERIOD: Duration = Duration::from_secs(24 * 60 * 60);
/// How soon a failed purge is tried again.
const RETRY: Duration = Duration::from_secs(60 * 60);
/// How often the clock is read and its date recorded while the engine runs.
const LOOK: Duration = Duration::from_secs(10 * 60);

/// What confirming the machine's date did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClockConfirmed {
    /// The date is believed and the purge goes on.
    Resumed(AdminRetention),
    /// The clock is no longer at the date the owner saw: nothing changed.
    Moved,
    /// Not an RFC 3339 instant.
    Unreadable,
}

/// What saving the retention setting did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RetentionSaved {
    /// Saved: the purge follows it from now on.
    Applied(AdminRetention),
    /// Another save came first; the state as it is now.
    Stale(AdminRetention),
    /// The setting would erase the detail of this many runs at once, more than the owner
    /// confirmed: nothing was saved.
    Unconfirmed(u64),
    /// A value out of bounds, with one diagnostic.
    Refused(Vec<Diagnostic>),
}

impl Engine {
    /// The retention setting, the last purge and how many runs lost their detail so far.
    pub fn retention(&self) -> Result<AdminRetention, EngineError> {
        let record = self.store.retention()?;
        Ok(AdminRetention {
            revision: record.stored.revision,
            enabled: record.stored.retention.enabled,
            days: record.stored.retention.days,
            last_purge: record.last.map(|(at, runs)| AdminRetentionPurge {
                at: instant::text_or_empty(at),
                runs,
            }),
            erased_runs: record.erased_runs,
            suspended: record
                .suspension
                .map(|suspension| AdminRetentionSuspension {
                    since: instant::text_or_empty(suspension.since),
                    trusted_at: instant::text_or_empty(suspension.trusted_at),
                    clock_at: instant::text_or_empty(self.now_ms()),
                }),
        })
    }

    /// Every value of `write` the save would refuse.
    pub fn check_retention(write: &AdminRetentionWrite) -> Vec<Diagnostic> {
        let retention = Retention {
            enabled: write.enabled,
            days: write.days,
        };
        if retention.is_valid() {
            return Vec::new();
        }
        vec![Diagnostic {
            code: "invalid".into(),
            path: "/days".into(),
            step_id: None,
            message: format!(
                "days must be an integer from {} to {}",
                Retention::DAYS.start(),
                Retention::DAYS.end()
            ),
        }]
    }

    /// How many finished runs would lose their detail now if it were kept `days` days.
    pub fn retention_would_erase(&self, days: u64) -> Result<u64, EngineError> {
        let retention = Retention {
            enabled: true,
            days,
        };
        Ok(self.store.would_erase(retention, self.now_ms())?)
    }

    /// Save the retention setting at the revision the owner read; the purge applies it at once.
    pub async fn save_retention(
        &self,
        write: &AdminRetentionWrite,
    ) -> Result<RetentionSaved, EngineError> {
        let errors = Self::check_retention(write);
        if !errors.is_empty() {
            return Ok(RetentionSaved::Refused(errors));
        }
        let retention = Retention {
            enabled: write.enabled,
            days: write.days,
        };
        Ok(
            match self
                .store
                .write_retention(
                    write.revision,
                    retention,
                    write.confirmed_runs,
                    "owner".into(),
                    self.clock_watch.clone(),
                )
                .await?
            {
                RetentionWrite::Applied => {
                    self.retention.notify_one();
                    RetentionSaved::Applied(self.retention()?)
                }
                RetentionWrite::Stale => RetentionSaved::Stale(self.retention()?),
                RetentionWrite::Unconfirmed(runs) => RetentionSaved::Unconfirmed(runs),
            },
        )
    }

    /// The owner confirms the machine's date he was shown (`suspended.clock_at`): the purge
    /// resumes at once, unless the clock moved by more than an hour since.
    pub async fn confirm_clock(&self, seen: &str) -> Result<ClockConfirmed, EngineError> {
        let Some(seen) = assistant_core::input::instant_ms(seen) else {
            return Ok(ClockConfirmed::Unreadable);
        };
        if !self
            .store
            .confirm_clock(seen, self.clock_watch.clone())
            .await?
        {
            return Ok(ClockConfirmed::Moved);
        }
        self.retention.notify_one();
        Ok(ClockConfirmed::Resumed(self.retention()?))
    }

    /// Erase the detail of every finished run old enough now, a few runs per transaction, and
    /// record the purge. Returns how many runs this call erased. Stopped at any point, it is
    /// taken up again by the next call; run again, it finds nothing left to do. While the
    /// machine's date cannot be believed it erases nothing.
    pub async fn purge_finished_runs(&self) -> Result<u64, EngineError> {
        let watch = &self.clock_watch;
        let Some(now) = self.store.date_ended_runs(watch.clone()).await? else {
            return Ok(0);
        };
        let mut erased = 0;
        let mut after = None;
        loop {
            let batch = self.store.erasable_runs(now, after)?;
            let Some(last) = batch.last().cloned() else {
                break;
            };
            after = Some(last);
            let Some(runs) = self.store.erase_runs(batch, watch.clone()).await? else {
                return Ok(erased);
            };
            erased += runs;
        }
        self.store.finish_retention_pass(watch.clone()).await?;
        if !self.store.truncate_wal().await? {
            tracing::warn!("the write-ahead log is in use; the next purge empties it");
        }
        Ok(erased)
    }

    /// Purges at once, then once a day, whenever the setting is saved and when the machine's
    /// date is believed again, until the task running it is dropped. The clock is read every ten
    /// minutes meanwhile. A failed purge is logged and tried again within the hour.
    pub async fn run_retention(self) {
        loop {
            let saved = self.retention.notified();
            tokio::pin!(saved);
            let next = self.clock.now()
                + match self.purge_finished_runs().await {
                    Ok(erased) => {
                        if erased > 0 {
                            tracing::info!(erased, "erased the detail of finished runs");
                        }
                        PERIOD
                    }
                    Err(error) => {
                        tracing::error!(%error, "erasing the detail of finished runs failed");
                        RETRY
                    }
                };
            let mut believed = self.clock_believed(true).await;
            while !believed || self.clock.now() < next {
                let look = self.clock.monotonic_now() + LOOK;
                tokio::select! {
                    () = self.clock.wait_until_monotonic(look) => {}
                    () = &mut saved => break,
                }
                let before = believed;
                believed = self.clock_believed(before).await;
                if believed && !before {
                    break;
                }
            }
        }
    }

    /// Read the clock for the purge; what it was, `before`, when it could not be recorded.
    async fn clock_believed(&self, before: bool) -> bool {
        match self.store.observe_clock(self.clock_watch.clone()).await {
            Ok(believed) => {
                if before && !believed {
                    tracing::warn!(
                        "the machine's date moved unexpectedly: nothing is erased until it is confirmed or stays consistent for a day"
                    );
                }
                believed
            }
            Err(error) => {
                tracing::error!(%error, "recording the clock for the purge failed");
                before
            }
        }
    }
}
