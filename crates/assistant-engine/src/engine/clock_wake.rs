//! The clock worker: it admits each approved workflow's instant once it has come, then drives
//! the runs it started. The host runs [`Engine::run_clock`] for as long as it serves; it sleeps
//! until the next instant waiting, a card is answered, or a minute has passed, so a changed
//! wall clock is noticed. It drives only the clock's runs: an owner's note or a demonstration
//! invoice is never run here, and the timers and missions have workers of their own.
//!
//! An instant that passed while the host was off is admitted once when it comes back, with its
//! own time: the event's id is the receipt, so a second worker, a second start or a second wake
//! finds it there and admits nothing. While the workflow is not enabled at the version that
//! names the instant, or its persona is paused, nothing is admitted: the same instant of the
//! same version is admitted once that changes, never another version's.

use std::time::{Duration, SystemTime};

use assistant_api::input::Admission;

use super::{Engine, EngineError};
use crate::workers::drive;

/// The longest the worker sleeps between two readings of the instants waiting.
const MAX_SLEEP: Duration = Duration::from_secs(60);

/// `at`, an RFC 3339 instant, in Unix milliseconds.
fn instant_ms(at: &str) -> Option<i64> {
    let instant =
        time::OffsetDateTime::parse(at, &time::format_description::well_known::Rfc3339).ok()?;
    i64::try_from(instant.unix_timestamp_nanos() / 1_000_000).ok()
}

impl Engine {
    /// Installs the clock source and the `clock.once@1` kind if absent.
    pub(crate) async fn install_clock(&self) -> Result<(), EngineError> {
        let kind = crate::clock::kind_definition().map_err(EngineError::Store)?;
        Ok(self.store.install_clock(kind).await?)
    }

    /// Admits every instant that has come, for the workflows that take it now, then drives the
    /// clock's runs, those left queued or claimed by a stopped process included; returns how
    /// many runs finished.
    pub async fn wake_due_clocks(&self) -> Result<u64, EngineError> {
        self.install_clock().await?;
        let now = crate::run::clock_ms(self.clock.as_ref())
            .map_err(|error| EngineError::Store(format!("run: {error:?}")))?;
        for pending in self.store.pending_clock()? {
            let Some(due) = instant_ms(&pending.at).filter(|due| *due <= now) else {
                continue;
            };
            let workflow = pending.workflow.clone();
            match self
                .store
                .admit_clock(pending, due, self.clock.clone())
                .await
            {
                Ok(Admission::Admitted { .. } | Admission::Duplicate { .. }) => {}
                // Not enabled at that version, or its persona paused: the instant waits.
                Ok(Admission::Invalid { .. }) => {}
                Ok(other) => {
                    tracing::warn!(workflow, outcome = ?other, "a clock instant was not admitted");
                }
                Err(error) => {
                    tracing::error!(workflow, %error, "admitting a clock instant failed");
                }
            }
        }
        drive::drain(
            &self.store,
            self.clock.clone(),
            self.ports(),
            &drive::CLOCK_SOURCES,
            None,
            None,
        )
        .await
    }

    /// When the next instant still ahead comes, if one waits.
    fn next_clock(&self, now: i64) -> Result<Option<i64>, EngineError> {
        Ok(self
            .store
            .pending_clock()?
            .iter()
            .filter_map(|pending| instant_ms(&pending.at))
            .filter(|due| *due > now)
            .min())
    }

    /// Wakes every approved workflow at its instant, for as long as the host serves.
    pub async fn run_clock(self) {
        loop {
            if let Err(error) = self.wake_due_clocks().await {
                tracing::error!(%error, "waking the clock's workflows failed");
            }
            let now = self.clock.now();
            let now_ms = now
                .duration_since(SystemTime::UNIX_EPOCH)
                .ok()
                .and_then(|d| i64::try_from(d.as_millis()).ok())
                .unwrap_or(0);
            let next = match self.next_clock(now_ms) {
                Ok(Some(ms)) => SystemTime::UNIX_EPOCH + Duration::from_millis(ms.unsigned_abs()),
                Ok(None) => now + MAX_SLEEP,
                Err(error) => {
                    tracing::error!(%error, "reading the next clock instant failed");
                    now + MAX_SLEEP
                }
            };
            let wake = next.min(now + MAX_SLEEP);
            let changed = self.clocks.notified();
            tokio::select! {
                () = self.clock.wait_until(wake) => {}
                () = changed => {}
            }
        }
    }
}
