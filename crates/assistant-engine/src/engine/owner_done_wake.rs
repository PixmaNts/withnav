//! The owner-completion worker: it drives the runs the owner's finishing of a task started.
//! Those runs are stored by the task write itself ([`crate::owner_done`]); nothing here admits
//! or decides who is woken. The host runs [`Engine::run_owner_done`] for as long as it serves:
//! it drives at start (runs left queued, or claimed by a stopped process once their lease
//! expired), after each owner task write that commits, and at least once a minute, so a run
//! whose claim expires is resumed. It drives only these runs, in its own task: a slow step never
//! delays a task write, a reminder, a mission or another source's runs, and a task write never
//! waits on a remote call.

use std::time::Duration;

use super::{Engine, EngineError};
use crate::workers::drive;

/// The longest the worker sleeps between two drains.
const MAX_SLEEP: Duration = Duration::from_secs(60);

impl Engine {
    /// Installs the `kanban` source and the `kanban.owner_done@1` kind if absent.
    pub(crate) async fn install_owner_done(&self) -> Result<(), EngineError> {
        let kind = crate::owner_done::kind_definition().map_err(EngineError::Store)?;
        Ok(self.store.install_owner_done(kind).await?)
    }

    /// Drives the runs owner completions started, those left queued or claimed by a stopped
    /// process included; returns how many finished.
    pub async fn drive_owner_done(&self) -> Result<u64, EngineError> {
        drive::drain(
            &self.store,
            self.clock.clone(),
            self.ports(),
            &drive::OWNER_DONE_SOURCES,
            &self.rules(),
            None,
            None,
        )
        .await
    }

    /// Drives the runs of owner completions, for as long as the host serves.
    pub async fn run_owner_done(self) {
        loop {
            // Taken before the drain: a write committed while it drives is driven next.
            let changed = self.owner_done.notified();
            if let Err(error) = self.drive_owner_done().await {
                tracing::error!(%error, "driving the runs of owner completions failed");
            }
            let wake = self.clock.now() + MAX_SLEEP;
            tokio::select! {
                () = self.clock.wait_until(wake) => {}
                () = changed => {}
            }
        }
    }
}
