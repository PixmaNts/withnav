//! Reminders and their firings: creation, cancellation, firing and acknowledgement, each one
//! transaction. Firing advances a recurring reminder past now and records one firing for every
//! occurrence it missed, so a firing replayed after a crash or a restart finds nothing due.
#![allow(clippy::disallowed_macros)]

use assistant_api::web::{Party, ReminderFiring, ReminderItem};
use rusqlite::{OptionalExtension, Row, Transaction, params};

use super::views::{instant, invalid};
use super::{Store, StoreError};

/// The most reminders a list returns, newest first.
pub(crate) const LIST_LIMIT: usize = 200;

/// A reminder as it is stored when created.
#[derive(Clone, Debug)]
pub(crate) struct NewReminderRow {
    pub id: String,
    pub label: String,
    /// `None` for the owner.
    pub persona: Option<String>,
    pub conversation: Option<String>,
    pub interval_ms: Option<i64>,
    pub first_due: i64,
    pub created_at: i64,
}

/// What a cancellation did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Cancelled {
    Done,
    Missing,
    /// Not active any more, or not the persona's.
    Refused,
}

const REMINDER_COLUMNS: &str =
    "id,label,creator_kind,creator_id,conversation,interval_ms,next_due,state,created_at";

fn party(kind: String, id: Option<String>) -> Party {
    Party { kind, id }
}

fn reminder_item(row: &Row<'_>) -> rusqlite::Result<ReminderItem> {
    let interval: Option<i64> = row.get(5)?;
    Ok(ReminderItem {
        id: row.get(0)?,
        label: row.get(1)?,
        kind: if interval.is_some() { "every" } else { "once" }.into(),
        every_minutes: interval.map(|ms| (ms / 60_000).unsigned_abs()),
        next_due_at: instant(row, 6)?,
        state: row.get(7)?,
        created_by: party(row.get(2)?, row.get(3)?),
        conversation: row.get(4)?,
        created_at: instant(row, 8)?.ok_or_else(|| invalid(8, "no creation time"))?,
    })
}

fn firing_item(row: &Row<'_>) -> rusqlite::Result<ReminderFiring> {
    let occurrences: i64 = row.get(5)?;
    Ok(ReminderFiring {
        id: row.get::<_, i64>(0)?.to_string(),
        reminder_id: row.get(1)?,
        label: row.get(2)?,
        due_at: instant(row, 3)?.ok_or_else(|| invalid(3, "no due time"))?,
        fired_at: instant(row, 4)?.ok_or_else(|| invalid(4, "no firing time"))?,
        occurrences: occurrences.unsigned_abs(),
        created_by: party(row.get(7)?, row.get(8)?),
        conversation: row.get(9)?,
        acknowledged_at: instant(row, 6)?,
        extension: None,
        text: None,
    })
}

const FIRING_SELECT: &str = "SELECT n.id, n.reminder_id, t.label, n.due_at, n.fired_at, n.occurrences, \
     n.acknowledged_at, t.creator_kind, t.creator_id, t.conversation \
     FROM reminder_firing n JOIN reminder t ON t.id = n.reminder_id";

fn reminder_by_id(tx: &Transaction<'_>, id: &str) -> rusqlite::Result<Option<ReminderItem>> {
    tx.query_row(
        &format!("SELECT {REMINDER_COLUMNS} FROM reminder WHERE id=?1"),
        [id],
        reminder_item,
    )
    .optional()
}

impl Store {
    /// Stores a new active reminder, unless `max_active` reminders are already active.
    pub(crate) async fn create_reminder(
        &self,
        reminder: NewReminderRow,
        max_active: i64,
    ) -> Result<Option<ReminderItem>, StoreError> {
        self.write(move |tx| {
            let active: i64 =
                tx.query_row("SELECT count(*) FROM reminder WHERE state='active'", [], |r| {
                    r.get(0)
                })?;
            if active >= max_active {
                return Ok(None);
            }
            let kind = if reminder.persona.is_some() { "persona" } else { "owner" };
            tx.execute(
                "INSERT INTO reminder(id,label,creator_kind,creator_id,conversation,interval_ms,next_due,state,created_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,'active',?8)",
                params![
                    reminder.id,
                    reminder.label,
                    kind,
                    reminder.persona,
                    reminder.conversation,
                    reminder.interval_ms,
                    reminder.first_due,
                    reminder.created_at
                ],
            )?;
            reminder_by_id(tx, &reminder.id)
        })
        .await
    }

