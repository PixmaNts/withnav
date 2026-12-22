//! The recurring clock's occurrences as events: the `cron` source and the `clock.cron@1` kind,
//! the approved workflows that wait for their occurrences, and the admission of one occurrence
//! for the one workflow version that names it, through the real admission transaction.
//!
//! An admitted occurrence has an event receipt; a skipped window has only a private cursor. A
//! paused workflow takes neither while the pause holds, so what waited is computed again after
//! the resume by its catch-up policy.
#![allow(clippy::disallowed_macros)]

use std::sync::{Arc, Mutex};

use assistant_api::input::Admission;
use assistant_core::time::cron::{Due, Schedule};
use rusqlite::{Transaction, params};
use serde_json::Value;
use time::OffsetDateTime;

use super::admission::{BatchError, Policy, SourceProof};
use super::demo::{StoredDefinition, pinned_allowance_ms};
use super::{Store, StoreError};
use crate::admission::ParsedEvent;
use crate::cron::{KIND, KIND_VERSION, SOURCE, event};
use crate::ports::clock::Clock;

/// The pending recurring rows in `tx`, for all workflows or one named `workflow`.
pub(crate) fn pending_cron_in(
    tx: &Transaction<'_>,
    workflow: Option<&str>,
) -> rusqlite::Result<Vec<PendingCron>> {
    tx.prepare(
        "SELECT w.id, w.active_version, v.definition,
            (SELECT MAX(c.applied_at) FROM card c
               JOIN definition_change ch ON ch.id=c.change_id
              WHERE ch.target_kind='workflow' AND ch.target_id=w.id
                AND ch.proposed_hash=v.content_hash AND c.state='approved'),
            (SELECT MAX(e.event_id) FROM event e WHERE e.source_id=?3
               AND e.event_id > 'cron:' || w.id || ':' || w.active_version || ':'
               AND e.event_id < 'cron:' || w.id || ':' || w.active_version || ';'
               AND length(e.event_id) = length('cron:' || w.id || ':' || w.active_version || ':') + 20),
            CAST(k.value AS INTEGER)
         FROM workflow w
         JOIN subscription s ON s.workflow_id=w.id AND s.kind=?1 AND s.kind_version=?2
         JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=w.id AND v.version=w.active_version
         LEFT JOIN kv_entry k ON k.owner_kind='cron.skip' AND k.owner_id=w.id
            AND k.key=CAST(w.active_version AS TEXT)
         WHERE (?4 IS NULL OR w.id=?4)
         ORDER BY w.id",
    )?
    .query_map(params![KIND, KIND_VERSION, SOURCE, workflow], |r| {
        Ok(PendingCron {
            workflow: r.get(0)?,
            version: r.get(1)?,
            definition: r.get(2)?,
            activated_ms: r.get(3)?,
            last_event: r.get(4)?,
            skipped_through_ms: r.get(5)?,
        })
    })?
    .collect()
}

/// One workflow version subscribed to the recurring clock, with where its schedule stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PendingCron {
    pub(crate) workflow: String,
    pub(crate) version: i64,
    /// The stored canonical definition text.
    pub(crate) definition: String,
    /// When the approving card was applied, in Unix milliseconds: the schedule starts there.
    pub(crate) activated_ms: Option<i64>,
    /// The id of the last occurrence admitted for this version.
    pub(crate) last_event: Option<String>,
    /// The cutoff of the last scan that skipped a window without admitting an occurrence.
    pub(crate) skipped_through_ms: Option<i64>,
}

/// The schedule a stored cron definition names, or why this build cannot read it.
pub(crate) fn pending_schedule(pending: &PendingCron) -> Option<Schedule> {
    let definition: Value = serde_json::from_str(&pending.definition).ok()?;
    assistant_core::definitions::validator::cron_schedule(&definition)
}

fn at_ms(ms: i64) -> Option<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000).ok()
}

fn ms_of(at: OffsetDateTime) -> Option<i64> {
    i64::try_from(at.unix_timestamp_nanos().div_euclid(1_000_000)).ok()
}

