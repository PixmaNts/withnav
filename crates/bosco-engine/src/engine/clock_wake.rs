//! The clock worker: it admits each approved workflow's occurrences as they come due, and a
//! driver of its own runs what was admitted, so a slow run never delays the next admission.
//! [`Engine::run_workers`] starts it. It drives only the clock's runs: an owner's note, a
//! reminder or a scheduled task is never run here.
//!
//! What a scan admits is [`crate::store::clock::Pending::due`]: the occurrences after the last
//! one handled. An instant that passed, or a schedule's occurrences missed, while the host was
//! off are caught up when it comes back, with their own time: the event's id is the receipt, so a
//! second worker, a second start or a second scan admits nothing twice. While the workflow is not
//! enabled at the version that names them, its persona is paused, or the owner paused it, nothing
//! is admitted and nothing is forgotten.

use bosco_core::input::Admission;

use super::{Engine, EngineError};
use crate::store::clock::Pending;
use crate::workers::drive;

impl Engine {
    /// Installs the clock source and the `clock.once@1` and `clock.cron@1` kinds if absent: a
    /// proposal reads both before it is checked.
    pub(crate) async fn install_clock(&self) -> Result<(), EngineError> {
        let kinds = crate::clock::kind_definitions().map_err(EngineError::Store)?;
        Ok(self.store.install_clock(kinds).await?)
    }

    /// Admits every occurrence due at `cutoff` for the workflows that take them now; returns
    /// whether a run was admitted.
    pub(crate) async fn admit_due_clocks(&self, cutoff: i64) -> Result<bool, EngineError> {
        self.install_clock().await?;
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
            let clock = self.clock.clone();
            match self.store.admit_clock(pending, occurrence, clock).await {
                Ok(Admission::Admitted { .. }) => admitted = true,
                Ok(Admission::Duplicate { .. }) => {}
                // The daily cap skipped it, recorded by the admission transaction: the next
                // one is judged alone.
                Ok(Admission::Invalid { errors })
                    if errors
                        .iter()
                        .any(|error| error == crate::store::limits::RUNS_PER_DAY_REACHED) => {}
                // Not enabled at that version, or paused: the rest waits.
                Ok(Admission::Invalid { .. }) => break,
                Ok(outcome) => {
                    tracing::warn!(%workflow, ?outcome, "a clock occurrence was not admitted");
                    break;
                }
                Err(error) => {
                    tracing::error!(%workflow, %error, "admitting a clock occurrence failed");
                    break;
                }
            }
        }
        Ok(admitted)
    }

    /// Drives the clock's runs, those left queued or claimed by a stopped process included;
    /// returns how many finished.
    pub(crate) async fn drive_clocks(&self) -> Result<u64, EngineError> {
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

    /// Admits what is due and wakes the driver; returns the first instant still ahead at this
    /// scan's start. One reached while it admits is not counted as seen; one a workflow does not
    /// take is left to the next scan, a minute later at most, never retried in a loop.
    async fn scan_clocks(&self) -> Result<Option<i64>, EngineError> {
        let cutoff = self.clock_now_ms()?;
        if self.admit_due_clocks(cutoff).await? {
            self.clock_drive.notify_one();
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
        let admit = async {
            loop {
                let next = self.scan_clocks().await.unwrap_or_else(|error| {
                    tracing::error!(%error, "waking the clock's workflows failed");
                    None
                });
                self.sleep_until_due(next, self.clocks.notified()).await;
            }
        };
        let drive = async {
            loop {
                // Taken before the drain: an admission that commits while it drives is driven
                // next. A run whose claim expired is resumed within a minute.
                let admitted = self.clock_drive.notified();
                if let Err(error) = self.drive_clocks().await {
                    tracing::error!(%error, "driving the clock's runs failed");
                }
                self.sleep_until_due(None, admitted).await;
            }
        };
        tokio::join!(admit, drive);
    }
}
