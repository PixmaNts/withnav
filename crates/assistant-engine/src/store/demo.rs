//! Store operations only a demo home uses: the demonstration source, event kinds, personas and
//! workflows, and the admission of demonstration events.
//!
//! None of this is the production path. A real workflow is installed and enabled only through an
//! approved card (product specification 6.3). The demo installs its two reading workflows enabled
//! at their first version, so that one event runs through the real admission, claim, checkpoint
//! and finish operations, and installs the synthetic invoice kind an approved workflow may
//! subscribe to.
#![allow(clippy::disallowed_macros)]

use super::{
    Store, StoreError,
    admission::{BatchError, Policy, SourceProof},
};
use crate::{admission::ParsedEvent, ports::clock::Clock};
use assistant_api::input::Admission;
use rusqlite::{Transaction, params};
use std::sync::{Arc, Mutex};

/// The source and credential demonstration events are admitted from. Only runs of its events
/// are driven by the engine (`workers::drive`).
pub(crate) const DEMO_SOURCE: &str = "demo";

/// A definition as stored: canonical JSON text and its SHA-256 in lowercase hex.
pub(crate) struct StoredDefinition {
    pub(crate) id: String,
    pub(crate) hash: String,
    pub(crate) text: String,
}

impl StoredDefinition {
    /// `value` in its canonical form, stored under `id`.
    pub(crate) fn of(id: &str, value: &serde_json::Value) -> Result<Self, String> {
        let canonical = assistant_core::canonical::encode(value).map_err(|e| e.to_string())?;
        Ok(Self {
            id: id.into(),
            hash: canonical
                .sha256
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
            text: String::from_utf8(canonical.bytes).map_err(|e| e.to_string())?,
        })
    }
}

/// A demonstration workflow: its first version, its persona and the event kind it subscribes to.
pub(crate) struct DemoWorkflow {
    pub(crate) definition: StoredDefinition,
    pub(crate) persona: String,
    pub(crate) kind: String,
    pub(crate) kind_version: i64,
}

/// Everything a demo home holds besides its tasks: the event kinds (each at its version) and the
/// demonstration workflows, whose personas are recorded with them.
pub(crate) struct DemoCatalogue {
    pub(crate) kinds: Vec<(StoredDefinition, i64)>,
    pub(crate) workflows: Vec<DemoWorkflow>,
}

/// Admits only the demonstration source; its allowance is the pinned definition's.
struct DemoPolicy;

