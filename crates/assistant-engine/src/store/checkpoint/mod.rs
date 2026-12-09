//! A bounded checkpoint transaction; not wired to a worker or runtime.
#![allow(clippy::disallowed_macros)] // SQL remains within the store boundary.

use std::sync::Arc;

use rusqlite::params;

use super::{Store, StoreError};
use crate::{
    ports::clock::Clock,
    run::{ClaimToken, RunError, clock_ms},
};

pub(crate) struct Checkpoint {
    pub(crate) token: ClaimToken,
    pub(crate) node_id: String,
    pub(crate) iteration: i64,
    pub(crate) result: String,
    pub(crate) next_node: String,
    pub(crate) remaining_ms: i64,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum CheckpointError {
    #[error("{0:?}")]
    Run(RunError),
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl From<CheckpointError> for RunError {
    fn from(error: CheckpointError) -> Self {
        match error {
            CheckpointError::Run(error) => error,
            CheckpointError::Store(error) => super::claim::map_store_error(error),
        }
    }
}

impl Store {
    /// `false` means the claim, generation, state, or node iteration no longer matches.
    pub(crate) async fn checkpoint(
        &self,
        request: Checkpoint,
        clock: Arc<dyn Clock>,
    ) -> std::result::Result<bool, CheckpointError> {
        let generation = request
            .token
            .stored_generation()
            .map_err(CheckpointError::Run)?;
        self.write(move |tx| {
            let now = match clock_ms(clock.as_ref()) {
                Ok(now) => now,
                Err(error) => return Ok(Err(CheckpointError::Run(error))),
            };
            let changed = tx.execute(
                "UPDATE run SET next_node=?1, remaining_allowance_ms=?2
                 WHERE id=?3 AND state='running' AND claim_owner=?4
                   AND claim_generation=?5 AND claim_expiry>?6 AND iteration=?7",
                params![
                    request.next_node,
                    request.remaining_ms,
                    request.token.run_id(),
                    request.token.owner(),
                    generation,
                    now,
                    request.iteration
                ],
            )?;
            if changed == 0 {
                return Ok(Ok(false));
            }
            tx.execute(
                "INSERT INTO node_result (run_id,node_id,iteration,result) VALUES (?1,?2,?3,?4)",
                params![
                    request.token.run_id(),
                    request.node_id,
                    request.iteration,
                    request.result
                ],
            )?;
            Ok(Ok(true))
        })
        .await
        .map_err(CheckpointError::from)?
    }
}

#[cfg(test)]
mod tests;
