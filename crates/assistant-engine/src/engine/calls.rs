//! Persona calls of approved callable workflows: admission of one request with its typed
//! arguments, and readback of the run state and declared outputs as the authenticated caller.
//!
//! This is the engine seam only: a host tool registers and invokes it later, and decides whether
//! to wait synchronously, continue a dead caller or attach a background task. Admission never
//! waits; the existing worker driver advances the run once it is drained or claimed.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::Value;

use super::{Engine, EngineError};
use crate::store::calls::{CallOutcome, CallSnapshot};

/// What admitting one workflow call did.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorkflowCall {
    /// A new event and version-pinned run were stored; the caller may retrieve its state by run
    /// id through its own request identity.
    Admitted { run_id: String },
    /// This caller already admitted this request id with the same workflow and arguments: the
    /// original run is returned and nothing new was dispatched or charged.
    Duplicate { run_id: String },
    /// This caller already used the request id for another workflow or other arguments.
    Conflict,
    /// Refused before writing: `invalid_request`, `invalid_input`, `unknown_workflow`,
    /// `no_active_version`, `workflow_not_enabled`, `workflow_paused`, `persona_paused`,
    /// `persona_unavailable`, `not_callable`, `unauthorized`, `runs_per_day_reached` or
    /// `unavailable`.
    Refused(String),
}

/// One caller's call as it stands: pending or terminal run state and its declared outputs.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkflowCallState {
    pub run_id: String,
    /// The run state: `queued`, `running`, `waiting`, `succeeded`, `failed`, `timed_out`,
    /// `stopped` or `cancelled`.
    pub state: String,
    /// Whether the run has reached a terminal state.
    pub terminal: bool,
    /// The stable failure cause when the run failed.
    pub failure_cause: Option<String>,
    /// The workflow's declared outputs written so far, by name.
    pub outputs: BTreeMap<String, Value>,
}

/// The longest a caller waits for its run, whatever the workflow's allowance: a tool call held
/// open for hours would hold its persona's turn for as long.
pub(crate) const MAX_CALL_WAIT: Duration = Duration::from_secs(30 * 60);
/// How often a waiting caller reads its run again when no drive woke it: a run driven by a
/// manual drain, which cannot wake waiters, is still seen within this interval.
const CALL_POLL: Duration = Duration::from_secs(1);

fn state(snapshot: CallSnapshot) -> WorkflowCallState {
    WorkflowCallState {
        run_id: snapshot.run_id,
        state: snapshot.state,
        terminal: snapshot.terminal,
        failure_cause: snapshot.failure_cause,
        outputs: snapshot.outputs,
    }
}

impl Engine {
    /// Admit one call by `caller_persona` (the authenticated persona supplied by the host, never
    /// read from arguments, the workflow's linked persona or a pin) under the caller's stable
    /// `request_id` for `workflow_id` with typed `arguments`.
    ///
    /// The check and enqueue happen in one writer transaction: active version pinned, workflow
    /// enabled and not paused, workflow persona available, the caller's unrevoked execute grant
    /// at that version, arguments validated against the callable input schema, and the daily run
    /// cap. A duplicate request returns the original run without a new event, run, task or cap
    /// charge. This method does not drive the run; call [`Engine::drain_runs`] or a worker.
    pub async fn call_workflow(
        &self,
        caller_persona: &str,
        request_id: &str,
        workflow_id: &str,
        arguments: Value,
    ) -> Result<WorkflowCall, EngineError> {
        if let Some(reason) = self.refused_reader(caller_persona, workflow_id)? {
            return Ok(WorkflowCall::Refused(format!("other_model: {reason}")));
        }
        let outcome = self
            .store
            .call_workflow(
                caller_persona.to_owned(),
                request_id.to_owned(),
                workflow_id.to_owned(),
                arguments,
                self.clock.clone(),
            )
            .await?;
        // A duplicate wakes the loop too: a process that stopped after admitting may have left
        // the run queued.
        if matches!(
            outcome,
            CallOutcome::Admitted { .. } | CallOutcome::Duplicate { .. }
        ) {
            self.calls.notify_one();
        }
        Ok(match outcome {
            CallOutcome::Admitted { run_id } => WorkflowCall::Admitted { run_id },
            CallOutcome::Duplicate { run_id } => WorkflowCall::Duplicate { run_id },
            CallOutcome::Conflict => WorkflowCall::Conflict,
            CallOutcome::Refused(reason) => WorkflowCall::Refused(reason),
            CallOutcome::Parked
            | CallOutcome::CancelRequested
            | CallOutcome::WaitExpired { .. } => {
                return Err(EngineError::Store(
                    "unexpected nested workflow call outcome".into(),
                ));
            }
        })
    }

    /// The state and declared outputs of `caller_persona`'s call under `request_id` for
    /// `workflow_id`, or `None` when that caller has no such call for this workflow. Another
    /// caller's request id is never readable; the run's pinned version supplies the declared
    /// output names.
    pub fn workflow_call_state(
        &self,
        caller_persona: &str,
        request_id: &str,
        workflow_id: &str,
    ) -> Result<Option<WorkflowCallState>, EngineError> {
        Ok(self
            .store
            .workflow_call_state(
                caller_persona.to_owned(),
                request_id.to_owned(),
                workflow_id.to_owned(),
            )?
            .map(state))
    }

    /// [`Engine::workflow_call_state`], waiting until the run is terminal or the workflow's own
    /// allowance (`limits.allowance_s` of the version the call is pinned to, at most
    /// [`MAX_CALL_WAIT`]) is spent on the engine's clock. The state returned is the last one
    /// read: not terminal means the run is still going and its caller may ask again with the same
    /// request id. A caller woken by the driver of call runs reads at once; otherwise it reads
    /// every second.
    pub async fn wait_workflow_call(
        &self,
        caller_persona: &str,
        request_id: &str,
        workflow_id: &str,
    ) -> Result<Option<WorkflowCallState>, EngineError> {
        let bound = self
            .store
            .workflow_call_allowance_ms(
                caller_persona.to_owned(),
                request_id.to_owned(),
                workflow_id.to_owned(),
            )?
            .and_then(|ms| u64::try_from(ms).ok())
            .map_or(MAX_CALL_WAIT, Duration::from_millis)
            .min(MAX_CALL_WAIT);
        let deadline = self.clock.now() + bound;
        loop {
            // Taken before the read: a drive that finishes the run right after it still wakes us.
            let settled = self.call_settled.notified();
            tokio::pin!(settled);
            let current = self.workflow_call_state(caller_persona, request_id, workflow_id)?;
            if current.as_ref().is_none_or(|state| state.terminal) || self.clock.now() >= deadline {
                return Ok(current);
            }
            let poll = (self.clock.now() + CALL_POLL).min(deadline);
            tokio::select! {
                () = &mut settled => {}
                () = self.clock.wait_until(poll) => {}
            }
        }
    }
}
