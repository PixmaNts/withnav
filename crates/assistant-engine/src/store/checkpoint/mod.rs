//! Atomic, fenced checkpoint transactions and position reads.
#![allow(clippy::disallowed_macros)] // SQL remains within the store boundary.

use std::sync::Arc;

use rusqlite::{OptionalExtension, params};

use super::{Store, StoreError};
use crate::{
    ports::clock::Clock,
    run::{ClaimToken, RunError, RunPosition, clock_ms},
};

pub(crate) struct Checkpoint {
    pub(crate) token: ClaimToken,
    pub(crate) node_id: String,
    pub(crate) iteration: i64,
    pub(crate) next_iteration: i64,
    pub(crate) result: String,
    pub(crate) next_node: String,
    pub(crate) remaining_ms: i64,
}

/// A refusal must be handled before the worker advances the run.
#[must_use]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CheckpointOutcome {
    Committed,
    StaleFence,
    IterationMismatch,
    EffectInFlight,
}

impl CheckpointOutcome {
    pub(crate) fn into_run_result(self) -> Result<(), RunError> {
        match self {
            Self::Committed => Ok(()),
            Self::StaleFence => Err(RunError::StaleClaim),
            Self::IterationMismatch => Err(RunError::IterationMismatch),
            Self::EffectInFlight => Err(RunError::InvalidTransition),
        }
    }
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
    /// Read a claimed position under the same fence and writer lock as a checkpoint.
    pub(crate) async fn checkpoint_position(
        &self,
        token: ClaimToken,
        clock: Arc<dyn Clock>,
    ) -> Result<RunPosition, RunError> {
        let generation = token.stored_generation()?;
        self.write(move |tx| {
            let now = match clock_ms(clock.as_ref()) {
                Ok(now) => now,
                Err(error) => return Ok(Err(error)),
            };
            let position = tx.query_row(
                "SELECT next_node, iteration, remaining_allowance_ms FROM run WHERE id=?1 AND state='running' AND claim_owner=?2 AND claim_generation=?3 AND claim_expiry>?4",
                params![token.run_id(), token.owner(), generation, now],
                |row| Ok(RunPosition { next_node: row.get(0)?, iteration: row.get(1)?, remaining_ms: row.get(2)? }),
            ).optional()?;
            Ok(position.ok_or(RunError::StaleClaim))
        }).await.map_err(super::claim::map_store_error)?
    }

    /// Refusals distinguish an expired/superseded fence from an iteration mismatch.
    pub(crate) async fn checkpoint(
        &self,
        request: Checkpoint,
        clock: Arc<dyn Clock>,
    ) -> std::result::Result<CheckpointOutcome, CheckpointError> {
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
                "UPDATE run SET next_node=?1, remaining_allowance_ms=?2, iteration=?8
                 WHERE id=?3 AND state='running' AND claim_owner=?4
                   AND claim_generation=?5 AND claim_expiry>?6 AND iteration=?7
                   AND NOT EXISTS (SELECT 1 FROM effect WHERE run_id=?3 AND state='dispatching')",
                params![
                    request.next_node,
                    request.remaining_ms,
                    request.token.run_id(),
                    request.token.owner(),
                    generation,
                    now,
                    request.iteration,
                    request.next_iteration
                ],
            )?;
            if changed == 0 {
                let iteration: Option<i64> = tx.query_row(
                    "SELECT iteration FROM run WHERE id=?1 AND state='running' AND claim_owner=?2 AND claim_generation=?3 AND claim_expiry>?4",
                    params![request.token.run_id(), request.token.owner(), generation, now],
                    |row| row.get(0),
                ).optional()?;
                let outcome = match iteration {
                    None => CheckpointOutcome::StaleFence,
                    Some(current) if current != request.iteration => CheckpointOutcome::IterationMismatch,
                    Some(_) => CheckpointOutcome::EffectInFlight,
                };
                return Ok(Ok(outcome));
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
            Ok(Ok(CheckpointOutcome::Committed))
        })
        .await
        .map_err(CheckpointError::from)?
    }
}

#[cfg(test)]
mod tests;
