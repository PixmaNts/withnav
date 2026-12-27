//! Why a driven run takes no further step, and the one place the driver acts on it. The driver
//! ends a run here alone; a run also ends outside it in one case: a tool call of unknown outcome,
//! which the store stops as it records it ([`Stop::EndedByCall`]).

use super::super::failure::{Failure, FailureCode};
use super::{BeforeFinish, COORDINATOR, Driven, run_error};
use crate::engine::EngineError;
use crate::ports::clock::Clock;
use crate::run::{ClaimToken, RunError, RunPosition};
use crate::store::Store;
use crate::store::runs::FinishOutcome;
use std::sync::Arc;
use std::time::Instant;

/// Why a driven run takes no further step.
pub(super) enum Stop {
    /// The run ends at its step, or after its last, with nothing in its path to say why.
    Finish(FinishOutcome),
    /// The run fails at its step under a stable name, recorded in its path: an owner reads which
    /// rule stopped the step, not only that one did.
    Fail { code: FailureCode, started: Instant },
    /// The workflow's persona is paused: the run goes back to the queue at this step.
    Held,
    /// A tool call of unknown outcome stopped the run, in the transaction that recorded it:
    /// nothing is left to write.
    EndedByCall,
    /// The driver leaves the run as it stands: parked, another's now, or held by a test.
    Left(Driven),
}

impl Stop {
    pub(super) fn unfit(reason: String, started: Instant) -> Self {
        let code = FailureCode::ExtensionUnfit(reason);
        Self::Fail { code, started }
    }
}

/// Do what a run that takes no further step from `at` needs: end it, give it back, or nothing.
pub(super) async fn conclude(
    store: &Store,
    token: &ClaimToken,
    at: &RunPosition,
    clock: Arc<dyn Clock>,
    stop: Stop,
    before_finish: Option<&BeforeFinish>,
) -> Result<Driven, EngineError> {
    match stop {
        Stop::Finish(outcome) => {
            // The crash tests' hook stands before a success alone.
            let hook = before_finish.filter(|_| outcome == FinishOutcome::Succeeded);
            finish(store, token, outcome, at, clock, hook).await
        }
        Stop::Fail { code, started } => {
            finish_with_code(store, token, at, started, clock, &code).await
        }
        Stop::Held => hold(store, token, clock).await,
        Stop::EndedByCall => Ok(Driven::Finished),
        Stop::Left(driven) => Ok(driven),
    }
}

/// Leave the run at its position for the resume of its paused persona.
async fn hold(
    store: &Store,
    token: &ClaimToken,
    clock: Arc<dyn Clock>,
) -> Result<Driven, EngineError> {
    match store.release_claim(token.clone(), clock).await {
        Ok(true) => Ok(Driven::Waited),
        Ok(false) => Ok(Driven::Lost),
        Err(error) => Err(run_error(error)),
    }
}

/// End the run at the step it could not finish, with `code` as the run's last node result.
pub(super) async fn finish_with_code(
    store: &Store,
    token: &ClaimToken,
    at: &RunPosition,
    started: Instant,
    clock: Arc<dyn Clock>,
    code: &FailureCode,
) -> Result<Driven, EngineError> {
    // A monotonic clock read behind the step's start is an error for a failed decision, and
    // counts as no time for every other code.
    let elapsed = clock.monotonic_now().checked_duration_since(started);
    let elapsed = match code {
        FailureCode::NoDecision { .. } => {
            elapsed.ok_or_else(|| run_error(RunError::InvalidClock))?
        }
        _ => elapsed.unwrap_or_default(),
    };
    let elapsed_ms = i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX);
    let Failure {
        outcome,
        cause,
        record,
    } = code.failure();
    match store
        .finish_run_with_result(
            token.clone(),
            outcome,
            (at.next_node.clone(), at.iteration),
            COORDINATOR.into(),
            clock,
            Some((
                record.to_string(),
                elapsed_ms,
                at.remaining_ms.saturating_sub(elapsed_ms).max(0),
                cause,
            )),
        )
        .await
    {
        Ok(()) => Ok(Driven::Finished),
        Err(RunError::StaleClaim | RunError::InvalidTransition) => Ok(Driven::Lost),
        Err(error) => Err(run_error(error)),
    }
}

async fn finish(
    store: &Store,
    token: &ClaimToken,
    outcome: FinishOutcome,
    position: &RunPosition,
    clock: Arc<dyn Clock>,
    before_finish: Option<&BeforeFinish>,
) -> Result<Driven, EngineError> {
    if let Some(hook) = before_finish
        && !hook(token.run_id())
    {
        return Ok(Driven::Stopped);
    }
    match store
        .finish_run(
            token.clone(),
            outcome,
            position.next_node.clone(),
            position.iteration,
            COORDINATOR.into(),
            clock,
        )
        .await
    {
        Ok(()) => Ok(Driven::Finished),
        Err(RunError::StaleClaim) => Ok(Driven::Lost),
        Err(error) => Err(run_error(error)),
    }
}
