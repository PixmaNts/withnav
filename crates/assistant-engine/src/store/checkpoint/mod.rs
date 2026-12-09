//! A bounded checkpoint transaction; not wired to a worker or runtime.
#![allow(clippy::disallowed_macros)] // SQL remains within the store boundary.

use std::sync::Arc;

use rusqlite::params;

use super::{Store, StoreError};

/// Trusted clock source; future integration owns the binding, not worker input.
pub(crate) trait Clock: Send + Sync {
    /// Unix milliseconds. Called on the writer thread after transaction acquisition.
    fn now_ms(&self) -> i64;
}

pub(super) struct Checkpoint {
    pub(super) run_id: String,
    pub(super) owner: String,
    pub(super) generation: u64,
    pub(super) node_id: String,
    pub(super) iteration: i64,
    pub(super) result: String,
    pub(super) next_node: String,
    pub(super) remaining_ms: i64,
}

#[derive(Debug, thiserror::Error)]
pub(super) enum CheckpointError {
    #[error("claim generation exceeds SQLite's signed integer range")]
    GenerationExhausted,
    #[error(transparent)]
    Store(#[from] StoreError),
}

fn stored_generation(generation: u64) -> std::result::Result<i64, CheckpointError> {
    i64::try_from(generation).map_err(|_| CheckpointError::GenerationExhausted)
}

pub(super) fn next_generation(current: i64) -> std::result::Result<i64, CheckpointError> {
    let current = u64::try_from(current).map_err(|_| CheckpointError::GenerationExhausted)?;
    stored_generation(
        current
            .checked_add(1)
            .ok_or(CheckpointError::GenerationExhausted)?,
    )
}

impl Store {
    /// `false` means the claim, generation, state, or node iteration no longer matches.
    pub(super) async fn checkpoint(
        &self,
        request: Checkpoint,
        clock: Arc<dyn Clock>,
    ) -> std::result::Result<bool, CheckpointError> {
        let generation = stored_generation(request.generation)?;
        self.write(move |tx| {
            let now = clock.now_ms();
            let changed = tx.execute(
                "UPDATE run SET next_node=?1, remaining_allowance_ms=?2
                 WHERE id=?3 AND state='running' AND claim_owner=?4
                   AND claim_generation=?5 AND claim_expiry>?6 AND iteration=?7",
                params![
                    request.next_node,
                    request.remaining_ms,
                    request.run_id,
                    request.owner,
                    generation,
                    now,
                    request.iteration
                ],
            )?;
            if changed == 0 {
                return Ok(false);
            }
            tx.execute(
                "INSERT INTO node_result (run_id,node_id,iteration,result) VALUES (?1,?2,?3,?4)",
                params![
                    request.run_id,
                    request.node_id,
                    request.iteration,
                    request.result
                ],
            )?;
            Ok(true)
        })
        .await
        .map_err(Into::into)
    }
}

#[cfg(test)]
mod tests;
