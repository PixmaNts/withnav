//! A child started in a process group of its own: how it and its descendants are stopped.
use nix::{
    sys::signal::{Signal, killpg},
    unistd::Pid,
};
use std::time::Duration;
use tokio::process::Child;

/// The process group of a child spawned with `process_group(0)`. Dropping it kills the group,
/// so no descendant outlives a caller that was itself dropped.
pub struct Group(Pid);

impl Drop for Group {
    fn drop(&mut self) {
        let _ = killpg(self.0, Signal::SIGKILL);
    }
}

impl Group {
    pub fn of(child: &Child) -> Option<Self> {
        let pid = child.id().and_then(|id| i32::try_from(id).ok())?;
        (pid > 0).then(|| Self(Pid::from_raw(pid)))
    }

    /// Leaves the group running: its command ended by itself.
    pub(crate) fn release(self) {
        std::mem::forget(self);
    }

    /// Stops the group and reaps `child`, whose standard input the caller has already closed:
    /// time for the cooperative EOF, then SIGTERM, then SIGKILL after `grace`.
    pub async fn stop(self, child: &mut Child, grace: Duration) {
        let _ = tokio::time::timeout(Duration::from_millis(100), child.wait()).await;
        let _ = killpg(self.0, Signal::SIGTERM);
        let deadline = tokio::time::Instant::now() + grace;
        // The launcher may already be gone while descendants still run SIGTERM cleanup.
        // Reap the launcher but use group existence, not its exit, to end the grace period.
        while !matches!(killpg(self.0, None), Err(nix::errno::Errno::ESRCH))
            && tokio::time::Instant::now() < deadline
        {
            let _ = child.try_wait();
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        drop(self);
        let _ = child.wait().await;
    }
}
