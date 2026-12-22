//! The first start of a restored home ([`crate::store::restored`]).

use std::path::Path;

use super::{Engine, EngineError};
use crate::store::restored;
use crate::workers::drive::COORDINATOR;

/// What the restore recorded of itself.
#[derive(Clone, Debug)]
pub struct RestoredHome {
    /// Identifies the restore.
    pub id: String,
    /// When the backup was made, in Unix milliseconds.
    pub backup_ms: i64,
    /// [`restored_position`] of the backup's engine database.
    pub position: String,
}

/// What settling a restored home came to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RestoreSettled {
    /// Committed now: this many runs were stopped.
    Stopped(usize),
    /// An earlier pass had committed; nothing changed.
    Already,
    /// The home was used since the restore, by a release that settles nothing: left alone, and
    /// the owner told so once.
    InUse,
    /// Nothing written: the clock is earlier than the backup.
    ClockBehind { now_ms: i64 },
}

/// How far the engine database at `path` was used, to know later whether it was used since. A
/// missing file is an unused one.
pub fn restored_position(path: &Path) -> Result<String, EngineError> {
    Ok(restored::position_of(path)?)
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
