//! Which approved workflow versions name a model, so an administrative edit can refuse to break
//! them. A workflow pins its decision model inside its approved definition, so the only way to know
//! is to read the stored definitions and walk their steps.

#![allow(clippy::disallowed_macros)]

use super::{Store, StoreError};
use assistant_core::definitions::blocks;
use serde_json::Value;

impl Store {
    /// Every enabled workflow that names a model somewhere in its active version, as
    /// `(workflow id, alias)`. A definition that does not parse contributes nothing: it cannot run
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
                      AND v.version=w.active_version
                 WHERE w.state='enabled' ORDER BY w.id",
            )?;
            let rows = statement
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut needed = Vec::new();
            for (workflow, definition) in rows {
                let Ok(definition) = serde_json::from_str::<Value>(&definition) else {
                    continue;
                };
                let instant = assistant_core::definitions::validator::clock_instant(&definition)
                    .map(|(_, instant)| instant);
                for step in blocks::all(&definition["steps"]) {
                    if step.get("decide").is_none() {
                        continue;
                    }
                    if let Some(model) = step["model"].as_str() {
                        needed.push((workflow.clone(), model.to_owned(), instant));
                    }
                }
            }
            Ok(needed)
        })
    }
}
