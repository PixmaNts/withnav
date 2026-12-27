//! What the host proposes to the owner: kept, listed and settled. Preparing, showing and applying
//! a proposal are the host's.

use assistant_api::web::{ProposalItem, ProposalState};

use super::{Engine, EngineError, fresh_id};
use crate::store::proposals::{NewProposal, StoredProposal};

impl Engine {
    /// Keeps `proposal` in place of the open one of the same target, and returns its id.
    pub async fn propose(&self, proposal: NewProposal) -> Result<String, EngineError> {
        let id = fresh_id("proposal", self.clock.now());
        Ok(self.store.put_proposal(id, proposal, self.now_ms()).await?)
    }

    pub fn proposal(&self, id: &str) -> Result<Option<StoredProposal>, EngineError> {
        Ok(self.store.proposal(id)?)
    }

    /// The proposals waiting for the owner, oldest first.
    pub fn open_proposals(&self) -> Result<Vec<ProposalItem>, EngineError> {
        let open = self.store.open_proposals()?;
        Ok(open.into_iter().map(|proposal| proposal.item).collect())
    }

    /// Settles an open proposal; one already settled is left as it is.
    pub async fn settle_proposal(&self, id: &str, state: ProposalState) -> Result<(), EngineError> {
        Ok(self.store.settle_proposal(id, state, self.now_ms()).await?)
    }
}
