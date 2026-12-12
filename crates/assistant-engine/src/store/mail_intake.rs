//! The intake ledger of one mailbox folder: what each poll saw, by message id and content
//! digest, where screening left each message, the processing cursor (in the folder's `source`
//! row) and the reader's health. Each operation is one transaction. No message content is
//! stored: a message is read again from its folder until it is screened.
#![allow(clippy::disallowed_macros)]

use rusqlite::{OptionalExtension, Transaction, params};

use super::admission::{Policy, SourceProof, admit_in};
use super::demo::{StoredDefinition, pinned_allowance_ms};
use super::{Store, StoreError};
use crate::admission::ParsedEvent;
use assistant_api::input::Admission;

/// A message not finished with: awaiting the filter, or clean and not extracted yet.
const UNFINISHED: &str = "(state='awaiting_filter' OR (state='passed' AND NOT EXISTS (SELECT 1 FROM mail_extraction x WHERE x.source_id=mail_intake_message.source_id AND x.message_id=mail_intake_message.message_id)))";

/// One message a poll read, reduced to what the ledger keeps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntakeEntry {
    pub message_id: String,
    pub position: String,
    pub received_at_ms: i64,
    pub digest: String,
}

/// What recording a poll's batch did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Recorded {
    pub new: usize,
    pub duplicates: usize,
    /// Messages read again under a known id with another content: the first content is kept.
    pub conflicts: usize,
}

/// What a reader needs before its next poll.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntakeState {
    /// The position up to which every message was screened.
    pub cursor: Option<String>,
    /// Mail received before this instant is never taken in.
    pub floor_ms: i64,
    /// The reader's own last enumeration baseline, as it wrote it.
    pub baseline: Option<String>,
    /// When each recorded message was received, oldest first.
    pub received_ms: Vec<i64>,
    /// The messages not screened yet, oldest position first.
    pub awaiting: Vec<Awaiting>,
    /// When the oldest message not finished with was received: awaiting the filter, or passed
    /// and awaiting extraction. A reader keeps it inside its window.
    pub unfinished_since_ms: Option<i64>,
    /// The clean messages not extracted yet, oldest position first.
    pub extracting: Vec<Awaiting>,
}

/// What extraction made of a clean message.
pub(crate) enum ExtractionOutcome {
    /// A validated event and the kind it is admitted under.
    Event {
        event: Box<ParsedEvent>,
        kind: StoredDefinition,
    },
    NotInvoice,
}

/// What recording an extraction did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Extracted {
    /// Recorded; the invoice's event admission, when it was one.
    Recorded { admission_id: Option<i64> },
    /// The message was not a clean message awaiting extraction any more: nothing written.
    NotPending,
    /// An event with this message's reference was admitted with another content: nothing
    /// written, the message stays awaiting.
    Conflict,
}

/// A recorded message not screened yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Awaiting {
    pub message_id: String,
    /// The digest of the content it was first recorded with.
    pub digest: String,
    pub received_at_ms: i64,
}

/// Where screening left one message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Screened {
    /// Clean: it waits for extraction, which alone finishes it.
    Passed,
    /// Suspected: set aside for the owner's review, with the filter's safe `reason` (a fixed
    /// text, never mail content). Finished: no workflow ever runs on it.
    SetAside { reason: String },
}

/// A message set aside, as the owner's review lists it: no content, no sender, no subject.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quarantined {
    /// The opaque reference the review names it by.
    pub review_ref: String,
    pub received_at_ms: i64,
    pub screened_at_ms: i64,
    pub reason: String,
    pub dismissed_at_ms: Option<i64>,
}

/// The intake's state as the owner's status shows it: counts and health, no message.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IntakeCounts {
    pub kind: String,
    pub health: String,
    pub cursor_set: bool,
    pub last_poll_ms: Option<i64>,
    pub last_success_ms: Option<i64>,
    pub last_error: Option<String>,
    pub failures: i64,
    pub awaiting_filter: i64,
    pub passed: i64,
    pub set_aside: i64,
    /// Messages set aside the owner dismissed.
    pub dismissed: i64,
    /// Clean messages extracted as an invoice (one event each), and as not an invoice.
    pub invoices: i64,
    pub receipts: i64,
    pub not_invoices: i64,
    /// Messages read at least once with another content under their id.
    pub conflicts: i64,
}

