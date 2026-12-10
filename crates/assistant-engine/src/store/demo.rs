//! The proposed change the demonstration card asks about.
#![allow(clippy::disallowed_macros)]

use super::{Store, StoreError};
use rusqlite::params;

impl Store {
    /// Record a proposed new workflow (no base version) unless `id` exists; true if recorded.
    pub(crate) async fn propose_new_workflow(
        &self,
        id: String,
        workflow_id: String,
        definition: serde_json::Value,
    ) -> Result<bool, StoreError> {
        let text = definition.to_string();
        let hash: String = assistant_core::canonical::encode(&definition)
            .map_err(|_| StoreError::Input("the definition has no canonical JSON"))?
            .sha256
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        self.write(move |tx| {
            Ok(tx.execute(
                "INSERT INTO definition_change(id,target_kind,target_id,base_version,proposed_hash,proposed_definition)
                 VALUES (?1,'workflow',?2,NULL,?3,?4) ON CONFLICT(id) DO NOTHING",
                params![id, workflow_id, hash, text],
            )? == 1)
        })
        .await
    }
}
