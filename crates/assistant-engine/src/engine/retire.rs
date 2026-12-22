//! The owner retires a workflow and brings it back, as a host offers it: a read of what the
//! action would act on, then a confirmation naming the state and version read
//! ([`crate::store::retire`]).

use assistant_api::web::{WorkflowRetirement, WorkflowRetirementRequest};

use super::{Engine, EngineError};
use crate::webhook::valid_workflow_id;

/// What the owner confirms.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkflowRetirementAction {
    Retire,
    Restore,
}

/// What the owner's confirmation came to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorkflowRetirementOutcome {
    /// Committed: the workflow's state now.
    Applied(String),
    /// Nothing written: `already_retired`, `not_retired`, `workflow_changed`, `persona_missing`,
    /// `assignee_missing`, `capability_missing` or `paused_with_waiting_runs`.
    Refused(&'static str),
    /// Nothing written: no such workflow (or not a workflow id).
    Missing,
}

impl Engine {
    /// What retiring `workflow` (or, when it is retired, bringing it back) would act on now;
    /// `None` when no such workflow exists. A blocking read.
    pub fn workflow_retirement(
        &self,
        workflow: &str,
    ) -> Result<Option<WorkflowRetirement>, EngineError> {
        if !valid_workflow_id(workflow) {
            return Ok(None);
        }
        Ok(self.store.workflow_retirement(
            workflow.to_owned(),
            self.host(),
            self.clock_now_ms()?,
        )?)
    }

    /// Retires `workflow` or brings it back, if it still is as `read` says. A retired workflow
    /// starts no new run; runs already admitted finish. Coming back does not catch up on the
    /// occurrences that passed meanwhile.
    pub async fn apply_workflow_retirement(
        &self,
        workflow: &str,
        action: WorkflowRetirementAction,
        read: WorkflowRetirementRequest,
    ) -> Result<WorkflowRetirementOutcome, EngineError> {
        if !valid_workflow_id(workflow) {
            return Ok(WorkflowRetirementOutcome::Missing);
        }
        let outcome = self
            .store
            .apply_workflow_retirement(
                workflow.to_owned(),
                action,
                read,
                self.host(),
                self.clock.clone(),
            )
            .await?;
        if action == WorkflowRetirementAction::Restore
            && matches!(outcome, WorkflowRetirementOutcome::Applied(_))
        {
            self.clocks.notify_one();
            self.crons.notify_one();
        }
        Ok(outcome)
    }

    /// Whether `workflow` still counts as a dependency of what it names (its persona above all):
    /// it does unless it is retired and has no run queued, running or waiting. An unknown
    /// workflow does not. A blocking read.
    pub fn workflow_is_dependency(&self, workflow: &str) -> Result<bool, EngineError> {
        Ok(self.store.workflow_is_dependency(workflow.to_owned())?)
    }
}