/// The most characters of a stored read error.
const MAX_ERROR: usize = 300;

impl Store {
    /// The intake state of `source_id`, created with `kind` and `floor_ms` the first time.
    pub(crate) async fn mail_intake_begin(
        &self,
        source_id: String,
        kind: String,
        floor_ms: i64,
    ) -> Result<IntakeState, StoreError> {
        self.write(move |tx| {
            tx.execute(
                "INSERT INTO source(id,kind) VALUES (?1,?2) ON CONFLICT(id) DO NOTHING",
                params![source_id, kind],
            )?;
            tx.execute(
                "INSERT INTO mail_intake(source_id,floor) VALUES (?1,?2) ON CONFLICT(source_id) DO NOTHING",
                params![source_id, floor_ms],
            )?;
            let (cursor, floor_ms, baseline): (Option<String>, i64, Option<String>) = tx.query_row(
                "SELECT s.cursor, m.floor, m.baseline FROM source s JOIN mail_intake m ON m.source_id=s.id WHERE s.id=?1",
                [&source_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            let received_ms = tx
                .prepare("SELECT received_at FROM mail_intake_message WHERE source_id=?1 ORDER BY received_at")?
                .query_map([&source_id], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<i64>>>()?;
            let awaiting = tx
                .prepare("SELECT message_id, digest, received_at FROM mail_intake_message WHERE source_id=?1 AND state='awaiting_filter' ORDER BY position")?
                .query_map([&source_id], |r| {
                    Ok(Awaiting {
                        message_id: r.get(0)?,
                        digest: r.get(1)?,
                        received_at_ms: r.get(2)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<Awaiting>>>()?;
            let unfinished_since_ms: Option<i64> = tx.query_row(
                &format!("SELECT min(received_at) FROM mail_intake_message WHERE source_id=?1 AND {UNFINISHED}"),
                [&source_id],
                |r| r.get(0),
            )?;
            let extracting = tx
                .prepare(
                    "SELECT message_id, digest, received_at FROM mail_intake_message m WHERE source_id=?1 AND state='passed'
                     AND NOT EXISTS (SELECT 1 FROM mail_extraction x WHERE x.source_id=m.source_id AND x.message_id=m.message_id)
                     ORDER BY position",
                )?
                .query_map([&source_id], |r| {
                    Ok(Awaiting {
                        message_id: r.get(0)?,
                        digest: r.get(1)?,
                        received_at_ms: r.get(2)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<Awaiting>>>()?;
            Ok(IntakeState {
                cursor,
                floor_ms,
                baseline,
                received_ms,
                awaiting,
                unfinished_since_ms,
                extracting,
            })
        })
        .await
    }

    /// Records what a poll of `source_id` read at `now_ms`: each entry new (awaiting the
    /// filter), a duplicate, or a conflict, and the reader's `baseline`. The health is checked
    /// only once screening and extraction went through ([`Store::mail_intake_succeeded`]).
    pub(crate) async fn mail_intake_record(
        &self,
        source_id: String,
        entries: Vec<IntakeEntry>,
        baseline: Option<String>,
        now_ms: i64,
    ) -> Result<Recorded, StoreError> {
        self.write(move |tx| {
            let mut recorded = Recorded::default();
            for entry in &entries {
                let known: Option<String> = tx
                    .query_row(
                        "SELECT digest FROM mail_intake_message WHERE source_id=?1 AND message_id=?2",
                        params![source_id, entry.message_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                match known {
                    None => {
                        tx.execute(
                            "INSERT INTO mail_intake_message(source_id,message_id,position,received_at,digest,state,first_seen)
                             VALUES (?1,?2,?3,?4,?5,'awaiting_filter',?6)",
                            params![source_id, entry.message_id, entry.position, entry.received_at_ms, entry.digest, now_ms],
                        )?;
                        recorded.new += 1;
                    }
                    Some(digest) if digest == entry.digest => recorded.duplicates += 1,
                    Some(_) => {
                        tx.execute(
                            "UPDATE mail_intake_message SET conflicts=conflicts+1 WHERE source_id=?1 AND message_id=?2",
                            params![source_id, entry.message_id],
                        )?;
                        recorded.conflicts += 1;
                    }
                }
            }
            tx.execute(
                "UPDATE mail_intake SET baseline=COALESCE(?2,baseline), last_poll=?3 WHERE source_id=?1",
                params![source_id, baseline, now_ms],
            )?;
            Ok(recorded)
        })
        .await
    }

    /// Records that a whole poll went through at `now_ms`: read, recorded, screened and
    /// extracted as far as configured. Only then is the health checked.
    pub(crate) async fn mail_intake_succeeded(
        &self,
        source_id: String,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        self.write(move |tx| {
            tx.execute(
                "UPDATE mail_intake SET last_poll=?2, failures=0 WHERE source_id=?1",
                params![source_id, now_ms],
            )?;
            tx.execute(
                "UPDATE source SET health='checked', last_success=?2, last_error=NULL WHERE id=?1",
                params![source_id, now_ms],
            )?;
            Ok(())
        })
        .await
    }

    /// Records what extraction made of the clean message `message_id` at `now_ms`, in one
    /// transaction with, for an invoice, its event's admission and runs, then moves the cursor.
    pub(crate) async fn mail_extracted(
        &self,
        source_id: String,
        message_id: String,
        outcome: ExtractionOutcome,
        now_ms: i64,
    ) -> Result<Extracted, StoreError> {
        self.write(move |tx| {
            let pending: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM mail_intake_message m WHERE m.source_id=?1 AND m.message_id=?2 AND m.state='passed'
                 AND NOT EXISTS (SELECT 1 FROM mail_extraction x WHERE x.source_id=m.source_id AND x.message_id=m.message_id))",
                params![source_id, message_id],
                |r| r.get(0),
            )?;
            if !pending {
                return Ok(Extracted::NotPending);
            }
            let (label, admission_id) = match &outcome {
                ExtractionOutcome::NotInvoice => ("not_invoice", None),
                ExtractionOutcome::Event { event, kind } => {
                    tx.execute(
                        "INSERT INTO source(id,kind) VALUES (?1,'mail') ON CONFLICT(id) DO NOTHING",
                        [crate::mail_events::SOURCE],
                    )?;
                    install_kind(tx, kind)?;
                    let proof = SourceProof {
                        source_id: crate::mail_events::SOURCE.into(),
                        credential_id: crate::mail_events::SOURCE.into(),
                        credential_version: 1,
                        signed_at_seconds: None,
                    };
                    match admit_in(tx, &proof, event, now_ms, &MailPolicy)? {
                        Admission::Admitted { admission_id } | Admission::Duplicate { admission_id } => {
                            // The ledger's original event-bearing outcome is named 'invoice';
                            // the actual event kind is recorded by the referenced event.
                            ("invoice", Some(admission_id))
                        }
                        Admission::Conflict => return Ok(Extracted::Conflict),
                        _ => return Err(rusqlite::Error::InvalidQuery),
                    }
                }
            };
            tx.execute(
                "INSERT INTO mail_extraction(source_id,message_id,extracted_at,outcome,admission_id) VALUES (?1,?2,?3,?4,?5)",
                params![source_id, message_id, now_ms, label, admission_id],
            )?;
            advance_cursor(tx, &source_id)?;
            Ok(Extracted::Recorded { admission_id })
        })
        .await
    }

    /// Installs the `mail.invoice@1` kind when absent.
    pub(crate) async fn install_mail_kind(&self, kind: StoredDefinition) -> Result<(), StoreError> {
        self.write(move |tx| install_kind(tx, &kind)).await
    }

    /// Records a failed poll: nothing read is kept, the cursor and baseline stay.
    pub(crate) async fn mail_intake_failed(
        &self,
        source_id: String,
        error: String,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        let error: String = error.chars().take(MAX_ERROR).collect();
        self.write(move |tx| {
            tx.execute(
                "UPDATE mail_intake SET last_poll=?2, failures=failures+1 WHERE source_id=?1",
                params![source_id, now_ms],
            )?;
            tx.execute(
                "UPDATE source SET health='could_not_check', last_error=?2 WHERE id=?1",
                params![source_id, error],
            )?;
            Ok(())
        })
        .await
    }

    /// Records where screening left each message still awaiting it at `now_ms`, then moves
    /// the processing cursor to the last message set aside before the first one not finished
    /// with (awaiting the filter, or passed and awaiting extraction), never back. Returns the
    /// cursor.
    pub(crate) async fn mail_intake_screened(
        &self,
        source_id: String,
        verdicts: Vec<(String, Screened)>,
        now_ms: i64,
    ) -> Result<Option<String>, StoreError> {
        self.write(move |tx| {
            for (message_id, verdict) in &verdicts {
                let (state, reason, reference) = match verdict {
                    Screened::Passed => ("passed", None, None),
                    Screened::SetAside { reason } => (
                        "set_aside",
                        Some(reason.as_str()),
                        Some(review_ref(&source_id, message_id)),
                    ),
                };
                let changed = tx.execute(
                    "UPDATE mail_intake_message SET state=?3 WHERE source_id=?1 AND message_id=?2 AND state='awaiting_filter'",
                    params![source_id, message_id, state],
                )?;
                if changed == 1 {
                    tx.execute(
                        "INSERT INTO mail_screening(source_id,message_id,screened_at,reason,review_ref) VALUES (?1,?2,?3,?4,?5)",
                        params![source_id, message_id, now_ms, reason, reference],
                    )?;
                }
            }
            advance_cursor(tx, &source_id)?;
            tx.query_row("SELECT cursor FROM source WHERE id=?1", [&source_id], |r| r.get(0))
        })
        .await
    }

    /// The messages of `source_id` set aside, newest screened first (at most 200): the open
    /// ones (not dismissed), or all.
    pub(crate) fn mail_quarantine(
        &self,
        source_id: String,
        open_only: bool,
    ) -> Result<Vec<Quarantined>, StoreError> {
        self.read(move |tx| {
            tx.prepare(
                "SELECT s.review_ref, m.received_at, s.screened_at, s.reason, s.dismissed_at
                 FROM mail_screening s JOIN mail_intake_message m USING (source_id, message_id)
                 WHERE s.source_id=?1 AND m.state='set_aside' AND (?2 = 0 OR s.dismissed_at IS NULL)
                 ORDER BY s.screened_at DESC, s.review_ref LIMIT 200",
            )?
            .query_map(params![source_id, i64::from(open_only)], quarantined)?
            .collect()
        })
    }

    /// Dismisses the message set aside under `review_ref` at `now_ms`; dismissing it again
    /// keeps the first time. `None` when no such message is set aside.
    pub(crate) async fn mail_dismiss(
        &self,
        source_id: String,
        review_ref: String,
        now_ms: i64,
    ) -> Result<Option<Quarantined>, StoreError> {
        self.write(move |tx| {
            tx.execute(
                "UPDATE mail_screening SET dismissed_at=?3
                 WHERE source_id=?1 AND review_ref=?2 AND dismissed_at IS NULL",
                params![source_id, review_ref, now_ms],
            )?;
            tx.query_row(
                "SELECT s.review_ref, m.received_at, s.screened_at, s.reason, s.dismissed_at
                 FROM mail_screening s JOIN mail_intake_message m USING (source_id, message_id)
                 WHERE s.source_id=?1 AND s.review_ref=?2 AND m.state='set_aside'",
                params![source_id, review_ref],
                quarantined,
            )
            .optional()
        })
        .await
    }

    /// The owner's view of `source_id`'s intake, if it was ever polled.
    pub(crate) fn mail_intake_counts(
        &self,
        source_id: String,
    ) -> Result<Option<IntakeCounts>, StoreError> {
        self.read(move |tx| {
            let Some(mut counts) = tx
                .query_row(
                    "SELECT s.kind, s.health, s.cursor IS NOT NULL, m.last_poll, s.last_success, s.last_error, m.failures
                     FROM source s JOIN mail_intake m ON m.source_id=s.id WHERE s.id=?1",
                    [&source_id],
                    |r| {
                        Ok(IntakeCounts {
                            kind: r.get(0)?,
                            health: r.get(1)?,
                            cursor_set: r.get(2)?,
                            last_poll_ms: r.get(3)?,
                            last_success_ms: r.get(4)?,
                            last_error: r.get(5)?,
                            failures: r.get(6)?,
                            ..IntakeCounts::default()
                        })
                    },
                )
                .optional()?
            else {
                return Ok(None);
            };
            let (invoices, receipts, not_invoices): (i64, i64, i64) = tx.query_row(
                "SELECT coalesce(sum(e.kind='mail.invoice'),0), coalesce(sum(e.kind='mail.receipt'),0), coalesce(sum(x.outcome='not_invoice'),0)
                 FROM mail_extraction x LEFT JOIN event e ON e.admission_id=x.admission_id WHERE x.source_id=?1",
                [&source_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            counts.invoices = invoices;
            counts.receipts = receipts;
            counts.not_invoices = not_invoices;
            let (awaiting, passed, set_aside, conflicts, dismissed): (i64, i64, i64, i64, i64) = tx.query_row(
                "SELECT coalesce(sum(state='awaiting_filter'),0), coalesce(sum(state='passed'),0),
                        coalesce(sum(state='set_aside'),0), coalesce(sum(conflicts>0),0),
                        (SELECT count(*) FROM mail_screening s WHERE s.source_id=?1 AND s.dismissed_at IS NOT NULL)
                 FROM mail_intake_message WHERE source_id=?1",
                [&source_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )?;
            counts.awaiting_filter = awaiting;
            counts.passed = passed;
            counts.set_aside = set_aside;
            counts.conflicts = conflicts;
            counts.dismissed = dismissed;
            Ok(Some(counts))
        })
    }
}

fn quarantined(row: &rusqlite::Row<'_>) -> rusqlite::Result<Quarantined> {
    Ok(Quarantined {
        review_ref: row.get(0)?,
        received_at_ms: row.get(1)?,
        screened_at_ms: row.get(2)?,
        reason: row.get(3)?,
        dismissed_at_ms: row.get(4)?,
    })
}

/// The opaque reference of a message set aside: no part of its id shows through.
fn review_ref(source_id: &str, message_id: &str) -> String {
    let canonical = assistant_core::canonical::encode(&serde_json::json!([source_id, message_id]))
        .map(|c| c.sha256)
        .unwrap_or_default();
    canonical
        .iter()
        .take(12)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Moves `source_id`'s processing cursor to the last finished message (set aside, or
/// extracted) before the first one not finished, never back.
fn advance_cursor(tx: &Transaction<'_>, source_id: &str) -> rusqlite::Result<()> {
    let first_unfinished: Option<String> = tx.query_row(
        &format!(
            "SELECT min(position) FROM mail_intake_message WHERE source_id=?1 AND {UNFINISHED}"
        ),
        [source_id],
        |r| r.get(0),
    )?;
    let finished: Option<String> = tx.query_row(
        "SELECT max(position) FROM mail_intake_message m WHERE source_id=?1
         AND (state='set_aside' OR EXISTS (SELECT 1 FROM mail_extraction x WHERE x.source_id=m.source_id AND x.message_id=m.message_id))
         AND (?2 IS NULL OR position < ?2)",
        params![source_id, first_unfinished],
        |r| r.get(0),
    )?;
    if let Some(position) = &finished {
        tx.execute(
            "UPDATE source SET cursor=?2 WHERE id=?1 AND (cursor IS NULL OR cursor < ?2)",
            params![source_id, position],
        )?;
    }
    Ok(())
}

fn install_kind(tx: &Transaction<'_>, kind: &StoredDefinition) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition)
         VALUES ('event_kind',?1,?2,?3,?4) ON CONFLICT DO NOTHING",
        params![
            kind.id,
            crate::mail_events::KIND_VERSION,
            kind.hash,
            kind.text
        ],
    )?;
    Ok(())
}

/// Admits the mail intake's events: every approved, enabled subscriber of their kind gets a
/// version-pinned run (a disabled or paused one a held run), as for any source.
struct MailPolicy;

impl Policy for MailPolicy {
    fn recheck(&self, _: &Transaction<'_>, proof: &SourceProof, _: i64) -> rusqlite::Result<bool> {
        Ok(proof.source_id == crate::mail_events::SOURCE
            && proof.credential_id == crate::mail_events::SOURCE
            && proof.credential_version == 1)
    }
    fn accepts_new(
        &self,
        _: &Transaction<'_>,
        _: &str,
        _: &ParsedEvent,
    ) -> rusqlite::Result<Vec<String>> {
        Ok(vec![])
    }
    fn allowance_ms(&self, tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<i64> {
        pinned_allowance_ms(tx, workflow)
    }
}

/// The opaque reference of a message, as its review and its event name it.
pub(crate) fn message_ref(source_id: &str, message_id: &str) -> String {
    review_ref(source_id, message_id)
}
