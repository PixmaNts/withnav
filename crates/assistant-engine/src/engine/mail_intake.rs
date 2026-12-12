//! The intake of one owner-configured mailbox folder, as the host's mail poller drives it: the
//! state a reader starts a poll from, a poll's batch or failure, the screening of what it took
//! in, and the owner's status. The reader and the screening are the host's; the engine keeps
//! the ledger on its own clock.

use std::time::SystemTime;

use super::{Engine, EngineError};
use crate::store::mail_intake::ExtractionOutcome;
pub use crate::store::mail_intake::{
    Awaiting, Extracted, IntakeCounts, IntakeEntry, IntakeState, Quarantined, Recorded, Screened,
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

    /// Records a successful poll's `entries` and the reader's `baseline`.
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

    /// Records that a whole poll of `source_id` went through: only then is its health checked.
    pub async fn mail_intake_succeeded(&self, source_id: &str) -> Result<(), EngineError> {
        Ok(self
            .store
            .mail_intake_succeeded(source_id.to_owned(), millis(self.clock.now()))
            .await?)
    }

    /// Records what extraction made of the clean message `message_id` of `source_id`, received
    /// at `received_at` (RFC 3339): `invoice` admitted as one `mail.invoice@1` event, with its
    /// runs, in the same transaction, or `None`, not an invoice (no event). The caller drains
    /// the runs.
    ///
    /// # Errors
    /// [`EngineError::Invalid`] for an invoice field out of bounds; nothing written.
    pub async fn mail_extracted(
        &self,
        source_id: &str,
        message_id: &str,
        received_at: &str,
        extracted: Option<&crate::mail_events::ExtractedMail>,
    ) -> Result<Extracted, EngineError> {
        use crate::mail_events::{self, ExtractedMail};
        let outcome = match extracted {
            None => ExtractionOutcome::NotInvoice,
            Some(extracted) => {
                let reference = crate::store::mail_intake::message_ref(source_id, message_id);
                let (bytes, kind) = match extracted {
                    ExtractedMail::Invoice(invoice) => (
                        invoice.event(&reference, received_at),
                        mail_events::kind_definition(),
                    ),
                    ExtractedMail::Receipt(receipt) => (
                        receipt.event(&reference, received_at),
                        mail_events::receipt_kind_definition(),
                    ),
                };
                let bytes = bytes.map_err(EngineError::Invalid)?;
                let event = crate::admission::ParsedEvent::parse(&bytes)
                    .map_err(|_| EngineError::Store("an invoice event did not parse".into()))?;
                let kind = kind.map_err(EngineError::Store)?;
                ExtractionOutcome::Event {
                    event: Box::new(event),
                    kind,
                }
            }
        };
        Ok(self
            .store
            .mail_extracted(
                source_id.to_owned(),
                message_id.to_owned(),
                outcome,
                millis(self.clock.now()),
            )
            .await?)
    }

    /// Installs the `mail.invoice@1` kind if absent.
    pub(crate) async fn install_mail_kind(&self) -> Result<(), EngineError> {
        let kind = crate::mail_events::kind_definition().map_err(EngineError::Store)?;
        let receipt = crate::mail_events::receipt_kind_definition().map_err(EngineError::Store)?;
        self.store.install_mail_kind(kind).await?;
        Ok(self.store.install_mail_kind(receipt).await?)
    }

    /// The owner's view of `source_id`'s intake; `None` before its first poll.
    pub fn mail_intake_counts(&self, source_id: &str) -> Result<Option<IntakeCounts>, EngineError> {
        Ok(self.store.mail_intake_counts(source_id.to_owned())?)
    }
}
