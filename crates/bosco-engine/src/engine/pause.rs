//! The owner's pause and resume of a workflow ([`crate::store::webhook::pause`]). Doing either
//! twice is the same as once.

use std::sync::Arc;

use bosco_core::api::web::WorkflowPause;

use super::{Engine, EngineError};

impl Engine {
    /// Whether `workflow` is paused and what the other gesture would do; `None` when no such
    /// workflow exists. A blocking read.
    pub fn workflow_pause(&self, workflow: &str) -> Result<Option<WorkflowPause>, EngineError> {
        Ok(self
            .store
            .workflow_pause(workflow, self.clock_now_ms()?, &self.cron_handled)?)
    }

    /// Nothing new of `workflow` starts until it is resumed; what is executing goes on.
    pub async fn pause_workflow(
        &self,
        workflow: &str,
    ) -> Result<Option<WorkflowPause>, EngineError> {
        self.set_workflow_paused(workflow, true).await
    }

    /// What waited for `workflow` starts.
    pub async fn resume_workflow(
        &self,
        workflow: &str,
    ) -> Result<Option<WorkflowPause>, EngineError> {
        let resumed = self.set_workflow_paused(workflow, false).await?;
        // Each worker also wakes at start and every minute, so a lost wake only delays.
        self.answers.notify_one();
        self.owner_done.notify_one();
        self.clocks.notify_one();
        self.crons.notify_one();
        self.cron_drive.notify_one();
        self.webhook.notify_one();
        Ok(resumed)
    }

    async fn set_workflow_paused(
        &self,
        workflow: &str,
        paused: bool,
    ) -> Result<Option<WorkflowPause>, EngineError> {
        Ok(self
            .store
            .set_workflow_paused(
                workflow.to_owned(),
                paused,
                self.clock_now_ms()?,
                Arc::clone(&self.cron_handled),
            )
            .await?)
    }
}
