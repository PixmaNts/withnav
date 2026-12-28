//! The clock's occurrences in the store: the `clock` source and its two kinds, the approved
//! workflows that wait for an occurrence, and the admission of one occurrence for the one
//! workflow version that names it, through the real admission transaction.
//!
//! An admitted occurrence has an event receipt; a skipped one has only a private cursor. A
//! paused workflow takes neither while the pause holds, so what waited is computed again after
//! the resume.
#![allow(clippy::disallowed_macros)]

use crate::ids::sql_clock_receipt;
use std::sync::Arc;

use bosco_core::input::Admission;
use bosco_core::time::cron::Due;
use bosco_core::time::instant;
use rusqlite::{Row, Transaction, params};
use time::OffsetDateTime;

use super::admission::{Policy, SourceProof};
use super::definitions::StoredDefinition;
use super::{Store, StoreError};
use crate::admission::ParsedEvent;
use crate::clock::{CRON_KIND, KIND_VERSION, ONCE_KIND, SOURCE, Timing};
use crate::ports::clock::Clock;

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
    if super::webhook::pause::paused(tx, workflow)? {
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

/// Admits one occurrence of `workflow`'s version `version`, for that workflow alone, never
/// before `due_ms`, and only while the workflow takes it: otherwise nothing is stored and the
/// occurrence keeps waiting.
struct ClockPolicy {
    workflow: String,
    version: i64,
    due_ms: i64,
}

impl Policy for ClockPolicy {
    fn recheck(
        &self,
        _: &Transaction<'_>,
        proof: &SourceProof,
        now: i64,
    ) -> rusqlite::Result<bool> {
        Ok(proof.is_internal(SOURCE) && now >= self.due_ms)
    }

    fn accepts_new(
        &self,
        tx: &Transaction<'_>,
        _: &str,
        _: &ParsedEvent,
        now: i64,
    ) -> rusqlite::Result<Vec<String>> {
        if !takes(tx, &self.workflow, self.version)? {
            return Ok(vec![format!(
                "{} does not take its occurrence now: not enabled at version {}, or paused",
                self.workflow, self.version
            )]);
        }
        // The owner brought the workflow back after this scan computed the occurrence: it
        // belongs to the time the workflow was retired and never runs.
        let skipped: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM kv_entry WHERE owner_kind='clock.skip' AND owner_id=?1
               AND key=?2 AND CAST(value AS INTEGER)>=?3)",
            params![self.workflow, self.version.to_string(), self.due_ms],
            |r| r.get(0),
        )?;
        if skipped {
            return Ok(vec![format!("{} skips that occurrence", self.workflow)]);
        }
        if super::limits::stopped_by_cap(tx, &self.workflow, now)? {
            record_clock_skip(tx, &self.workflow, self.version, self.due_ms)?;
            return Ok(vec![super::limits::RUNS_PER_DAY_REACHED.into()]);
        }
        Ok(Vec::new())
    }

    fn routes(&self, workflow: &str) -> bool {
        workflow == self.workflow
    }
}

impl Store {
    /// Installs the clock source and its kinds when they are not there yet.
    pub(crate) async fn install_clock(
        &self,
        kinds: [StoredDefinition; 2],
    ) -> Result<(), StoreError> {
        self.write(move |tx| {
            tx.execute(
                "INSERT INTO source(id,kind) VALUES (?1,'clock') ON CONFLICT(id) DO NOTHING",
                [SOURCE],
            )?;
            for kind in &kinds {
                tx.execute(
                    "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition)
                     VALUES ('event_kind',?1,?2,?3,?4) ON CONFLICT DO NOTHING",
                    params![kind.id, KIND_VERSION, kind.hash, kind.text],
                )?;
            }
            Ok(())
        })
        .await
    }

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

    /// Admits `pending`'s `occurrence`: one version-pinned run of that workflow, or the first
    /// admission's id when another wake got there first.
    pub(crate) async fn admit_clock(
        &self,
        pending: &Pending,
        occurrence: OffsetDateTime,
        clock: Arc<dyn Clock>,
    ) -> Result<Admission<String>, StoreError> {
        let due_ms =
            instant::to_ms(occurrence).ok_or(StoreError::Input("the clock is out of range"))?;
        let bytes = pending
            .timing
            .event(&pending.workflow, pending.version, occurrence);
        let event = ParsedEvent::parse(&bytes)
            .map_err(|_| StoreError::Input("a clock occurrence did not parse"))?;
        let proof = SourceProof::internal(SOURCE);
        let policy = ClockPolicy {
            workflow: pending.workflow.clone(),
            version: pending.version,
            due_ms,
        };
        self.admit_one(proof, event, clock, Arc::new(policy)).await
    }
}
