//! Read-only replay inputs and the inert private preview of a pending workflow modification. The
//! engine validates the limit, snapshots the candidate and the retained inputs, then hands them to
//! the private worker once the read transaction is released; the owner-only host route consumes
//! the report here. Nothing is activated, persisted or executed outside the private copy.

use assistant_api::web::ProposalPreview;

use super::{Engine, EngineError, diagnostic};
pub use crate::store::simulation::ReplayInputUnavailable;
use crate::store::simulation::{MAX_REPLAY_INPUTS, ReplaySnapshotOutcome};

/// What asking for an offline preview found.
#[derive(Clone, Debug, PartialEq)]
pub enum ReplayOutcome {
    /// The candidate was replayed over its retained inputs in admission order, none when no
    /// retained input matches it.
    Preview(Box<ProposalPreview>),
    /// A retained input cannot be replayed as it was admitted (missing or changed data).
    InputUnavailable {
        admission_id: i64,
        reason: ReplayInputUnavailable,
    },
    /// No open proposal of a version has this id.
    Missing,
    /// It does not modify an active workflow.
    NotModification,
    /// The proposal can no longer be accepted as it is.
    Blocked(Vec<assistant_api::web::Diagnostic>),
    StateTooLarge,
}

impl Engine {
    /// The recent retained inputs a simulation would replay for the open workflow modification
    /// `proposal`, at most `limit` (1 to `MAX_REPLAY_INPUTS`) in ascending
    /// admission order. Read-only; nothing is activated, expired or dispatched.
    pub(crate) fn replay_input_snapshot(
        &self,
        proposal: &str,
        limit: u32,
    ) -> Result<ReplaySnapshotOutcome, EngineError> {
        if !(1..=MAX_REPLAY_INPUTS).contains(&limit) {
            return Err(EngineError::Invalid(vec![diagnostic(
                "limit",
                "between 1 and 50",
            )]));
        }
        // An inert host carries no live port handles: replay validation never probes tool,
        // persona, model or transform capability. Stored canonical definitions already carry
        // their filled decision model, so the parse default is not a capability claim.
        let host = crate::store::definitions::Host {
            personas: self.personas(),
            tools: None,
            agents: None,
            models: None,
            transforms: None,
            decision_model: assistant_core::definitions::DEFAULT_DECISION_MODEL.to_owned(),
        };
        Ok(self
            .store
            .replay_input_snapshot(proposal.to_owned(), limit, host, self.now_ms())?)
    }

    /// Replay the workflow modification `proposal` offers over its recent
    /// retained inputs, privately and sequentially in admission order. The candidate, inputs and
    /// relevant current state are read in one snapshot, released before a private in-memory
    /// store executes them; no live state or external port is touched.
    pub async fn replay_pending_modification(
        &self,
        proposal: &str,
        limit: u32,
    ) -> Result<ReplayOutcome, EngineError> {
        match self.replay_input_snapshot(proposal, limit)? {
            ReplaySnapshotOutcome::Ready(snapshot) => {
                let report = crate::workers::simulation::replay(*snapshot).await?;
                Ok(ReplayOutcome::Preview(Box::new(report)))
            }
            ReplaySnapshotOutcome::InputUnavailable {
                admission_id,
                reason,
            } => Ok(ReplayOutcome::InputUnavailable {
                admission_id,
                reason,
            }),
            ReplaySnapshotOutcome::Missing => Ok(ReplayOutcome::Missing),
            ReplaySnapshotOutcome::NotWorkflow | ReplaySnapshotOutcome::NotModification => {
                Ok(ReplayOutcome::NotModification)
            }
            ReplaySnapshotOutcome::Blocked(why) => Ok(ReplayOutcome::Blocked(why)),
            ReplaySnapshotOutcome::StateTooLarge => Ok(ReplayOutcome::StateTooLarge),
        }
    }
}

#[cfg(test)]
mod tests;
