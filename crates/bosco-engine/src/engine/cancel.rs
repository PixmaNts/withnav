//! The owner cancels one run, as a host offers it: a read of what the cancellation would act on,
//! then the cancellation itself ([`crate::store::cancel`]).

use bosco_core::api::web::{RunCancellation, RunCancelled};

use super::{Engine, EngineError};

/// What the owner's cancellation came to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RunCancelOutcome {
    /// Committed, or already asked for: the run as it stands.
    Accepted(RunCancelled),
    /// Nothing written: the run has ended.
    Finished,
    /// Nothing written: no such run.
    Missing,
}

impl Engine {
    /// What cancelling `run` would act on now; `None` when no such run exists. A blocking read.
    pub fn run_cancellation(&self, run: &str) -> Result<Option<RunCancellation>, EngineError> {
        Ok(self
            .store
            .run_cancellation(run.to_owned(), self.clock_now_ms()?)?)
    }

    /// Cancels `run` for the owner: at once when no worker holds it, else at its next step
    /// boundary. Asking again changes nothing.
    pub async fn cancel_run(&self, run: &str) -> Result<RunCancelOutcome, EngineError> {
        let outcome = self
            .store
            .cancel_run(run.to_owned(), self.clock.clone())
            .await?;
        // A persona may be waiting for the end of this run, which no drive will report.
        self.call_settled.notify_waiters();
        Ok(outcome)
    }
}
