//! The intake ledger of one mailbox folder: what each poll saw, by message id and content
//! digest, where screening left each message, the processing cursor (in the folder's `source`
//! row) and the reader's health. Each operation is one transaction. No message content is
//! stored: a message is read again from its folder until it is screened.
#![allow(clippy::disallowed_macros)]

use rusqlite::{OptionalExtension, params};

use super::{Store, StoreError};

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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screened {
    Passed,
    SetAside,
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
            Ok(IntakeState {
                cursor,
                floor_ms,
                baseline,
                received_ms,
                awaiting,
            })
        })
        .await
    }

    /// Records a successful poll of `source_id` at `now_ms`: each entry new (awaiting the
    /// filter), a duplicate, or a conflict; the reader's `baseline`; a checked health.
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
                "UPDATE mail_intake SET baseline=COALESCE(?2,baseline), last_poll=?3, failures=0 WHERE source_id=?1",
                params![source_id, baseline, now_ms],
            )?;
            tx.execute(
                "UPDATE source SET health='checked', last_success=?2, last_error=NULL WHERE id=?1",
                params![source_id, now_ms],
            )?;
            Ok(recorded)
        })
        .await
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

    /// Records where screening left each message still awaiting it, then moves the processing
    /// cursor to the last position before the first message still awaiting, never back.
    /// Returns the cursor.
    pub(crate) async fn mail_intake_screened(
        &self,
        source_id: String,
        verdicts: Vec<(String, Screened)>,
    ) -> Result<Option<String>, StoreError> {
        self.write(move |tx| {
            for (message_id, verdict) in &verdicts {
                let state = match verdict {
                    Screened::Passed => "passed",
                    Screened::SetAside => "set_aside",
                };
                tx.execute(
                    "UPDATE mail_intake_message SET state=?3 WHERE source_id=?1 AND message_id=?2 AND state='awaiting_filter'",
                    params![source_id, message_id, state],
                )?;
            }
            let first_awaiting: Option<String> = tx
                .query_row(
                    "SELECT min(position) FROM mail_intake_message WHERE source_id=?1 AND state='awaiting_filter'",
                    [&source_id],
                    |r| r.get(0),
                )?;
            let screened: Option<String> = tx.query_row(
                "SELECT max(position) FROM mail_intake_message WHERE source_id=?1 AND state<>'awaiting_filter'
                 AND (?2 IS NULL OR position < ?2)",
                params![source_id, first_awaiting],
                |r| r.get(0),
            )?;
            if let Some(position) = &screened {
                tx.execute(
                    "UPDATE source SET cursor=?2 WHERE id=?1 AND (cursor IS NULL OR cursor < ?2)",
                    params![source_id, position],
                )?;
            }
            tx.query_row("SELECT cursor FROM source WHERE id=?1", [&source_id], |r| r.get(0))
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
            let (awaiting, passed, set_aside, conflicts): (i64, i64, i64, i64) = tx.query_row(
                "SELECT coalesce(sum(state='awaiting_filter'),0), coalesce(sum(state='passed'),0),
                        coalesce(sum(state='set_aside'),0), coalesce(sum(conflicts>0),0)
                 FROM mail_intake_message WHERE source_id=?1",
                [&source_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?;
            counts.awaiting_filter = awaiting;
            counts.passed = passed;
            counts.set_aside = set_aside;
            counts.conflicts = conflicts;
            Ok(Some(counts))
        })
    }
}
