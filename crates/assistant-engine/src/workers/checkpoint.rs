//! Commit completed node work before advancing the worker's local run position.
#![forbid(clippy::disallowed_types, clippy::disallowed_macros)]

use std::{sync::Arc, time::Instant};

use crate::{
    kanban::TaskStepUpdate,
    ports::clock::Clock,
    run::{ClaimToken, Run, RunError, RunPosition},
    store::{
        Store,
        checkpoint::{Checkpoint, NodeOutput, NodeTask},
        seen::SeenOperation,
    },
};

/// The worker supplies the validated next position and its elapsed active time.
pub(crate) struct CompletedNode {
    pub(crate) node_id: String,
    pub(crate) result: String,
    pub(crate) next_node: String,
    pub(crate) next_iteration: u64,
    /// Declared workflow outputs this node wrote.
    pub(crate) outputs: Vec<NodeOutput>,
    /// The task this node creates, if it is a task step.
    pub(crate) task: Option<NodeTask>,
    /// The task this node updates, if it is a task step that moves an existing one.
    pub(crate) task_update: Option<TaskStepUpdate>,
    /// The seen step's membership operation, computed by the checkpoint transaction.
    pub(crate) seen: Option<SeenOperation>,
}

/// Reconstruct the in-memory run only from a currently fenced stored position.
pub(crate) async fn resume(
    store: &Store,
    token: &ClaimToken,
    expires_at: i64,
    clock: Arc<dyn Clock>,
) -> Result<Run, RunError> {
    let position = store.checkpoint_position(token.clone(), clock).await?;
    Ok(Run::from_claim(token, expires_at, position))
}

/// `started` anchors active work since the preceding committed checkpoint.
/// After any error or cancellation, reload the position before executing more work.
pub(crate) async fn checkpoint(
    store: &Store,
    run: &mut Run,
    token: &ClaimToken,
    completed: CompletedNode,
    started: Instant,
    clock: Arc<dyn Clock>,
) -> Result<String, RunError> {
    let current = run.take_checkpoint_position(token)?;
    if completed.node_id != current.next_node {
        return Err(RunError::InvalidTransition);
    }
    let elapsed = clock
        .monotonic_now()
        .checked_duration_since(started)
        .ok_or(RunError::InvalidClock)?;
    let elapsed_ms = elapsed.as_nanos().div_ceil(1_000_000);
    let remaining = u128::try_from(current.remaining_ms)
        .map_err(|_| RunError::InvalidTransition)?
        .saturating_sub(elapsed_ms);
    let position = RunPosition {
        next_node: completed.next_node,
        iteration: i64::try_from(completed.next_iteration)
            .map_err(|_| RunError::IterationMismatch)?,
        remaining_ms: i64::try_from(remaining).map_err(|_| RunError::InvalidTransition)?,
    };
    let request = Checkpoint {
        token: token.clone(),
        node_id: completed.node_id,
        iteration: current.iteration,
        next_iteration: position.iteration,
        result: completed.result,
        next_node: position.next_node.clone(),
        remaining_ms: position.remaining_ms,
        duration_ms: i64::try_from(elapsed_ms).ok(),
        outputs: completed.outputs,
        task_budget: if completed.task.is_some() {
            let remaining =
                u64::try_from(current.remaining_ms).map_err(|_| RunError::InvalidTransition)?;
            Some((
                started
                    .checked_add(std::time::Duration::from_millis(remaining))
                    .ok_or(RunError::InvalidClock)?,
                current.remaining_ms,
            ))
        } else {
            None
        },
        task: completed.task,
        task_update: completed.task_update,
        seen: completed.seen,
    };
    let has_task = request.task.is_some();
    let result = store
        .checkpoint(request, clock.clone())
        .await
        .map_err(RunError::from)?
        .into_committed()?;
    let position = if has_task {
        store.checkpoint_position(token.clone(), clock).await?
    } else {
        position
    };
    run.checkpoint_committed(token, position)?;
    Ok(result)
}
