//! A step's work and the run's next position, committed together or not at all, under the run's
//! claim.
#![allow(clippy::disallowed_macros)] // SQL remains within the store boundary.

use std::sync::Arc;

use rusqlite::{OptionalExtension, params};

use super::seen::{SeenMode, SeenOperation};
use super::{Store, claim::map_store_error};
use crate::kanban::{CreateTask, TaskStepUpdate, TaskUpdateRefusal};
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
    /// Active time the node took, for the run history.
    pub(crate) duration_ms: Option<i64>,
    /// Workflow outputs the node wrote, committed with its result or not at all.
    pub(crate) outputs: Vec<NodeOutput>,
    /// The task the node creates, inserted with its result or not at all.
    pub(crate) task: Option<CreateTask>,
    /// The task the node updates, written with its result or not at all.
    pub(crate) task_update: Option<TaskStepUpdate>,
    /// The seen step's membership operation, computed in the transaction and returned as its
    /// committed result.
    pub(crate) seen: Option<SeenOperation>,
}

/// One declared workflow output a node wrote. The run supplies its workflow, admission sequence
/// and the pinned definition version that declares the output's schema.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct NodeOutput {
    pub(crate) name: String,
    /// The value as JSON text, already checked against the declared schema.
    pub(crate) value: String,
    /// When the triggering event occurred, in Unix milliseconds.
    pub(crate) triggering_time: i64,
}

/// A refusal must be handled before the driver advances the run; it writes nothing.
#[must_use]
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum CheckpointOutcome {
    /// The transaction committed this step result: the request's, or the seen step's outcome
    /// computed inside the transaction.
    Committed(String),
    /// The claim or the position no longer holds: the run is not the caller's to advance.
    Moved,
    /// The node's task named a predecessor that is not there.
    TaskRefused,
    /// The node's task update was refused.
    TaskUpdateRefused(TaskUpdateRefusal),
}

impl Store {
    /// Read a claimed position under the same fence and writer lock as a checkpoint.
    pub(crate) async fn checkpoint_position(
        &self,
        token: ClaimToken,
        clock: Arc<dyn Clock>,
    ) -> Result<RunPosition, RunError> {
        let generation = token.generation();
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
        }).await.map_err(map_store_error)?
    }

    /// The one write of a step: the position, then what the step did. A refusal rolls all of it
    /// back, so the run stays at the step.
    pub(crate) async fn checkpoint(
        &self,
        request: Checkpoint,
        clock: Arc<dyn Clock>,
    ) -> Result<CheckpointOutcome, RunError> {
        self.write(move |tx| {
            let now = match clock_ms(clock.as_ref()) {
                Ok(now) => now,
                Err(error) => return Ok(Err(error)),
            };
            tx.execute_batch("SAVEPOINT step")?;
            let outcome = commit_step(tx, request, now)?;
            if !matches!(outcome, CheckpointOutcome::Committed(_)) {
                tx.execute_batch("ROLLBACK TO step")?;
            }
            tx.execute_batch("RELEASE step")?;
            Ok(Ok(outcome))
        })
        .await
        .map_err(map_store_error)?
    }
}

fn commit_step(
    tx: &rusqlite::Transaction<'_>,
    request: Checkpoint,
    now: i64,
) -> rusqlite::Result<CheckpointOutcome> {
    let run_id = request.token.run_id();
    let advanced = tx.execute(
        "UPDATE run SET next_node=?1, remaining_allowance_ms=?2, iteration=?8
         WHERE id=?3 AND state='running' AND claim_owner=?4
           AND claim_generation=?5 AND claim_expiry>?6 AND iteration=?7
           AND NOT EXISTS (SELECT 1 FROM effect WHERE run_id=?3 AND state='dispatching')",
        params![
            request.next_node,
            request.remaining_ms,
            run_id,
            request.token.owner(),
            request.token.generation(),
            now,
            request.iteration,
            request.next_iteration
        ],
    )?;
    if advanced == 0 {
        return Ok(CheckpointOutcome::Moved);
    }
    if let Some(task) = &request.task
        && super::kanban::insert_task(tx, task)?.is_err()
    {
        return Ok(CheckpointOutcome::TaskRefused);
    }
    if let Some(update) = &request.task_update
        && let Err(refusal) = super::kanban::move_task_for_workflow(tx, update)?
    {
        return Ok(CheckpointOutcome::TaskUpdateRefused(refusal));
    }
    let result = match request.seen {
        Some(seen) => {
            let workflow_id: String =
                tx.query_row("SELECT workflow_id FROM run WHERE id=?1", [run_id], |row| {
                    row.get(0)
                })?;
            match seen.mode {
                SeenMode::Check => serde_json::json!({
                    "seen": super::seen::is_seen(tx, &workflow_id, &seen.set, &seen.key)?
                })
                .to_string(),
                SeenMode::Add => serde_json::json!({
                    "added": super::seen::add_seen(
                        tx, &workflow_id, &seen.set, &seen.key, run_id, now
                    )?
                })
                .to_string(),
            }
        }
        None => request.result,
    };
    tx.execute(
        "INSERT INTO node_result (run_id,node_id,iteration,result,duration_ms) VALUES (?1,?2,?3,?4,?5)",
        params![
            run_id,
            request.node_id,
            request.iteration,
            &result,
            request.duration_ms
        ],
    )?;
    for output in &request.outputs {
        tx.execute(
            "INSERT INTO output (run_id,workflow_id,name,triggering_time,admission_sequence,schema_version,value)
             SELECT id,workflow_id,?2,?3,admission_sequence,definition_version,?4 FROM run WHERE id=?1",
            params![run_id, output.name, output.triggering_time, output.value],
        )?;
    }
    Ok(CheckpointOutcome::Committed(result))
}

#[cfg(test)]
mod tests;
