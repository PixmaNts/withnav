//! The recurring clock worker: it admits each approved cron workflow's occurrences as they come
//! due, and a driver of its own runs what was admitted. The host runs [`Engine::run_cron`] for
//! as long as it serves; it sleeps until the next occurrence of any schedule, a card is
//! answered, or a minute has passed, so a changed wall clock is noticed. It drives only these
//! runs: an owner's note, a one-shot instant, a reminder or a mission is never run here.
//!
//! What a scan admits for one schedule is [`assistant_core::time::cron::Cron::due`]: the
//! occurrences after the last one handled. That last one is the greatest of the version's
//! receipts (the ids of the events already admitted), the approval of the version, and the
//! private skipped-window cursor. Within one process it also includes the previous scan. While
//! the workflow is not enabled at the version that names the occurrences, its persona is paused,
//! or the owner paused the workflow, nothing is admitted and nothing is forgotten: they are
//! admitted, by the workflow's catch-up policy, once that changes. The occurrence's id is the receipt, so a second worker,
//! a second start or a second scan admits nothing twice.

use std::time::Duration;

use assistant_api::input::Admission;
use assistant_core::time::cron::{Schedule, occurrence_text, policy_name};
use assistant_core::time::schedule::CatchUp;
use serde_json::Value;
use time::OffsetDateTime;

use super::{Engine, EngineError};
use crate::store::cron::PendingCron;
use crate::workers::drive;

/// The longest the worker sleeps between two readings of the schedules.
const MAX_SLEEP: Duration = Duration::from_secs(60);

/// Aborts the task it holds when dropped, so the driver ends with the worker that started it,
/// however the worker ends (the host aborts it at shutdown).
struct StopOnDrop(tokio::task::JoinHandle<()>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn at_ms(ms: i64) -> Option<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000).ok()
}

fn ms_of(at: OffsetDateTime) -> Option<i64> {
    i64::try_from(at.unix_timestamp_nanos().div_euclid(1_000_000)).ok()
}

/// The schedule a stored cron definition names, or why this build cannot read it.
fn schedule_of(pending: &PendingCron) -> Option<Schedule> {
    let definition: Value = serde_json::from_str(&pending.definition).ok()?;
    assistant_core::definitions::validator::cron_schedule(&definition)
}

impl Engine {
    /// Installs the recurring clock's source and the `clock.cron@1` kind if absent.
    pub(crate) async fn install_cron(&self) -> Result<(), EngineError> {
        let kind = crate::cron::kind_definition().map_err(EngineError::Store)?;
        Ok(self.store.install_cron(kind).await?)
    }

    /// The last instant of `pending`'s schedule already handled at `cutoff`: nothing at or
    /// before it is waiting. A version with no receipt, no approval and no earlier scan (one no
    /// card activated) starts counting at `cutoff`.
    fn cron_since(&self, pending: &PendingCron, cutoff: i64) -> i64 {
        let key = (pending.workflow.clone(), pending.version);
        let receipt = pending
            .last_event
            .as_deref()
            .and_then(|id| crate::cron::occurrence_of(id, &pending.workflow, pending.version))
            .and_then(ms_of);
        let remembered = self
            .cron_handled
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .copied();
        [
            pending.activated_ms,
            receipt,
            pending.skipped_through_ms,
            remembered,
        ]
        .into_iter()
        .flatten()
        .max()
        .unwrap_or(cutoff)
    }

    fn cron_handled_until(&self, pending: &PendingCron, cutoff: i64) {
        self.cron_handled
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert((pending.workflow.clone(), pending.version), cutoff);
    }

