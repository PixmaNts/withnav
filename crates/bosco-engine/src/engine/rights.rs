//! The owner's view of the rights approved workflows hold, and their withdrawal. A withdrawal is
//! read by the next call: a tool step is refused before anything is sent and an execute call is
//! refused as unauthorized. A call already dispatched is not undone.

use bosco_core::api::web::{AgentStepTools, WorkflowRightItem, WorkflowRightKind};

use super::{Engine, EngineError};

impl Engine {
    /// Every right of every active workflow, held or withdrawn.
    pub fn workflow_rights(&self) -> Result<Vec<WorkflowRightItem>, EngineError> {
        Ok(self.store.workflow_rights()?)
    }

    /// The tools of every agent step that may still run: approved with their version, with no
    /// grant of their own to withdraw.
    pub fn agent_step_tools(&self) -> Result<Vec<AgentStepTools>, EngineError> {
        Ok(self.store.agent_step_tools()?)
    }

    /// Withdraws one right of `workflow` for good; false when it holds no such right.
    pub async fn withdraw_workflow_right(
        &self,
        workflow: &str,
        kind: WorkflowRightKind,
        target: &str,
    ) -> Result<bool, EngineError> {
        Ok(self
            .store
            .withdraw_workflow_right(workflow.to_owned(), kind, target.to_owned(), self.now_ms())
            .await?)
    }
}