    /// Cancels reminder `id` if it is active and, when `persona` is given, set by that persona.
    /// Its unread firing stays for the owner to acknowledge.
    pub(crate) async fn cancel_reminder(
        &self,
        id: String,
        persona: Option<String>,
    ) -> Result<(Cancelled, Option<ReminderItem>), StoreError> {
        self.write(move |tx| {
            let Some(reminder) = reminder_by_id(tx, &id)? else {
                return Ok((Cancelled::Missing, None));
            };
            let theirs = persona
                .as_deref()
                .is_none_or(|p| reminder.created_by.id.as_deref() == Some(p));
            if !theirs {
                // Another persona's reminder is not its to see either.
                return Ok((Cancelled::Missing, None));
            }
            if reminder.state != "active" {
                return Ok((Cancelled::Refused, Some(reminder)));
            }
            tx.execute(
                "UPDATE reminder SET state='cancelled', next_due=NULL WHERE id=?1 AND state='active'",
                [&id],
            )?;
            Ok((Cancelled::Done, reminder_by_id(tx, &id)?))
        })
        .await
    }

    /// Fires every active reminder due at `now`: one firing per reminder (an unread one counts the new
    /// occurrences), a one-shot done, a recurring one advanced past `now`. Returns how many
    /// reminders fired.
    pub(crate) async fn fire_due_reminders(&self, now: i64) -> Result<usize, StoreError> {
        self.write(move |tx| {
            let due: Vec<(String, Option<i64>, i64)> = tx
                .prepare(
                    "SELECT id, interval_ms, next_due FROM reminder
                     WHERE state='active' AND next_due <= ?1 ORDER BY next_due",
                )?
                .query_map([now], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?;
            for (id, interval, next_due) in &due {
                let (occurrences, last, following) = match interval {
                    Some(interval) => {
                        let occurrences = (now - next_due) / interval + 1;
                        let last = next_due.saturating_add((occurrences - 1) * interval);
                        (occurrences, last, Some(last.saturating_add(*interval)))
                    }
                    None => (1, *next_due, None),
                };
                let counted = tx.execute(
                    "UPDATE reminder_firing SET due_at=?2, fired_at=?3, occurrences=occurrences+?4
                     WHERE reminder_id=?1 AND acknowledged_at IS NULL",
                    params![id, last, now, occurrences],
                )?;
                if counted == 0 {
                    tx.execute(
                        "INSERT INTO reminder_firing(reminder_id,due_at,fired_at,occurrences)
                         VALUES (?1,?2,?3,?4)",
                        params![id, last, now, occurrences],
                    )?;
                }
                match following {
                    Some(next) => tx.execute(
                        "UPDATE reminder SET next_due=?2 WHERE id=?1",
                        params![id, next],
                    )?,
                    None => tx.execute(
                        "UPDATE reminder SET state='done', next_due=NULL WHERE id=?1",
                        [id],
                    )?,
                };
            }
            Ok(due.len())
        })
        .await
    }

    /// When the next active reminder is due, in milliseconds since the epoch.
    pub(crate) fn next_reminder_due(&self) -> Result<Option<i64>, StoreError> {
        self.read(|tx| {
            tx.query_row(
                "SELECT min(next_due) FROM reminder WHERE state='active'",
                [],
                |r| r.get(0),
            )
        })
    }

    /// Reminders newest first: the active ones only, or all; a persona's own only when given.
    pub(crate) fn reminders(
        &self,
        active_only: bool,
        persona: Option<String>,
    ) -> Result<Vec<ReminderItem>, StoreError> {
        self.read(|tx| {
            tx.prepare(&format!(
                "SELECT {REMINDER_COLUMNS} FROM reminder
                 WHERE (?1 = 0 OR state='active')
                   AND (?2 IS NULL OR (creator_kind='persona' AND creator_id=?2))
                 ORDER BY created_at DESC, id DESC LIMIT ?3"
            ))?
            .query_map(
                params![i64::from(active_only), persona, LIST_LIMIT as i64],
                reminder_item,
            )?
            .collect()
        })
    }

    /// Firings newest first: the unread ones only, or all; a persona's own only when given.
    pub(crate) fn firings(
        &self,
        unread_only: bool,
        persona: Option<String>,
    ) -> Result<Vec<ReminderFiring>, StoreError> {
        self.read(|tx| {
            tx.prepare(&format!(
                "{FIRING_SELECT}
                 WHERE (?1 = 0 OR n.acknowledged_at IS NULL)
                   AND (?2 IS NULL OR (t.creator_kind='persona' AND t.creator_id=?2))
                 ORDER BY n.fired_at DESC, n.id DESC LIMIT ?3"
            ))?
            .query_map(
                params![i64::from(unread_only), persona, LIST_LIMIT as i64],
                firing_item,
            )?
            .collect()
        })
    }

    /// Marks firing `id` read at `now`; a firing already read keeps its time.
    pub(crate) async fn acknowledge_firing(
        &self,
        id: i64,
        now: i64,
    ) -> Result<Option<ReminderFiring>, StoreError> {
        self.write(move |tx| {
            tx.execute(
                "UPDATE reminder_firing SET acknowledged_at=?2 WHERE id=?1 AND acknowledged_at IS NULL",
                params![id, now],
            )?;
            tx.query_row(&format!("{FIRING_SELECT} WHERE n.id=?1"), [id], firing_item)
                .optional()
        })
        .await
    }
}
