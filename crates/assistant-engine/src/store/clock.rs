//! The clock's occurrences as events: the `clock` source and the `clock.once@1` kind, the
//! approved workflows still waiting for their instant, and the admission of one instant for the
//! one workflow version that names it, through the real admission transaction. A paused workflow
//! keeps its outstanding instant without taking it, whatever the instant's age, until the resume.
#![allow(clippy::disallowed_macros)]

use std::sync::{Arc, Mutex};

use assistant_api::input::Admission;
use rusqlite::{Transaction, params};

use super::admission::{BatchError, Policy, SourceProof};
use super::demo::{StoredDefinition, pinned_allowance_ms};
use super::{Store, StoreError};
use crate::admission::ParsedEvent;
use crate::clock::{KIND, KIND_VERSION, SOURCE};
use crate::ports::clock::Clock;

/// One workflow version whose instant has not been admitted yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pending {
    pub(crate) workflow: String,
    pub(crate) version: i64,
    /// The instant as the version writes it.
    pub(crate) at: String,
}

/// The pending clock instants in `tx`, for all workflows or one named `workflow`.
pub(crate) fn pending_clock_in(
    tx: &Transaction<'_>,
    workflow: Option<&str>,
) -> rusqlite::Result<Vec<Pending>> {
    tx.prepare(
        "SELECT w.id, w.active_version, json_extract(v.definition,'$.subscribe[0].at')
         FROM workflow w
         JOIN subscription s ON s.workflow_id=w.id AND s.kind=?1 AND s.kind_version=?2
         JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=w.id AND v.version=w.active_version
         WHERE NOT EXISTS (SELECT 1 FROM event e WHERE e.source_id=?3
           AND e.event_id='once:' || w.id || ':' || w.active_version)
           AND NOT EXISTS (SELECT 1 FROM kv_entry k WHERE k.owner_kind='clock.skip'
             AND k.owner_id=w.id AND k.key=CAST(w.active_version AS TEXT))
           AND (?4 IS NULL OR w.id=?4)
         ORDER BY w.id",
    )?
    .query_map(params![KIND, KIND_VERSION, SOURCE, workflow], |r| {
        Ok(Pending {
            workflow: r.get(0)?,
            version: r.get(1)?,
            at: r.get(2)?,
        })
    })?
    .collect()
}

/// Admits the instant of `workflow`'s version `version`, for that workflow alone, never before
/// `due_ms`, and only while the workflow is enabled at that version with its persona not paused:
/// otherwise nothing is stored and the instant keeps waiting.
struct ClockPolicy {
    workflow: String,
    version: i64,
    at: String,
    due_ms: i64,
}

impl Policy for ClockPolicy {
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
        if super::webhook::pause::paused(tx, &self.workflow)? {
            return Ok(vec![format!("{} is paused", self.workflow)]);
        }
        let takes: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM workflow w
               JOIN subscription s ON s.workflow_id=w.id AND s.kind=?2 AND s.kind_version=?3
               JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=w.id AND v.version=w.active_version
               LEFT JOIN persona p ON p.id=w.persona_id
             WHERE w.id=?1 AND w.state='enabled' AND w.active_version=?4
               AND (p.state IS NULL OR p.state<>'paused')
               AND NOT EXISTS(SELECT 1 FROM kv_entry k WHERE k.owner_kind='clock.skip'
                 AND k.owner_id=w.id AND k.key=CAST(w.active_version AS TEXT))
               AND json_extract(v.definition,'$.subscribe[0].at')=?5)",
            params![self.workflow, KIND, KIND_VERSION, self.version, self.at],
            |r| r.get(0),
        )?;
        if !takes {
            return Ok(vec![format!(
                "{} does not take its instant now: not enabled at version {}, or its persona is paused",
                self.workflow, self.version
            )]);
        }
        if super::webhook::pause::cap_reached(tx, &self.workflow, now)? {
            super::webhook::pause::record_cap_hit(tx, &self.workflow, now)?;
            super::webhook::pause::record_clock_skip(tx, &self.workflow, self.version)?;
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
    /// Installs the clock source and the `clock.once@1` kind when they are not there yet.
    pub(crate) async fn install_clock(&self, kind: StoredDefinition) -> Result<(), StoreError> {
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

    /// The workflows' active versions subscribed to the clock whose instant has not been
    /// admitted yet, whatever their state: one disabled or with a paused persona waits.
    pub(crate) fn pending_clock(&self) -> Result<Vec<Pending>, StoreError> {
        self.read(|tx| pending_clock_in(tx, None))
    }

    /// Admits `pending`'s instant, due at `due_ms`: one version-pinned run of that workflow, or
    /// the first admission's id when another wake got there first.
    pub(crate) async fn admit_clock(
        &self,
        pending: Pending,
        due_ms: i64,
        clock: Arc<dyn Clock>,
    ) -> Result<Admission<String>, StoreError> {
        let bytes = crate::clock::event(&pending.workflow, pending.version, &pending.at);
        let event = ParsedEvent::parse(&bytes)
            .map_err(|_| StoreError::Input("a clock occurrence did not parse"))?;
        let outcome = Arc::new(Mutex::new(None));
        let captured = outcome.clone();
        let proof = SourceProof {
            source_id: SOURCE.into(),
            credential_id: SOURCE.into(),
            credential_version: 1,
            signed_at_seconds: None,
        };
        let policy = ClockPolicy {
            workflow: pending.workflow,
            version: pending.version,
            at: pending.at,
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
