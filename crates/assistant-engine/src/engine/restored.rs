//! The first start of a restored home ([`crate::store::restored`]).

use super::{Engine, EngineError};
use crate::workers::drive::COORDINATOR;

impl Engine {
    /// Stops what the backup held unfinished and skips what came due since, in one transaction,
    /// with one incident for the owner. `restore` identifies the restore: asked again for the same
    /// one, nothing changes and the answer is `None`; else it is the number of runs stopped.
    /// `auto_personas` are those whose tasks start by themselves. The host calls it before it
    /// starts any worker.
    pub async fn settle_restored(
        &self,
        restore: &str,
        auto_personas: Vec<String>,
    ) -> Result<Option<usize>, EngineError> {
        Ok(self
            .store
            .settle_restored(
                restore.to_owned(),
                auto_personas,
                COORDINATOR,
                self.clock.clone(),
            )
            .await?)
    }
}