/// What a scan at `cutoff` computes for one recurring workflow: its schedule and the
/// occurrences the catch-up policy would admit now.
#[derive(Clone, Debug)]
pub(crate) struct DueCron {
    pub(crate) schedule: Schedule,
    pub(crate) due: Due,
}

/// The one calculation of what a recurring workflow would admit at `cutoff`: the occurrences
/// after the greatest of its activation, last receipt, skipped-window cursor and in-process
/// remembered scan, reduced by its `catch_up` policy. `None` when the schedule cannot be read
/// or the clock is out of range.
pub(crate) fn due_cron(
    pending: &PendingCron,
    remembered: Option<i64>,
    cutoff: i64,
) -> Option<DueCron> {
    let schedule = pending_schedule(pending)?;
    let receipt = pending
        .last_event
        .as_deref()
        .and_then(|id| crate::cron::occurrence_of(id, &pending.workflow, pending.version))
        .and_then(ms_of);
    let since_ms = [
        pending.activated_ms,
        receipt,
        pending.skipped_through_ms,
        remembered,
    ]
    .into_iter()
    .flatten()
    .max()
    .unwrap_or(cutoff);
    let since = at_ms(since_ms)?;
    let cutoff_at = at_ms(cutoff)?;
    let due = schedule
        .cron
        .due(schedule.zone, since, cutoff_at, schedule.catch_up)
        .ok()?;
    Some(DueCron { schedule, due })
}

/// Advances the skipped-window cursor of `workflow`'s `version` through `through_ms`, never
/// backwards.
pub(super) fn record_cron_skip(
    tx: &Transaction<'_>,
    workflow: &str,
    version: i64,
    through_ms: i64,
) -> rusqlite::Result<()> {
    let value = through_ms.to_string();
    tx.execute(
        "INSERT INTO kv_entry(owner_kind,owner_id,key,size,value)
         VALUES ('cron.skip',?1,?2,length(?3),?3)
         ON CONFLICT(owner_kind,owner_id,key) DO UPDATE
         SET size=excluded.size, value=excluded.value
         WHERE CAST(excluded.value AS INTEGER) > CAST(kv_entry.value AS INTEGER)",
        params![workflow, version.to_string(), value],
    )?;
    Ok(())
}

fn takes_cron(tx: &Transaction<'_>, workflow: &str, version: i64) -> rusqlite::Result<bool> {
    if super::webhook::pause::paused(tx, workflow)? {
        return Ok(false);
    }
    tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM workflow w
           JOIN subscription s ON s.workflow_id=w.id AND s.kind=?2 AND s.kind_version=?3
           LEFT JOIN persona p ON p.id=w.persona_id
         WHERE w.id=?1 AND w.state='enabled' AND w.active_version=?4
           AND (p.state IS NULL OR p.state<>'paused'))",
        params![workflow, KIND, KIND_VERSION, version],
        |r| r.get(0),
    )
}

/// Admits one occurrence of `workflow`'s version `version`, for that workflow alone, never
/// before `due_ms`, and only while the workflow is enabled at that version with its persona not
/// paused: otherwise nothing is stored and the occurrence keeps waiting.
struct CronPolicy {
    workflow: String,
    version: i64,
    due_ms: i64,
}

impl Policy for CronPolicy {
    fn recheck(
        &self,
        _: &Transaction<'_>,
        proof: &SourceProof,
        now: i64,
    ) -> rusqlite::Result<bool> {
        Ok(proof.source_id == SOURCE
            && proof.credential_id == SOURCE
            && proof.credential_version == 1
            && now >= self.due_ms)
    }

