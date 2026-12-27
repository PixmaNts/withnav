//! The first start of a restored home ([`crate::store::restored`]).

use super::{Engine, EngineError};
use crate::workers::drive::COORDINATOR;

/// What the restore recorded of itself.
#[derive(Clone, Debug)]
pub struct RestoredHome {
    /// Identifies the restore.
    pub id: String,
    /// When the backup was made, in Unix milliseconds.
    pub backup_ms: i64,
}

/// What settling a restored home came to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RestoreSettled {
    /// Committed now: this many runs were stopped.
    Stopped(usize),
    /// An earlier pass had committed; nothing changed.
    Already,
    /// Nothing written: the clock is earlier than the backup.
    ClockBehind { now_ms: i64 },
}

impl Engine {
    /// Stops what the backup held unfinished and skips what came due since, in one transaction,
    /// with one incident for the owner. `auto_personas` are those whose tasks start by
    /// themselves. The host calls it before it starts any worker.
    pub async fn settle_restored(
        &self,
        home: RestoredHome,
        auto_personas: Vec<String>,
    ) -> Result<RestoreSettled, EngineError> {
        Ok(self
            .store
            .settle_restored(home, auto_personas, COORDINATOR, self.clock.clone())
            .await?)
    }
}
