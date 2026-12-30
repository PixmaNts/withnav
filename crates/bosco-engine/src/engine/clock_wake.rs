//! The clock worker: it admits each approved workflow's occurrences as they come due, and leaves
//! their runs to [`Engine::run_event_runs`], so a slow run never delays the next admission.
//!
//! What a scan admits is [`crate::store::clock::Pending::due`]: the occurrences after the last
//! one handled. An instant that passed, or a schedule's occurrences missed, while the host was
//! off are caught up when it comes back, with their own time: the event's id is the receipt, so a
//! second worker, a second start or a second scan admits nothing twice. While the workflow is not
//! enabled at the version that names them, its persona is paused, or the owner paused it, nothing
//! is admitted and nothing is forgotten.

use super::{Engine, EngineError};
use crate::store::clock::{Occurrence, Pending};

impl Engine {
    /// Admits every occurrence due at `cutoff` for the workflows that take them now; returns
    /// whether a run was admitted.
    pub(crate) async fn admit_due_clocks(&self, cutoff: i64) -> Result<bool, EngineError> {
        let mut admitted = false;
        for pending in self.store.pending_clock()? {
            admitted |= self.admit_pending(&pending, cutoff).await?;
        }
        Ok(admitted)
    }

    async fn admit_pending(&self, pending: &Pending, cutoff: i64) -> Result<bool, EngineError> {
        let (workflow, version) = (&pending.workflow, pending.version);
        let due = pending.due(cutoff);
        if due.missed > 1 {
            tracing::info!(
                %workflow,
                version,
                missed = due.missed,
                runs = due.runs.len(),
                overflow = due.overflow,
                "occurrences were missed"
            );
        }
        if due.runs.is_empty() && due.missed > 0 {
            self.store
                .skip_clock_window(workflow.clone(), version, cutoff)
                .await?;
        }
        let mut admitted = false;
        for occurrence in due.runs {
            match self.store.admit_clock(pending, occurrence, cutoff).await {
                Ok(Occurrence::Admitted) => admitted = true,
                Ok(Occurrence::Passed) => {}
                Ok(Occurrence::Waits) => break,
                Err(error) => {
                    tracing::error!(%workflow, %error, "admitting a clock occurrence failed");
                    break;
                }
            }
        }
        Ok(admitted)
    }

    /// Admits what is due and wakes the driver; returns the first instant still ahead at this
    /// scan's start. One reached while it admits is not counted as seen; one a workflow does not
    /// take is left to the next scan, a minute later at most, never retried in a loop.
    async fn scan_clocks(&self) -> Result<Option<i64>, EngineError> {
        let cutoff = self.clock_now_ms()?;
        if self.admit_due_clocks(cutoff).await? {
            self.store.runs_changed.notify_one();
        }
        let pending = self.store.pending_clock()?;
        Ok(pending
            .iter()
            .filter_map(|pending| pending.timing.next_after(cutoff))
            .min())
    }

    /// Wakes every approved clock workflow at each of its instants, for as long as the host
    /// serves.
    pub(crate) async fn run_clock(self) {
        loop {
            let next = self.scan_clocks().await.unwrap_or_else(|error| {
                tracing::error!(%error, "waking the clock's workflows failed");
                None
            });
            self.sleep_until_due(next, self.clocks.notified()).await;
        }
    }
}
