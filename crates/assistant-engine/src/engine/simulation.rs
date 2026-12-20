//! Read-only replay inputs for a pending workflow modification, internal until the owner preview
//! API exists. The engine validates the limit, then asks the store for one read snapshot bound to
//! the card and the binding the owner was shown.

use super::{Engine, EngineError, diagnostic};
use crate::store::simulation::{MAX_REPLAY_INPUTS, ReplaySnapshotOutcome};

impl Engine {
    /// The recent retained inputs a simulation would replay for pending workflow modification
    /// card `card_id` with `binding`, at most `limit` (1 to `MAX_REPLAY_INPUTS`) in ascending
    /// admission order. Read-only; nothing is activated, expired or dispatched.
    #[allow(dead_code)] // The private simulation run consumes this before the owner API exists.
    pub(crate) fn replay_input_snapshot(
        &self,
        card_id: &str,
        binding: &str,
        limit: u32,
    ) -> Result<ReplaySnapshotOutcome, EngineError> {
        if !(1..=MAX_REPLAY_INPUTS).contains(&limit) {
            return Err(EngineError::Invalid(vec![diagnostic(
                "limit",
                "between 1 and 50",
            )]));
        }
        Ok(self.store.replay_input_snapshot(
            card_id.to_owned(),
            binding.to_owned(),
            limit,
            self.host(),
            self.now_ms(),
        )?)
    }
}

#[cfg(test)]
mod tests;
