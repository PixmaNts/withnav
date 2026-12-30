//! What tests ask of an [`Engine`] in one call where the host takes another path: one step of a
//! worker's loop, or a write with its usual arguments filled in. Each goes through the product's
//! own method, so none is part of the engine a host builds.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use bosco_core::api::web::TaskDetail;

use crate::{AutoTaskLimits, DelegatedTask, Engine, EngineError, NewTask, OwnerClaim, Proposal};

impl Engine {
    /// Propose a workflow no persona prepared in a conversation.
    pub async fn propose_workflow(&self, bytes: Vec<u8>) -> Result<Proposal, EngineError> {
        self.propose_definition(false, bytes, None, None).await
    }

    /// [`Engine::propose_workflow`] for a source definition.
    pub async fn propose_source(&self, bytes: Vec<u8>) -> Result<Proposal, EngineError> {
        self.propose_definition(true, bytes, None, None).await
    }

    /// A task persona `creator` creates, waiting for no other.
    pub async fn create_task(
        &self,
        creator: &str,
        task: NewTask,
        now: SystemTime,
    ) -> Result<TaskDetail, EngineError> {
        self.create_task_after(creator, task, Vec::new(), now).await
    }

    /// A task the owner creates, waiting for no other.
    pub async fn create_owner_task(
        &self,
        task: NewTask,
        now: SystemTime,
    ) -> Result<TaskDetail, EngineError> {
        self.create_owner_task_after(task, Vec::new(), now).await
    }

    /// The owner starts a task to do.
    pub async fn claim_owner_task(
        &self,
        id: &str,
        revision: u64,
        persona: &str,
        attempt: &str,
        lease: Duration,
    ) -> Result<Option<(String, DelegatedTask)>, EngineError> {
        let claim = OwnerClaim::Start;
        self.claim_for_owner(claim, id, revision, persona, attempt, lease)
            .await
    }

    /// The owner relaunches a failed task.
    pub async fn relaunch_owner_task(
        &self,
        id: &str,
        revision: u64,
        persona: &str,
        attempt: &str,
        lease: Duration,
    ) -> Result<Option<(String, DelegatedTask)>, EngineError> {
        let claim = OwnerClaim::Relaunch;
        self.claim_for_owner(claim, id, revision, persona, attempt, lease)
            .await
    }

    /// Start at most one automatic task, every persona under the same bounds.
    pub async fn claim_auto_task(
        &self,
        personas: &[String],
        per_persona: usize,
        total: usize,
        per_hour: usize,
        attempt: &str,
        lease: Duration,
    ) -> Result<Option<(String, DelegatedTask)>, EngineError> {
        let limits = AutoTaskLimits {
            per_persona,
            total,
            per_hour,
            personas: BTreeMap::new(),
        };
        self.claim_auto_task_with_limits(personas, &limits, attempt, lease)
            .await
    }

    /// Fail the delegations whose lock expired more than `margin` ago, none being worked on.
    pub async fn fail_expired_delegations(&self, margin: Duration) -> Result<usize, EngineError> {
        self.fail_expired_delegations_except(margin, Vec::new())
            .await
    }

    /// One pass of the clock worker: admit every occurrence that has come and drive the clock's
    /// runs; returns how many runs finished.
    pub async fn wake_due_clocks(&self) -> Result<u64, EngineError> {
        self.admit_due_clocks(self.clock_now_ms()?).await?;
        self.drive_source_runs(crate::clock::SOURCE).await
    }

    /// Drive the runs an owner's finishing of a task started.
    pub async fn drive_owner_done(&self) -> Result<u64, EngineError> {
        self.drive_source_runs(crate::owner_done::SOURCE).await
    }

    /// Drive the runs of the persona calls.
    pub async fn drive_call_runs(&self) -> Result<u64, EngineError> {
        self.drive_source_runs(crate::store::calls::SOURCE).await
    }
}
