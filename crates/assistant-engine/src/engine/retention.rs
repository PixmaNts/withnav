//! The retention purge as the host runs it: the setting the owner edits, and the worker that
//! erases the detail of finished runs once they are old enough (docs/adr/0035-run-retention.md).

use std::time::Duration;

use assistant_api::admin::{AdminRetention, AdminRetentionPurge, AdminRetentionWrite};
use assistant_api::web::Diagnostic;

use super::{Engine, EngineError};
use crate::settings::Retention;
use crate::store::retention::RetentionWrite;
use crate::store::views::instant_text;

/// How long after a purge the next one starts.
const PERIOD: Duration = Duration::from_secs(24 * 60 * 60);
/// The longest the worker sleeps between two looks at the clock, so a machine that slept or
/// whose clock was set is noticed; also how soon a failed purge is tried again.
const MAX_SLEEP: Duration = Duration::from_secs(60 * 60);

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
                at: instant_text(at),
                runs,
            }),
            erased_runs: record.erased_runs,
        })
    }

    /// Save the retention setting at the revision the owner read; the purge applies it at once.
    pub async fn save_retention(
        &self,
        write: &AdminRetentionWrite,
    ) -> Result<RetentionSaved, EngineError> {
        let retention = Retention {
            enabled: write.enabled,
            days: write.days,
        };
        if !retention.is_valid() {
            return Ok(RetentionSaved::Refused(vec![Diagnostic {
                code: "invalid".into(),
                path: "/days".into(),
                step_id: None,
                message: format!(
                    "days must be an integer from {} to {}",
                    Retention::DAYS.start(),
                    Retention::DAYS.end()
                ),
            }]));
        }
        Ok(
            match self
                .store
                .write_retention(
                    write.revision,
                    retention,
                    write.confirmed_runs,
                    "owner".into(),
                    self.clock.clone(),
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

    /// Erase the detail of every finished run old enough now, a few runs per transaction, and
    /// record the purge. Returns how many runs this call erased. Stopped at any point, it is
    /// taken up again by the next call; run again, it finds nothing left to do.
    pub async fn purge_finished_runs(&self) -> Result<u64, EngineError> {
        self.store.date_ended_runs(self.clock.clone()).await?;
        let mut erased = 0;
        let mut after = None;
        loop {
            let batch = self.store.erasable_runs(self.now_ms(), after)?;
            let Some(last) = batch.last().cloned() else {
                break;
            };
            after = Some(last);
            erased += self.store.erase_runs(batch, self.clock.clone()).await?;
        }
        self.store.finish_retention_pass(self.clock.clone()).await?;
        if !self.store.truncate_wal().await? {
            tracing::warn!("the write-ahead log is in use; the next purge empties it");
        }
        Ok(erased)
    }

    /// Purges at once, then once a day and whenever the setting is saved, until the task running
    /// it is dropped. A failed purge is logged and tried again within the hour.
    pub async fn run_retention(self) {
        loop {
            let saved = self.retention.notified();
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
                        MAX_SLEEP
                    }
                };
            tokio::pin!(saved);
            loop {
                let now = self.clock.now();
                if now >= next || next > now + PERIOD {
                    break;
                }
                tokio::select! {
                    () = self.clock.wait_until(next.min(now + MAX_SLEEP)) => {}
                    () = &mut saved => break,
                }
            }
        }
    }
}
