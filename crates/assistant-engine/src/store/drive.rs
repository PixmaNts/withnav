//! What the run driver (`workers::drive`) reads of a claimed run: its pinned definition, and the
//! event that started it with the source it was admitted from and its approved kind.
#![allow(clippy::disallowed_macros)]

use rusqlite::{OptionalExtension, params};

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

    /// Whether `run_id` was started by an event admitted from `source`.
    pub(crate) fn run_from_source(
        &self,
        run_id: String,
        source: &'static str,
    ) -> Result<bool, StoreError> {
        self.read(move |tx| {
            tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM run r JOIN event e ON e.admission_id=r.event_admission_id
                   WHERE r.id=?1 AND e.source_id=?2)",
                params![run_id, source],
                |r| r.get(0),
            )
        })
    }
}
