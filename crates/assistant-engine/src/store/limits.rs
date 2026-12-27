//! The daily run cap of a workflow, and the owner's day it is counted on. Every trigger asks
//! here, inside its own transaction.
#![allow(clippy::disallowed_macros)]

use assistant_api::web::CappedWorkflow;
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
    /// The enabled workflows that reached `limits.runs_per_day` for the current day of the
    /// owner, by id.
    pub(crate) fn capped_workflows(&self, now_ms: i64) -> Result<Vec<CappedWorkflow>, StoreError> {
        self.read(|tx| {
            let ids = tx
                .prepare("SELECT id FROM workflow WHERE state='enabled' ORDER BY id")?
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut capped = Vec::new();
            for workflow_id in ids {
                if let Some((cap, runs)) = cap_count(tx, &workflow_id, now_ms)?
                    && runs >= cap
                {
                    capped.push(CappedWorkflow {
                        workflow_id,
                        runs_per_day: cap.unsigned_abs(),
                    });
                }
            }
            Ok(capped)
        })
    }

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
                crate::store::scheduled_tasks::rezone_triggers(tx, name, now)?;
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

/// The bounds of the owner's local day holding `now_ms`.
fn day_bounds(tx: &Transaction<'_>, now_ms: i64) -> rusqlite::Result<(i64, i64)> {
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
    Ok((ms(midnight(date)?)?, ms(midnight(next)?)?))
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
    let (start, end) = day_bounds(tx, now_ms)?;
    let runs: i64 = tx.query_row(
        "SELECT count(*) FROM run r JOIN event e ON e.admission_id=r.event_admission_id
         WHERE r.workflow_id=?1 AND e.received>=?2 AND e.received<?3",
        params![workflow, start, end],
        |r| r.get(0),
    )?;
    Ok(Some((cap, runs)))
}

/// Whether `workflow` has reached `limits.runs_per_day` of its active version for the current
/// day of the owner, counting runs whose event was received between its midnights.
pub(crate) fn stopped_by_cap(
    tx: &Transaction<'_>,
    workflow: &str,
    now_ms: i64,
) -> rusqlite::Result<bool> {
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
