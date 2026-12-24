//! The clock worker: it admits each approved workflow's instant once it has come, then drives
//! the runs it started. The host runs [`Engine::run_clock`] for as long as it serves; it sleeps
//! until the next instant waiting, a card is answered, or a minute has passed, so a changed
//! wall clock is noticed. It drives only the clock's runs: an owner's note or a demonstration
//! invoice is never run here, and the timers and missions have workers of their own.
//!
//! An instant that passed while the host was off is admitted once when it comes back, with its
//! own time: the event's id is the receipt, so a second worker, a second start or a second wake
//! finds it there and admits nothing. While the workflow is not enabled at the version that
//! names the instant, its persona is paused, or the owner paused the workflow, nothing is
//! admitted: the same instant of the same version is admitted once that changes, never another
//! version's.

use std::time::{Duration, SystemTime};

use assistant_api::input::Admission;
use assistant_core::input::instant_ms;

use super::{Engine, EngineError};
use crate::workers::drive;

/// The longest the worker sleeps between two readings of the instants waiting.
const MAX_SLEEP: Duration = Duration::from_secs(60);

impl Engine {
    /// Installs the clock sources and the `clock.once@1` and `clock.cron@1` kinds if absent.
    pub(crate) async fn install_clock(&self) -> Result<(), EngineError> {
        let kind = crate::clock::kind_definition().map_err(EngineError::Store)?;
        self.store.install_clock(kind).await?;
        // The recurring clock's kind is approved wherever the one-shot's is: a proposal reads
        // both before it is checked.
        self.install_cron().await
    }

    /// Admits every instant that has come, for the workflows that take it now, then drives the
    /// clock's runs, those left queued or claimed by a stopped process included; returns how
    /// many runs finished.
    pub async fn wake_due_clocks(&self) -> Result<u64, EngineError> {
        let now = self.clock_now_ms()?;
        self.wake_due(now).await
    }

    /// [`Engine::wake_due_clocks`] for the instants due at `cutoff`, the time its scan began.
    async fn wake_due(&self, cutoff: i64) -> Result<u64, EngineError> {
        self.install_clock().await?;
        for pending in self.store.pending_clock()? {
            let Some(due) = instant_ms(&pending.at).filter(|due| *due <= cutoff) else {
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
            &self.rules(),
            None,
            None,
        )
        .await
    }

    /// The engine clock's time in Unix milliseconds.
    pub(super) fn clock_now_ms(&self) -> Result<i64, EngineError> {
        crate::run::clock_ms(self.clock.as_ref())
            .map_err(|error| EngineError::Store(format!("run: {error:?}")))
    }

    /// The first instant waiting that was still ahead at `cutoff`, if one waits. One already
    /// due at `cutoff` was tried in that scan; it is left to the next reading, a minute later at
    /// most, so a workflow paused, disabled or whose admission failed is not retried in a loop.
    /// One due since `cutoff`, while the scan drove runs, is next however late it now is.
    fn next_clock(&self, cutoff: i64) -> Result<Option<i64>, EngineError> {
        Ok(self
            .store
            .pending_clock()?
            .iter()
            .filter_map(|pending| instant_ms(&pending.at))
            .filter(|due| *due > cutoff)
            .min())
    }

    /// Wakes every approved workflow at its instant, for as long as the host serves.
    pub async fn run_clock(self) {
        loop {
            // The scan's start is its cutoff: an instant reached while it drives a slow run is
            // not counted as seen.
            let cutoff = match self.clock_now_ms() {
                Ok(cutoff) => {
                    if let Err(error) = self.wake_due(cutoff).await {
                        tracing::error!(%error, "waking the clock's workflows failed");
                    }
                    Some(cutoff)
                }
                Err(error) => {
                    tracing::error!(%error, "reading the clock failed");
                    None
                }
            };
            let now = self.clock.now();
            let next = match cutoff.map(|cutoff| self.next_clock(cutoff)) {
                Some(Ok(Some(ms))) => {
                    SystemTime::UNIX_EPOCH + Duration::from_millis(ms.unsigned_abs())
                }
                Some(Ok(None)) | None => now + MAX_SLEEP,
                Some(Err(error)) => {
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
