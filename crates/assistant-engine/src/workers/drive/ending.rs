//! Where the driver ends a run, this file alone. A run also ends outside it in one case: a tool
//! call of unknown outcome, which the store stops as it records it (`Stop::EndedByCall`).

use super::super::failure::{Failure, FailureCode};
use super::{BeforeFinish, COORDINATOR, Driven, run_error};
use crate::engine::EngineError;
use crate::ports::clock::Clock;
use crate::run::{ClaimToken, RunError, RunPosition};
use crate::store::Store;
use crate::store::runs::FinishOutcome;
use std::sync::Arc;
use std::time::Instant;

/// How the driver ends a run. [`super::drive`] hands each ending to [`end`], which writes it.
pub(super) enum Ending {
    /// No step is left.
    Succeeded,
    /// The run ends at its step, with nothing in its path to say why.
    Outcome(FinishOutcome),
    /// The run fails at its step under a stable name, recorded in its path: an owner reads which
    /// rule stopped the step, not only that one did.
    Coded { code: FailureCode, started: Instant },
    /// The decision model gave no answer: `record` holds what the call spent.
    NoDecision {
        outcome: FinishOutcome,
        record: String,
        started: Instant,
    },
}

impl Ending {
    pub(super) fn unfit(reason: String, started: Instant) -> Self {
        let code = FailureCode::ExtensionUnfit(reason);
        Self::Coded { code, started }
    }
}

/// End the run at `at` as `ending` says.
pub(super) async fn end(
    store: &Store,
    token: &ClaimToken,
    at: &RunPosition,
    clock: Arc<dyn Clock>,
    ending: Ending,
    before_finish: Option<&BeforeFinish>,
) -> Result<Driven, EngineError> {
    match ending {
        Ending::Succeeded => {
            let succeeded = FinishOutcome::Succeeded;
            finish(store, token, succeeded, at, clock, before_finish).await
        }
        Ending::Outcome(outcome) => finish(store, token, outcome, at, clock, None).await,
        Ending::Coded { code, started } => {
            finish_with_code(store, token, at, started, clock, &code).await
        }
        Ending::NoDecision {
            outcome,
            record,
            started,
        } => finish_without_decision(store, token, at, started, clock, outcome, record).await,
    }
}

async fn finish_without_decision(
    store: &Store,
    token: &ClaimToken,
    at: &RunPosition,
    started: Instant,
    clock: Arc<dyn Clock>,
    outcome: FinishOutcome,
    record: String,
) -> Result<Driven, EngineError> {
    let elapsed = clock
        .monotonic_now()
        .checked_duration_since(started)
        .ok_or_else(|| run_error(RunError::InvalidClock))?;
    let elapsed_ms = i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX);
    match store
        .finish_run_with_result(
            token.clone(),
            outcome,
            (at.next_node.clone(), at.iteration),
            COORDINATOR.into(),
            clock,
            Some((
                record,
                elapsed_ms,
                at.remaining_ms.saturating_sub(elapsed_ms).max(0),
                None,
            )),
        )
        .await
    {
        Ok(()) => Ok(Driven::Finished),
        Err(RunError::StaleClaim | RunError::InvalidTransition) => Ok(Driven::Lost),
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
    let elapsed = clock
        .monotonic_now()
        .checked_duration_since(started)
        .unwrap_or_default();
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