    /// Admits every occurrence due at `cutoff` for the workflows that take them now; returns
    /// whether a run was admitted.
    async fn admit_due_crons(&self, cutoff: i64) -> Result<bool, EngineError> {
        self.install_clock().await?;
        let cutoff_at =
            at_ms(cutoff).ok_or_else(|| EngineError::Store("the clock is out of range".into()))?;
        let mut admitted = false;
        for pending in self.store.pending_cron()? {
            let Some(schedule) = schedule_of(&pending) else {
                tracing::error!(
                    workflow = %pending.workflow,
                    version = pending.version,
                    "a recurring workflow's schedule is not one this build reads"
                );
                continue;
            };
            let since_ms = self.cron_since(&pending, cutoff);
            let Some(since) = at_ms(since_ms) else {
                continue;
            };
            let due = match schedule
                .cron
                .due(schedule.zone, since, cutoff_at, schedule.catch_up)
            {
                Ok(due) => due,
                Err(error) => {
                    tracing::error!(workflow = %pending.workflow, ?error, "reading a schedule failed");
                    continue;
                }
            };
            if due.missed > 1 {
                let policy = policy_name(schedule.catch_up);
                if due.overflow && schedule.catch_up != CatchUp::Skip {
                    tracing::warn!(
                        workflow = %pending.workflow,
                        version = pending.version,
                        policy,
                        "more than {} occurrences were missed: one run carries the latest",
                        assistant_core::time::cron::MAX_CATCH_UP
                    );
                } else {
                    tracing::info!(
                        workflow = %pending.workflow,
                        version = pending.version,
                        policy,
                        missed = due.missed,
                        runs = due.runs.len(),
                        "occurrences were missed while the host was off"
                    );
                }
            }
            let mut taken = true;
            if schedule.catch_up == CatchUp::Skip && due.missed != 0 && due.runs.is_empty() {
                taken = self
                    .store
                    .skip_cron_window(pending.workflow.clone(), pending.version, cutoff)
                    .await?;
            }
            for occurrence in due.runs {
                let Some(due_ms) = ms_of(occurrence) else {
                    taken = false;
                    break;
                };
                match self
                    .store
                    .admit_cron(
                        pending.workflow.clone(),
                        pending.version,
                        occurrence,
                        due_ms,
                        self.clock.clone(),
                    )
                    .await
                {
                    Ok(Admission::Admitted { .. }) => admitted = true,
                    Ok(Admission::Duplicate { .. }) => {}
                    // Not enabled at that version, its persona paused or the workflow paused:
                    // the rest waits.
                    Ok(Admission::Invalid { .. }) => {
                        taken = false;
                        break;
                    }
                    Ok(other) => {
                        tracing::warn!(
                            workflow = %pending.workflow,
                            occurrence = occurrence_text(occurrence),
                            outcome = ?other,
                            "a recurring occurrence was not admitted"
                        );
                        taken = false;
                        break;
                    }
                    Err(error) => {
                        tracing::error!(
                            workflow = %pending.workflow,
                            %error,
                            "admitting a recurring occurrence failed"
                        );
                        taken = false;
                        break;
                    }
                }
            }
            if taken {
                self.cron_handled_until(&pending, cutoff);
            }
        }
        Ok(admitted)
    }

    /// Drives the recurring clock's runs, those left queued or claimed by a stopped process
    /// included; returns how many finished.
    async fn drive_crons(&self) -> Result<u64, EngineError> {
        drive::drain(
            &self.store,
            self.clock.clone(),
            self.ports(),
            &drive::CRON_SOURCES,
            &self.rules,
            None,
            None,
        )
        .await
    }

    /// Admits every occurrence that has come, for the workflows that take them now, then drives
    /// the recurring clock's runs; returns how many runs finished.
    pub async fn wake_due_crons(&self) -> Result<u64, EngineError> {
        let cutoff = self.clock_now_ms()?;
        self.admit_due_crons(cutoff).await?;
        self.drive_crons().await
    }

    /// The first occurrence after `cutoff` of any schedule waiting, in Unix milliseconds.
    fn next_cron(&self, cutoff: i64) -> Result<Option<i64>, EngineError> {
        let Some(after) = at_ms(cutoff) else {
            return Ok(None);
        };
        Ok(self
            .store
            .pending_cron()?
            .iter()
            .filter_map(schedule_of)
            .filter_map(|schedule| {
                schedule
                    .cron
                    .next_after(after, schedule.zone)
                    .ok()
                    .flatten()
            })
            .filter_map(ms_of)
            .min())
    }

    /// Wakes every approved cron workflow at each occurrence of its schedule, for as long as
    /// the host serves.
    pub async fn run_cron(self) {
        // A slow run never delays the next admission, or a reminder: the runs are driven by a
        // task of their own, woken by each admission and at least once a minute (a run whose
        // claim expired is resumed).
        let _driver = StopOnDrop(tokio::spawn(self.clone().run_cron_driver()));
        loop {
            // The scan's start is its cutoff: an occurrence reached while it admits is not
            // counted as seen.
            let cutoff = match self.clock_now_ms() {
                Ok(cutoff) => {
                    match self.admit_due_crons(cutoff).await {
                        Ok(true) => self.cron_drive.notify_one(),
                        Ok(false) => {}
                        Err(error) => {
                            tracing::error!(%error, "waking the recurring workflows failed");
                        }
                    }
                    Some(cutoff)
                }
                Err(error) => {
                    tracing::error!(%error, "reading the clock failed");
                    None
                }
            };
            let now = self.clock.now();
            let next = match cutoff.map(|cutoff| self.next_cron(cutoff)) {
                Some(Ok(Some(ms))) => {
                    std::time::SystemTime::UNIX_EPOCH + Duration::from_millis(ms.unsigned_abs())
                }
                Some(Ok(None)) | None => now + MAX_SLEEP,
                Some(Err(error)) => {
                    tracing::error!(%error, "reading the next recurring occurrence failed");
                    now + MAX_SLEEP
                }
            };
            let wake = next.min(now + MAX_SLEEP);
            let changed = self.crons.notified();
            tokio::select! {
                () = self.clock.wait_until(wake) => {}
                () = changed => {}
            }
        }
    }

    async fn run_cron_driver(self) {
        loop {
            // Taken before the drain: an admission that commits while it drives is driven next.
            let admitted = self.cron_drive.notified();
            if let Err(error) = self.drive_crons().await {
                tracing::error!(%error, "driving the recurring clock's runs failed");
            }
            let wake = self.clock.now() + MAX_SLEEP;
            tokio::select! {
                () = self.clock.wait_until(wake) => {}
                () = admitted => {}
            }
        }
    }
}
