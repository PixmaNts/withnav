//! Timers and their notices: creation, cancellation, firing and acknowledgement, each one
//! transaction. Firing advances a recurring timer past now and records one notice for every
//! occurrence it missed, so a firing replayed after a crash or a restart finds nothing due.
#![allow(clippy::disallowed_macros)]

use assistant_api::web::{NoticeItem, Party, TimerItem};
use rusqlite::{OptionalExtension, Row, Transaction, params};

use super::views::{instant, invalid};
use super::{Store, StoreError};

/// The most timers a list returns, newest first.
pub(crate) const LIST_LIMIT: usize = 200;

/// A timer as it is stored when created.
#[derive(Clone, Debug)]
pub(crate) struct NewTimerRow {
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

const TIMER_COLUMNS: &str =
    "id,label,creator_kind,creator_id,conversation,interval_ms,next_due,state,created_at";

fn party(kind: String, id: Option<String>) -> Party {
    Party { kind, id }
}

fn timer_item(row: &Row<'_>) -> rusqlite::Result<TimerItem> {
    let interval: Option<i64> = row.get(5)?;
    Ok(TimerItem {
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

fn notice_item(row: &Row<'_>) -> rusqlite::Result<NoticeItem> {
    let occurrences: i64 = row.get(5)?;
    Ok(NoticeItem {
        id: row.get::<_, i64>(0)?.to_string(),
        timer_id: row.get(1)?,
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

const NOTICE_SELECT: &str = "SELECT n.id, n.timer_id, t.label, n.due_at, n.fired_at, n.occurrences, \
     n.acknowledged_at, t.creator_kind, t.creator_id, t.conversation \
     FROM timer_notice n JOIN timer t ON t.id = n.timer_id";

fn timer_by_id(tx: &Transaction<'_>, id: &str) -> rusqlite::Result<Option<TimerItem>> {
    tx.query_row(
        &format!("SELECT {TIMER_COLUMNS} FROM timer WHERE id=?1"),
        [id],
        timer_item,
    )
    .optional()
}

impl Store {
    /// Stores a new active timer, unless `max_active` timers are already active.
    pub(crate) async fn create_timer(
        &self,
        timer: NewTimerRow,
        max_active: i64,
    ) -> Result<Option<TimerItem>, StoreError> {
        self.write(move |tx| {
            let active: i64 =
                tx.query_row("SELECT count(*) FROM timer WHERE state='active'", [], |r| {
                    r.get(0)
                })?;
            if active >= max_active {
                return Ok(None);
            }
            let kind = if timer.persona.is_some() { "persona" } else { "owner" };
            tx.execute(
                "INSERT INTO timer(id,label,creator_kind,creator_id,conversation,interval_ms,next_due,state,created_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,'active',?8)",
                params![
                    timer.id,
                    timer.label,
                    kind,
                    timer.persona,
                    timer.conversation,
                    timer.interval_ms,
                    timer.first_due,
                    timer.created_at
                ],
            )?;
            timer_by_id(tx, &timer.id)
        })
        .await
    }

    /// Cancels timer `id` if it is active and, when `persona` is given, set by that persona.
    /// Its unread notice stays for the owner to acknowledge.
    pub(crate) async fn cancel_timer(
        &self,
        id: String,
        persona: Option<String>,
    ) -> Result<(Cancelled, Option<TimerItem>), StoreError> {
        self.write(move |tx| {
            let Some(timer) = timer_by_id(tx, &id)? else {
                return Ok((Cancelled::Missing, None));
            };
            let theirs = persona
                .as_deref()
                .is_none_or(|p| timer.created_by.id.as_deref() == Some(p));
            if !theirs {
                // Another persona's timer is not its to see either.
                return Ok((Cancelled::Missing, None));
            }
            if timer.state != "active" {
                return Ok((Cancelled::Refused, Some(timer)));
            }
            tx.execute(
                "UPDATE timer SET state='cancelled', next_due=NULL WHERE id=?1 AND state='active'",
                [&id],
            )?;
            Ok((Cancelled::Done, timer_by_id(tx, &id)?))
        })
        .await
    }

    /// Fires every active timer due at `now`: one notice per timer (an unread one counts the new
    /// occurrences), a one-shot done, a recurring one advanced past `now`. Returns how many
    /// timers fired.
    pub(crate) async fn fire_due_timers(&self, now: i64) -> Result<usize, StoreError> {
        self.write(move |tx| {
            let due: Vec<(String, Option<i64>, i64)> = tx
                .prepare(
                    "SELECT id, interval_ms, next_due FROM timer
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
                    "UPDATE timer_notice SET due_at=?2, fired_at=?3, occurrences=occurrences+?4
                     WHERE timer_id=?1 AND acknowledged_at IS NULL",
                    params![id, last, now, occurrences],
                )?;
                if counted == 0 {
                    tx.execute(
                        "INSERT INTO timer_notice(timer_id,due_at,fired_at,occurrences)
                         VALUES (?1,?2,?3,?4)",
                        params![id, last, now, occurrences],
                    )?;
                }
                match following {
                    Some(next) => tx.execute(
                        "UPDATE timer SET next_due=?2 WHERE id=?1",
                        params![id, next],
                    )?,
                    None => tx.execute(
                        "UPDATE timer SET state='done', next_due=NULL WHERE id=?1",
                        [id],
                    )?,
                };
            }
            Ok(due.len())
        })
        .await
    }

    /// When the next active timer is due, in milliseconds since the epoch.
    pub(crate) fn next_timer_due(&self) -> Result<Option<i64>, StoreError> {
        self.read(|tx| {
            tx.query_row(
                "SELECT min(next_due) FROM timer WHERE state='active'",
                [],
                |r| r.get(0),
            )
        })
    }

    /// Timers newest first: the active ones only, or all; a persona's own only when given.
    pub(crate) fn timers(
        &self,
        active_only: bool,
        persona: Option<String>,
    ) -> Result<Vec<TimerItem>, StoreError> {
        self.read(|tx| {
            tx.prepare(&format!(
                "SELECT {TIMER_COLUMNS} FROM timer
                 WHERE (?1 = 0 OR state='active')
                   AND (?2 IS NULL OR (creator_kind='persona' AND creator_id=?2))
                 ORDER BY created_at DESC, id DESC LIMIT ?3"
            ))?
            .query_map(
                params![i64::from(active_only), persona, LIST_LIMIT as i64],
                timer_item,
            )?
            .collect()
        })
    }

    /// Notices newest first: the unread ones only, or all; a persona's own only when given.
    pub(crate) fn notices(
        &self,
        unread_only: bool,
        persona: Option<String>,
    ) -> Result<Vec<NoticeItem>, StoreError> {
        self.read(|tx| {
            tx.prepare(&format!(
                "{NOTICE_SELECT}
                 WHERE (?1 = 0 OR n.acknowledged_at IS NULL)
                   AND (?2 IS NULL OR (t.creator_kind='persona' AND t.creator_id=?2))
                 ORDER BY n.fired_at DESC, n.id DESC LIMIT ?3"
            ))?
            .query_map(
                params![i64::from(unread_only), persona, LIST_LIMIT as i64],
                notice_item,
            )?
            .collect()
        })
    }

    /// Marks notice `id` read at `now`; a notice already read keeps its time.
    pub(crate) async fn acknowledge_notice(
        &self,
        id: i64,
        now: i64,
    ) -> Result<Option<NoticeItem>, StoreError> {
        self.write(move |tx| {
            tx.execute(
                "UPDATE timer_notice SET acknowledged_at=?2 WHERE id=?1 AND acknowledged_at IS NULL",
                params![id, now],
            )?;
            tx.query_row(&format!("{NOTICE_SELECT} WHERE n.id=?1"), [id], notice_item)
                .optional()
        })
        .await
    }
}
