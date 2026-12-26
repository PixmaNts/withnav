//! The daily run cap of a workflow, and the owner's day it is counted on. Every trigger asks
//! here, inside its own transaction.
#![allow(clippy::disallowed_macros)]

use assistant_api::web::CapHit;
use assistant_core::time::instant;
use assistant_core::time::zone::{self, DEFAULT_ZONE, Resolved, Zone};
use rusqlite::{OptionalExtension, Transaction, params};
use time::OffsetDateTime;

use super::{Store, StoreError};

/// The stable reason a trigger gives when the workflow's daily run cap is reached.
pub(crate) const RUNS_PER_DAY_REACHED: &str = "runs_per_day_reached";

/// The active version's `limits.runs_per_day`, when it sets one.
fn cap_of(tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<Option<i64>> {
    let cap: Option<Option<i64>> = tx
        .query_row(
            "SELECT CASE WHEN json_valid(v.definition) THEN
                    json_extract(v.definition,'$.limits.runs_per_day')
                  END
             FROM workflow w
             JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=w.id
               AND v.version=w.active_version
             WHERE w.id=?1",
            [workflow],
            |r| r.get(0),
        )
        .optional()?;
    Ok(cap.flatten().filter(|n| *n > 0))
}

/// Where `engine.db` keeps the owner's zone, for the transactions that count a day.
const OWNER: &str = "owner";
const TIMEZONE: &str = "timezone";

pub(in crate::store) fn owner_zone_name(tx: &Transaction<'_>) -> rusqlite::Result<Option<String>> {
    tx.query_row(
        "SELECT value FROM kv_entry WHERE owner_kind=?1 AND owner_id='' AND key=?2",
        [OWNER, TIMEZONE],
        |r| r.get(0),
    )
    .optional()
}

impl Store {
    pub(crate) fn owner_zone_name(&self) -> Result<Option<String>, StoreError> {
        self.read(owner_zone_name)
    }

    /// Keeps the owner's zone, and moves in the same transaction what is due at an hour of it.
    pub(crate) async fn save_owner_zone(
        &self,
        name: &'static str,
        now: i64,
    ) -> Result<(), StoreError> {
        self.write(move |tx| {
            // The same zone, set again at each start, moves nothing.
            if owner_zone_name(tx)?.as_deref().unwrap_or(DEFAULT_ZONE) != name {
                crate::store::missions::rezone_meetings(tx, name, now)?;
            }
            tx.execute(
                "INSERT INTO kv_entry(owner_kind,owner_id,key,size,value)
                 VALUES (?1,'',?2,length(?3),?3)
                 ON CONFLICT(owner_kind,owner_id,key) DO UPDATE
                 SET size=excluded.size, value=excluded.value",
                [OWNER, TIMEZONE, name],
            )?;
            Ok(())
        })
        .await
    }
}

impl Store {
    /// The workflows whose daily cap stopped something, by workflow then day.
    pub(crate) fn cap_hits(&self) -> Result<Vec<CapHit>, StoreError> {
        self.read(|tx| {
            tx.prepare(
                "SELECT owner_id,key,CAST(value AS INTEGER) FROM kv_entry
                 WHERE owner_kind='cap.hit' ORDER BY owner_id,key",
            )?
            .query_map([], |r| {
                Ok(CapHit {
                    workflow_id: r.get(0)?,
                    day: r.get(1)?,
                    runs_per_day: r.get(2)?,
                })
            })?
            .collect()
        })
    }
}

/// The bounds of the owner's local day holding `now_ms`, and its date.
fn day_bounds(tx: &Transaction<'_>, now_ms: i64) -> rusqlite::Result<(i64, i64, String)> {
    let invalid = || rusqlite::Error::InvalidQuery;
    let instant = instant::from_ms(now_ms).ok_or_else(invalid)?;
    let name = owner_zone_name(tx)?.unwrap_or_else(|| DEFAULT_ZONE.to_owned());
    let (_, zone): (_, &dyn Zone) = zone::named_zone(&name).ok_or_else(invalid)?;
    let local = zone::to_local(instant, zone).map_err(|_| invalid())?;
    let date = local.date();
    let next = date.next_day().ok_or_else(invalid)?;
    let midnight =
        |date: time::Date| match zone::resolve(date.with_time(time::Time::MIDNIGHT), zone) {
            Ok(Resolved::One(at) | Resolved::Twice(at, _)) => Ok(at),
            Ok(Resolved::Skipped { next }) => Ok(next),
            Err(_) => Err(invalid()),
        };
    let ms =
        |at: OffsetDateTime| -> rusqlite::Result<i64> { instant::to_ms(at).ok_or_else(invalid) };
    let day = format!(
        "{:04}-{:02}-{:02}",
        date.year(),
        u8::from(date.month()),
        date.day()
    );
    Ok((ms(midnight(date)?)?, ms(midnight(next)?)?, day))
}

/// The workflow's cap and the runs it has already counted for the day of the owner, counting
/// runs whose event was received between its midnights.
fn cap_count(
    tx: &Transaction<'_>,
    workflow: &str,
    now_ms: i64,
) -> rusqlite::Result<Option<(i64, i64)>> {
    let Some(cap) = cap_of(tx, workflow)? else {
        return Ok(None);
    };
    let (start, end, _) = day_bounds(tx, now_ms)?;
    let runs: i64 = tx.query_row(
        "SELECT count(*) FROM run r JOIN event e ON e.admission_id=r.event_admission_id
         WHERE r.workflow_id=?1 AND e.received>=?2 AND e.received<?3",
        params![workflow, start, end],
        |r| r.get(0),
    )?;
    Ok(Some((cap, runs)))
}

/// Whether `workflow`'s daily cap stops one more run now. When it does, the hit is recorded, so
/// a trigger cannot refuse for this reason without the owner being told.
pub(crate) fn stopped_by_cap(
    tx: &Transaction<'_>,
    workflow: &str,
    now_ms: i64,
) -> rusqlite::Result<bool> {
    let reached = cap_reached(tx, workflow, now_ms)?;
    if reached {
        record_cap_hit(tx, workflow, now_ms)?;
    }
    Ok(reached)
}

/// Whether `workflow` has reached `limits.runs_per_day` of its active version for the current
/// day of the owner, counting runs whose event was received between its midnights.
fn cap_reached(tx: &Transaction<'_>, workflow: &str, now_ms: i64) -> rusqlite::Result<bool> {
    Ok(matches!(
        cap_count(tx, workflow, now_ms)?,
        Some((cap, runs)) if runs >= cap
    ))
}

/// How many more runs `workflow` may still admit today under its cap, when it sets one.
pub(in crate::store) fn cap_remaining(
    tx: &Transaction<'_>,
    workflow: &str,
    now_ms: i64,
) -> rusqlite::Result<Option<i64>> {
    Ok(cap_count(tx, workflow, now_ms)?.map(|(cap, runs)| (cap - runs).max(0)))
}

/// Records that `workflow`'s cap stopped something on the owner's day of `now_ms`, once per day,
/// for the alert line and its key.
fn record_cap_hit(tx: &Transaction<'_>, workflow: &str, now_ms: i64) -> rusqlite::Result<()> {
    let Some(cap) = cap_of(tx, workflow)? else {
        return Ok(());
    };
    let (_, _, day) = day_bounds(tx, now_ms)?;
    let value = cap.to_string();
    tx.execute(
        "INSERT INTO kv_entry(owner_kind,owner_id,key,size,value)
         VALUES ('cap.hit',?1,?2,length(?3),?3)
         ON CONFLICT(owner_kind,owner_id,key) DO NOTHING",
        params![workflow, day, value],
    )?;
    Ok(())
}