    fn accepts_new(
        &self,
        tx: &Transaction<'_>,
        _: &str,
        _: &ParsedEvent,
        now: i64,
    ) -> rusqlite::Result<Vec<String>> {
        let takes = takes_cron(tx, &self.workflow, self.version)?;
        if !takes {
            return Ok(vec![format!(
                "{} does not take its occurrence now: not enabled at version {}, or its persona is paused",
                self.workflow, self.version
            )]);
        }
        // The owner brought the workflow back after this scan computed the occurrence: it
        // belongs to the time the workflow was retired and never runs.
        let skipped: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM kv_entry WHERE owner_kind='cron.skip' AND owner_id=?1
               AND key=?2 AND CAST(value AS INTEGER)>=?3)",
            params![self.workflow, self.version.to_string(), self.due_ms],
            |r| r.get(0),
        )?;
        if skipped {
            return Ok(vec![format!("{} skips that occurrence", self.workflow)]);
        }
        if super::webhook::pause::cap_reached(tx, &self.workflow, now)? {
            super::webhook::pause::record_cap_hit(tx, &self.workflow, now)?;
            record_cron_skip(tx, &self.workflow, self.version, self.due_ms)?;
            return Ok(vec![super::webhook::pause::RUNS_PER_DAY_REACHED.into()]);
        }
        Ok(Vec::new())
    }

    fn allowance_ms(&self, tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<i64> {
        pinned_allowance_ms(tx, workflow)
    }

    fn routes(&self, workflow: &str) -> bool {
        workflow == self.workflow
    }
}

impl Store {
    /// Installs the `cron` source and the `clock.cron@1` kind when they are not there yet.
    pub(crate) async fn install_cron(&self, kind: StoredDefinition) -> Result<(), StoreError> {
        self.write(move |tx| {
            tx.execute(
                "INSERT INTO source(id,kind) VALUES (?1,'clock') ON CONFLICT(id) DO NOTHING",
                [SOURCE],
            )?;
            tx.execute(
                "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition)
                 VALUES ('event_kind',?1,?2,?3,?4) ON CONFLICT DO NOTHING",
                params![kind.id, KIND_VERSION, kind.hash, kind.text],
            )?;
            Ok(())
        })
        .await
    }

    /// The workflows' active versions subscribed to the recurring clock, whatever their state:
    /// one disabled or with a paused persona waits for its occurrences. Event ids sort by
    /// instant within one version's prefix, and `;` is the character after `:`, so the range
    /// `(prefix, prefix with ;)` holds that version's occurrences; a workflow id may itself
    /// contain `:`, so only an id of the prefix and one 20-character instant counts.
    pub(crate) fn pending_cron(&self) -> Result<Vec<PendingCron>, StoreError> {
        self.read(|tx| pending_cron_in(tx, None))
    }

    /// Records a skipped window, only if the schedule still takes occurrences.
    pub(crate) async fn skip_cron_window(
        &self,
        workflow: String,
        version: i64,
        cutoff: i64,
    ) -> Result<bool, StoreError> {
        self.write(move |tx| {
            if !takes_cron(tx, &workflow, version)? {
                return Ok(false);
            }
            record_cron_skip(tx, &workflow, version, cutoff)?;
            Ok(true)
        })
        .await
    }

    /// Admits `occurrence` of `workflow`'s version `version`, due at `due_ms`: one
    /// version-pinned run of that workflow, or the first admission's id when another wake got
    /// there first.
    pub(crate) async fn admit_cron(
        &self,
        workflow: String,
        version: i64,
        occurrence: OffsetDateTime,
        due_ms: i64,
        clock: Arc<dyn Clock>,
    ) -> Result<Admission<String>, StoreError> {
        let bytes = event(&workflow, version, occurrence);
        let event = ParsedEvent::parse(&bytes)
            .map_err(|_| StoreError::Input("a cron occurrence did not parse"))?;
        let outcome = Arc::new(Mutex::new(None));
        let captured = outcome.clone();
        let proof = SourceProof {
            source_id: SOURCE.into(),
            credential_id: SOURCE.into(),
            credential_version: 1,
            signed_at_seconds: None,
        };
        let policy = CronPolicy {
            workflow,
            version,
            due_ms,
        };
        self.admit_batch(
            proof,
            vec![event],
            clock,
            Arc::new(policy),
            move |outcomes| {
                *captured.lock().expect("not poisoned") = outcomes.first().cloned();
            },
        )
        .await
        .map_err(|error| match error {
            BatchError::Store(error) => error,
            BatchError::Clock(_) => StoreError::Input("the clock is out of range"),
            BatchError::DiskFloor(_) => StoreError::Input("too little disk space to admit"),
        })?;
        let outcome = outcome.lock().expect("not poisoned").take();
        outcome.ok_or(StoreError::Input("admission returned no outcome"))
    }
}
