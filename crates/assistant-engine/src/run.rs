//! The claim a driver holds on a run, where the run stands and how a write under it fails.
//!
//! Every write of a driven run checks the claim in its own transaction: a run reclaimed and taken
//! again is a new generation, and the old token writes nothing any more.

use crate::ports::clock::Clock;
use assistant_core::time::instant;

/// Identifies a particular claim, not just the worker that holds it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClaimToken {
    run_id: String,
    owner: String,
    generation: i64,
}

impl ClaimToken {
    pub(crate) fn new(run_id: String, owner: String, generation: i64) -> Self {
        Self {
            run_id,
            owner,
            generation,
        }
    }

    pub(crate) fn run_id(&self) -> &str {
        &self.run_id
    }
    pub(crate) fn owner(&self) -> &str {
        &self.owner
    }
    pub(crate) fn generation(&self) -> i64 {
        self.generation
    }
}

/// Convert the authoritative wall clock without making an invalid time look live.
pub(crate) fn clock_ms(clock: &dyn Clock) -> Result<i64, RunError> {
    instant::since_epoch_ms(clock.now()).ok_or(RunError::InvalidClock)
}

/// The position after a run's last step, where it waits to be finished. `$` is never part of a
/// step id, so no step can take it.
pub(crate) const END_NODE: &str = "$end";

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RunPosition {
    pub(crate) next_node: String,
    pub(crate) iteration: i64,
    pub(crate) remaining_ms: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RunError {
    InvalidTransition,
    StaleClaim,
    IterationMismatch,
    InvalidClock,
    StoreBusy,
    Store,
}
