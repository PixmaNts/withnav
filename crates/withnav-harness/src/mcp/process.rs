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
        positive_pgid(child.id()?).map(Self)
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

/// Zero and what overflows would name the caller's own group or a single process.
fn positive_pgid(pid: u32) -> Option<Pid> {
    i32::try_from(pid)
        .ok()
        .filter(|pid| *pid > 0)
        .map(Pid::from_raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_group_id_rejects_zero_and_overflow() {
        assert!(positive_pgid(0).is_none());
        assert!(positive_pgid(i32::MAX as u32 + 1).is_none());
        assert!(positive_pgid(u32::MAX).is_none());
        assert_eq!(positive_pgid(1).unwrap().as_raw(), 1);
        assert_eq!(positive_pgid(i32::MAX as u32).unwrap().as_raw(), i32::MAX);
    }
}
