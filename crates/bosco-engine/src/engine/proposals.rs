//! What the host proposes to the owner: kept, listed and settled. Preparing, showing and applying
//! a proposal are the host's.

use crate::ids::fresh_id;
use bosco_core::api::web::ProposalItem;

use super::{Engine, EngineError};

impl Engine {
    /// Keeps `proposal` under a new id, in place of the open one of the same target and of
    /// `replaces`. Returns that id and what the replaced ones held.
    pub async fn propose(
        &self,
        mut proposal: ProposalItem,
        replaces: Option<String>,
    ) -> Result<(String, Vec<String>), EngineError> {
        proposal.id = fresh_id("proposal", self.clock.now());
        let id = proposal.id.clone();
        let former = self.store.put_proposal(proposal, replaces).await?;
        Ok((id, former))
    }

    pub fn proposal(&self, id: &str) -> Result<Option<ProposalItem>, EngineError> {
        Ok(self.store.proposal(id)?)
    }

    /// The proposals waiting for the owner, oldest first.
    pub fn open_proposals(&self) -> Result<Vec<ProposalItem>, EngineError> {
        Ok(self.store.open_proposals()?)
    }

    /// Replaces what an open proposal holds.
    pub async fn rewrite_proposal(&self, id: &str, content: String) -> Result<(), EngineError> {
        Ok(self.store.rewrite_proposal(id, content).await?)
    }

    /// Settles an open proposal as `accepted` or `refused`; one already settled is left as it is.
    pub async fn settle_proposal(&self, id: &str, state: &'static str) -> Result<(), EngineError> {
        Ok(self.store.settle_proposal(id, state).await?)
    }
}