impl Policy for DemoPolicy {
    fn recheck(&self, _: &Transaction<'_>, proof: &SourceProof, _: i64) -> rusqlite::Result<bool> {
        Ok(proof.source_id == DEMO_SOURCE
            && proof.credential_id == DEMO_SOURCE
            && proof.credential_version == 1)
    }
    fn accepts_new(
        &self,
        _: &Transaction<'_>,
        _: &str,
        _: &ParsedEvent,
        _: i64,
    ) -> rusqlite::Result<Vec<String>> {
        Ok(vec![])
    }
    fn allowance_ms(&self, tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<i64> {
        pinned_allowance_ms(tx, workflow)
    }
}

/// The allowance, in milliseconds, of `workflow`'s active version.
pub(super) fn pinned_allowance_ms(tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<i64> {
    {
        tx.query_row(
            "SELECT json_extract(v.definition,'$.limits.allowance_s') * 1000 FROM workflow w
             JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=w.id AND v.version=w.active_version
             WHERE w.id=?1",
            [workflow],
            |r| r.get(0),
        )
    }
}

impl Store {
    /// Install the demonstration source, event kinds and workflows (with their personas) not there
    /// yet, in one transaction; returns how many workflows it created. Each workflow is enabled
    /// at version 1, linked to its persona, and subscribed, without a condition, to its kind.
    pub(crate) async fn install_demo(&self, catalogue: DemoCatalogue) -> Result<usize, StoreError> {
        self.write(move |tx| {
            tx.execute(
                "INSERT INTO source(id,kind) VALUES (?1,'demo') ON CONFLICT(id) DO NOTHING",
                [DEMO_SOURCE],
            )?;
            for (kind, version) in &catalogue.kinds {
                tx.execute(
                    "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition)
                     VALUES ('event_kind',?1,?2,?3,?4) ON CONFLICT DO NOTHING",
                    params![kind.id, version, kind.hash, kind.text],
                )?;
            }
            let mut created = 0;
            for workflow in &catalogue.workflows {
                let definition = &workflow.definition;
                tx.execute(
                    "INSERT INTO persona(id,state) VALUES (?1,'enabled') ON CONFLICT(id) DO NOTHING",
                    [&workflow.persona],
                )?;
                tx.execute(
                    "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition)
                     VALUES ('workflow',?1,1,?2,?3) ON CONFLICT DO NOTHING",
                    params![definition.id, definition.hash, definition.text],
                )?;
                created += tx.execute(
                    "INSERT INTO workflow(id,persona_id,mode,state,active_version) VALUES (?1,?2,'parallel','enabled',1)
                     ON CONFLICT(id) DO NOTHING",
                    params![definition.id, workflow.persona],
                )?;
                tx.execute(
                    "INSERT INTO subscription(workflow_id,kind,kind_version) VALUES (?1,?2,?3)
                     ON CONFLICT DO NOTHING",
                    params![definition.id, workflow.kind, workflow.kind_version],
                )?;
            }
            Ok(created)
        })
        .await
    }

    /// Admit the demonstration event through the real admission transaction: one version-pinned
    /// run per subscribed workflow, or the first admission's id when it is already there.
    pub(crate) async fn admit_demo_event(
        &self,
        event: ParsedEvent,
        clock: Arc<dyn Clock>,
    ) -> Result<Admission<String>, StoreError> {
        let outcome = Arc::new(Mutex::new(None));
        let captured = outcome.clone();
        let proof = SourceProof {
            source_id: DEMO_SOURCE.into(),
            credential_id: DEMO_SOURCE.into(),
            credential_version: 1,
            signed_at_seconds: None,
        };
        self.admit_batch(
            proof,
            vec![event],
            clock,
            Arc::new(DemoPolicy),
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

/// One demonstration run as a test reads it after reopening the file.
#[cfg(any(test, all(feature = "test-support", assistant_test_support)))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunRow {
    pub run_id: String,
    pub workflow_id: String,
    pub state: String,
    pub event_admission_id: Option<i64>,
    /// The run's pinned version equals its workflow's active version.
    pub pinned_active: bool,
    pub failure_streak: i64,
    /// `(node_id, iteration, result)` of every committed node.
    pub node_results: Vec<(String, i64, String)>,
    /// `(name, value, triggering_time)` of every output row.
    pub outputs: Vec<(String, String, i64)>,
    pub claimed: bool,
}

/// Every run with its node results and outputs, in run id order.
#[cfg(any(test, all(feature = "test-support", assistant_test_support)))]
pub(crate) fn runs(path: &std::path::Path) -> Vec<RunRow> {
    let reader = super::open_writer(path).unwrap();
    let mut statement = reader
        .prepare(
            "SELECT r.id,r.workflow_id,r.state,r.event_admission_id,r.definition_version IS w.active_version,
                    w.failure_streak,r.claim_owner IS NOT NULL
             FROM run r JOIN workflow w ON w.id=r.workflow_id ORDER BY r.id",
        )
        .unwrap();
    let mut rows: Vec<RunRow> = statement
        .query_map([], |r| {
            Ok(RunRow {
                run_id: r.get(0)?,
                workflow_id: r.get(1)?,
                state: r.get(2)?,
                event_admission_id: r.get(3)?,
                pinned_active: r.get(4)?,
                failure_streak: r.get(5)?,
                node_results: vec![],
                outputs: vec![],
                claimed: r.get(6)?,
            })
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    for row in &mut rows {
        row.node_results = reader
            .prepare("SELECT node_id,iteration,result FROM node_result WHERE run_id=?1 ORDER BY node_id,iteration")
            .unwrap()
            .query_map([&row.run_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        row.outputs = reader
            .prepare("SELECT name,value,triggering_time FROM output WHERE run_id=?1 ORDER BY name")
            .unwrap()
            .query_map([&row.run_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
    }
    rows
}
