//! The clock's occurrences in the store: the approved workflows that wait for one, and the
//! admission of one occurrence for the one workflow version that names it.
//!
//! An admitted occurrence has an event receipt; a skipped one has only a private cursor. A
//! paused workflow takes neither while the pause holds, so what waited is computed again after
//! the resume.
#![allow(clippy::disallowed_macros)]

use crate::ids::sql_clock_receipt;

use bosco_core::time::cron::Due;
use bosco_core::time::instant;
use rusqlite::{Row, Transaction, params};
use time::OffsetDateTime;

use super::{Store, StoreError, admission};
use crate::clock::{CRON_KIND, KIND_VERSION, ONCE_KIND, Timing};

/// One workflow version subscribed to the clock that may still fire, with where it stands.
pub(crate) struct Pending {
    pub(crate) workflow: String,
    pub(crate) version: i64,
    pub(crate) timing: Timing,
    /// The last instant handled, in Unix milliseconds ([`crate::clock::handled_until`]).
    pub(crate) since: Option<i64>,
}

impl Pending {
    /// What a scan at `cutoff` would admit: the one calculation of the worker, the pause's
    /// preview and a restore.
    pub(crate) fn due(&self, cutoff: i64) -> Due {
        self.timing.due(self.since, cutoff)
    }
}

/// The row's pending version; `None` for an instant already admitted.
fn pending(row: &Row<'_>) -> rusqlite::Result<Option<Pending>> {
    let workflow: String = row.get(0)?;
    let version = row.get(1)?;
    let definition: String = row.get(2)?;
    let Some(timing) = serde_json::from_str(&definition)
        .ok()
        .and_then(|definition| Timing::of(&definition))
    else {
        return Ok(None);
    };
    let receipt: Option<String> = row.get(4)?;
    if receipt.is_some() && matches!(timing, Timing::Once { .. }) {
        return Ok(None);
    }
    let last = receipt.and_then(|id| crate::clock::occurrence_of(&id, &workflow, version));
    let skipped = row.get(5)?;
    let since = match &timing {
        Timing::Once { .. } => skipped,
        Timing::Recurring(_) => crate::clock::handled_until(row.get(3)?, last, skipped),
    };
    Ok(Some(Pending {
        workflow,
        version,
        timing,
        since,
    }))
}

/// The versions waiting in `tx`, whatever their state, for all workflows or one named
/// `workflow`: one disabled or with a paused persona waits for its occurrences.
pub(crate) fn pending_clock_in(
    tx: &Transaction<'_>,
    workflow: Option<&str>,
) -> rusqlite::Result<Vec<Pending>> {
    tx.prepare(concat!(
        "SELECT w.id, w.active_version, v.definition, v.approved_at, ",
        sql_clock_receipt!("w.id", "w.active_version"),
        ", CAST(k.value AS INTEGER)
         FROM workflow w
         JOIN subscription s ON s.workflow_id=w.id AND s.kind IN (?1,?2) AND s.kind_version=?3
         JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=w.id AND v.version=w.active_version
         LEFT JOIN kv_entry k ON k.owner_kind='clock.skip' AND k.owner_id=w.id
            AND k.key=CAST(w.active_version AS TEXT)
         WHERE (?4 IS NULL OR w.id=?4)
         ORDER BY w.id"
    ))?
    .query_map(
        params![ONCE_KIND, CRON_KIND, KIND_VERSION, workflow],
        pending,
    )?
    .filter_map(Result::transpose)
    .collect()
}

/// Marks what `workflow`'s `version` had due through `through_ms` as never to run; the cursor
/// never goes backwards.
pub(super) fn record_clock_skip(
    tx: &Transaction<'_>,
    workflow: &str,
    version: i64,
    through_ms: i64,
) -> rusqlite::Result<()> {
    let value = through_ms.to_string();
    tx.execute(
        "INSERT INTO kv_entry(owner_kind,owner_id,key,size,value)
         VALUES ('clock.skip',?1,?2,length(?3),?3)
         ON CONFLICT(owner_kind,owner_id,key) DO UPDATE
         SET size=excluded.size, value=excluded.value
         WHERE CAST(excluded.value AS INTEGER) > CAST(kv_entry.value AS INTEGER)",
        params![workflow, version.to_string(), value],
    )?;
    Ok(())
}

/// Whether `workflow` takes an occurrence now: enabled at `version`, neither it nor its persona
/// paused.
fn takes(tx: &Transaction<'_>, workflow: &str, version: i64) -> rusqlite::Result<bool> {
    if super::pause::paused(tx, workflow)? {
        return Ok(false);
    }
    tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM workflow w
           LEFT JOIN persona p ON p.id=w.persona_id
         WHERE w.id=?1 AND w.state='enabled' AND w.active_version=?2
           AND (p.state IS NULL OR p.state<>'paused'))",
        params![workflow, version],
        |r| r.get(0),
    )
}

/// What admitting an occurrence did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Occurrence {
    Admitted,
    /// It was admitted before, or it never runs: the owner skipped it, or the daily cap did.
    Passed,
    /// The workflow does not take it now: it waits, and those after it.
    Waits,
}

/// Whether what `workflow`'s `version` had due at `due_ms` was marked as never to run.
fn skipped(
    tx: &Transaction<'_>,
    workflow: &str,
    version: i64,
    due_ms: i64,
) -> rusqlite::Result<bool> {
    tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM kv_entry WHERE owner_kind='clock.skip' AND owner_id=?1
           AND key=?2 AND CAST(value AS INTEGER)>=?3)",
        params![workflow, version.to_string(), due_ms],
        |r| r.get(0),
    )
}

impl Store {
    pub(crate) fn pending_clock(&self) -> Result<Vec<Pending>, StoreError> {
        self.read(|tx| pending_clock_in(tx, None))
    }

    /// Records a skipped window, only if the workflow still takes occurrences.
    pub(crate) async fn skip_clock_window(
        &self,
        workflow: String,
        version: i64,
        cutoff: i64,
    ) -> Result<(), StoreError> {
        self.write(move |tx| {
            if takes(tx, &workflow, version)? {
                record_clock_skip(tx, &workflow, version, cutoff)?;
            }
            Ok(())
        })
        .await
    }

    /// Admits `pending`'s `occurrence`, come at `now`, for that workflow alone.
    pub(crate) async fn admit_clock(
        &self,
        pending: &Pending,
        occurrence: OffsetDateTime,
        now: i64,
    ) -> Result<Occurrence, StoreError> {
        let due_ms =
            instant::to_ms(occurrence).ok_or(StoreError::Input("the clock is out of range"))?;
        let (workflow, version) = (pending.workflow.clone(), pending.version);
        let event = pending.timing.event(&workflow, version, occurrence);
        self.write(move |tx| {
            if admission::already_stored(tx, &event)?.is_some() {
                return Ok(Occurrence::Passed);
            }
            if !takes(tx, &workflow, version)? {
                return Ok(Occurrence::Waits);
            }
            // The owner may have brought the workflow back after this scan computed the
            // occurrence: it belongs to the time the workflow was retired.
            if skipped(tx, &workflow, version, due_ms)? {
                return Ok(Occurrence::Passed);
            }
            if super::limits::stopped_by_cap(tx, &workflow, now)? {
                record_clock_skip(tx, &workflow, version, due_ms)?;
                return Ok(Occurrence::Passed);
            }
            admission::store_for(tx, &event, now, &[(workflow, version)])?;
            Ok(Occurrence::Admitted)
        })
        .await
    }
}
