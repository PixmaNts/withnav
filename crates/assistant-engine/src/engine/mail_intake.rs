//! The intake of one owner-configured mailbox folder, as the host's mail poller drives it: the
//! state a reader starts a poll from, a poll's batch or failure, the screening of what it took
//! in, and the owner's status. The reader and the screening are the host's; the engine keeps
//! the ledger on its own clock.

use std::time::SystemTime;

use super::{Engine, EngineError};
pub use crate::store::mail_intake::{
    Awaiting, IntakeCounts, IntakeEntry, IntakeState, Quarantined, Recorded, Screened,
};

fn millis(at: SystemTime) -> i64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

impl Engine {
    /// The engine's clock now.
    pub fn now(&self) -> SystemTime {
        self.clock.now()
    }

    /// Waits on the engine's clock until `deadline`.
    pub async fn wait_until(&self, deadline: SystemTime) {
        self.clock.wait_until(deadline).await;
    }

    /// The state `source_id`'s reader starts a poll from; the first call records `kind` and
    /// the floor, `backfill` before now, under which mail is never taken in.
    pub async fn mail_intake_begin(
        &self,
        source_id: &str,
        kind: &str,
        backfill: std::time::Duration,
    ) -> Result<IntakeState, EngineError> {
        let floor = millis(
            self.clock
                .now()
                .checked_sub(backfill)
                .unwrap_or(SystemTime::UNIX_EPOCH),
        );
        Ok(self
            .store
            .mail_intake_begin(source_id.to_owned(), kind.to_owned(), floor)
            .await?)
    }

    /// Records the reader's `entries` and `baseline` before screening.
    pub async fn mail_intake_record(
        &self,
        source_id: &str,
        entries: Vec<IntakeEntry>,
        baseline: Option<String>,
    ) -> Result<Recorded, EngineError> {
        Ok(self
            .store
            .mail_intake_record(
                source_id.to_owned(),
                entries,
                baseline,
                millis(self.clock.now()),
            )
            .await?)
    }

    /// Records a successful poll once the configured filter has finished.
    pub async fn mail_intake_succeeded(&self, source_id: &str) -> Result<(), EngineError> {
        Ok(self
            .store
            .mail_intake_succeeded(source_id.to_owned(), millis(self.clock.now()))
            .await?)
    }

    /// Records a failed poll: `error` (a reader's error text, never message content) becomes
    /// the source's last error; nothing else moves.
    pub async fn mail_intake_failed(
        &self,
        source_id: &str,
        error: &str,
    ) -> Result<(), EngineError> {
        Ok(self
            .store
            .mail_intake_failed(
                source_id.to_owned(),
                error.to_owned(),
                millis(self.clock.now()),
            )
            .await?)
    }

    /// Records the screening of messages awaiting it and returns the processing cursor, moved
    /// past every message screened before the first one still awaiting.
    pub async fn mail_intake_screened(
        &self,
        source_id: &str,
        verdicts: Vec<(String, Screened)>,
    ) -> Result<Option<String>, EngineError> {
        Ok(self
            .store
            .mail_intake_screened(source_id.to_owned(), verdicts, millis(self.clock.now()))
            .await?)
    }

    /// `source_id`'s messages set aside, newest first (at most 200): open ones, or all.
    pub fn mail_quarantine(
        &self,
        source_id: &str,
        open_only: bool,
    ) -> Result<Vec<Quarantined>, EngineError> {
        Ok(self
            .store
            .mail_quarantine(source_id.to_owned(), open_only)?)
    }

    /// The owner dismisses the message set aside under `review_ref`; `None` when there is none.
    pub async fn mail_dismiss(
        &self,
        source_id: &str,
        review_ref: &str,
    ) -> Result<Option<Quarantined>, EngineError> {
        Ok(self
            .store
            .mail_dismiss(
                source_id.to_owned(),
                review_ref.to_owned(),
                millis(self.clock.now()),
            )
            .await?)
    }

    /// The owner's view of `source_id`'s intake; `None` before its first poll.
    pub fn mail_intake_counts(&self, source_id: &str) -> Result<Option<IntakeCounts>, EngineError> {
        Ok(self.store.mail_intake_counts(source_id.to_owned())?)
    }
}
