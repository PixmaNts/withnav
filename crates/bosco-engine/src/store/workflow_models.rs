//! Which approved workflow versions name a model, so an administrative edit can refuse to break
//! them. A workflow pins its decision model inside its approved definition, so the only way to know
//! is to read the stored definitions and walk their steps.

#![allow(clippy::disallowed_macros)]

use super::{Store, StoreError};
use bosco_core::definitions::blocks;
use bosco_core::definitions::workflow::{StepKind, Workflow};
use serde_json::Value;

impl Store {
    /// Every workflow that names a model somewhere in a version that may still run, as
    /// `(workflow id, alias)`: the active version of an enabled workflow, the versions of the
    /// unfinished runs of a retired one. A definition that does not parse contributes nothing: it cannot run
    /// either, and refusing an edit because of it would be a false blocker.
    pub(crate) fn workflows_needing_models(&self) -> Result<Vec<(String, String)>, StoreError> {
        Ok(self
            .workflow_model_uses()?
            .into_iter()
            .map(|(id, model, _)| (id, model))
            .collect())
    }

    pub(crate) fn workflow_model_uses(
        &self,
    ) -> Result<Vec<(String, String, Option<i64>)>, StoreError> {
        self.read(|tx| {
            let mut statement = tx.prepare(
                "SELECT w.id, v.definition FROM workflow w
                 JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=w.id
                 WHERE (w.state='enabled' AND v.version=w.active_version)
                    OR (w.state='disabled' AND v.version IN (SELECT r.definition_version FROM run r
                        WHERE r.workflow_id=w.id AND r.state IN ('queued','running','waiting')))
                 ORDER BY w.id",
            )?;
            let rows = statement
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut needed = Vec::new();
            for (workflow, definition) in rows {
                let Ok(definition) = serde_json::from_str::<Value>(&definition) else {
                    continue;
                };
                let instant = bosco_core::definitions::validator::clock_instant(&definition)
                    .map(|(_, instant)| instant);
                let Ok(definition) = Workflow::read(&definition) else {
                    continue;
                };
                for step in blocks::all(&definition.steps) {
                    if let StepKind::Decide(decide) = &step.kind {
                        needed.push((workflow.clone(), decide.model.clone(), instant));
                    }
                }
            }
            Ok(needed)
        })
    }
}
