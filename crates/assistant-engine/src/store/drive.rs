//! What the run driver (`workers::drive`) reads of a claimed run: its pinned definition, and the
//! event that started it with the source it was admitted from and its approved kind.
#![allow(clippy::disallowed_macros)]

use rusqlite::OptionalExtension;

use super::{Store, StoreError};

/// A claimed run's pinned definition and its event. `kind` is the approved event kind's stored
/// definition (its payload schema and label), when that version is installed.
#[derive(Clone, Debug)]
pub(crate) struct StepContext {
    pub(crate) workflow_id: String,
    pub(crate) definition: String,
    pub(crate) source_id: String,
    pub(crate) occurred: String,
    pub(crate) payload: Option<String>,
    pub(crate) kind: Option<String>,
}

impl Store {
    /// The pinned definition and event of `run_id`, if it has both.
    pub(crate) fn step_context(&self, run_id: String) -> Result<Option<StepContext>, StoreError> {
        self.read(move |tx| {
            tx.query_row(
                "SELECT r.workflow_id, v.definition, e.source_id, e.occurred, e.payload, k.definition FROM run r
                 JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=r.workflow_id AND v.version=r.definition_version
                 JOIN event e ON e.admission_id=r.event_admission_id
                 LEFT JOIN definition_version k ON k.target_kind='event_kind' AND k.target_id=e.kind AND k.version=e.kind_version
                 WHERE r.id=?1",
                [run_id],
                |r| {
                    Ok(StepContext {
                        workflow_id: r.get(0)?,
                        definition: r.get(1)?,
                        source_id: r.get(2)?,
                        occurred: r.get(3)?,
                        payload: r.get(4)?,
                        kind: r.get(5)?,
                    })
                },
            )
            .optional()
        })
    }
}

impl Store {
    /// The results `run_id`'s committed steps recorded, as `(node id, result JSON)`, in commit
    /// order. A result cleared by retention is left out.
    pub(crate) fn node_results(&self, run_id: String) -> Result<Vec<(String, String)>, StoreError> {
        self.read(move |tx| {
            tx.prepare(
                "SELECT node_id, result FROM node_result WHERE run_id=?1 AND result IS NOT NULL ORDER BY rowid",
            )?
            .query_map([run_id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
        })
    }
}

impl Store {
    /// When the last live claim on a run started by an event from `source` expires (Unix
    /// milliseconds), if any run of it is claimed.
    pub(crate) fn latest_claim_expiry(&self, source: String) -> Result<Option<i64>, StoreError> {
        self.read(move |tx| {
            tx.query_row(
                "SELECT MAX(r.claim_expiry) FROM run r JOIN event e ON e.admission_id=r.event_admission_id
                 WHERE r.state='running' AND r.claim_expiry IS NOT NULL AND e.source_id=?1",
                [source],
                |r| r.get(0),
            )
        })
    }
}

impl Store {
    /// Whether `run_id`, claimed by `owner` at `generation` until after `now` and standing at
    /// `node`/`iteration`, may still run under its pinned version: `None` when that claim or
    /// position no longer holds, `Some(false)` when its workflow is no longer enabled at the
    /// run's version.
    pub(crate) fn pinned_at(
        &self,
        run_id: String,
        owner: String,
        generation: i64,
        node: String,
        iteration: i64,
        now: i64,
    ) -> Result<Option<bool>, StoreError> {
        self.read(move |tx| {
            tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM workflow w WHERE w.id=r.workflow_id AND w.state='enabled'
                   AND w.active_version=r.definition_version)
                 FROM run r WHERE r.id=?1 AND r.state='running' AND r.claim_owner=?2
                   AND r.claim_generation=?3 AND r.claim_expiry>?4 AND r.next_node=?5 AND r.iteration=?6",
                rusqlite::params![run_id, owner, generation, now, node, iteration],
                |r| r.get(0),
            )
            .optional()
        })
    }
}
