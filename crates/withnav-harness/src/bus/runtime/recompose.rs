//! Taking up a host's new composition in a session already open: its contract, tools, agents and
//! the persona's model. Only between two turns, when the next message arrives, so a turn under way
//! ends with what it had. The session service supplies the rebuilding ([`Recompose`]), so the bus
//! never imports it.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tokio_util::sync::CancellationToken;

use super::RuntimeStatus;
use crate::agent::actor::AgentActor;
use crate::bus::sequencer::Sequencer;

/// Rebuilds what the actor took from its host's composition.
pub type Recompose = Box<
    dyn for<'a> Fn(
            &'a mut AgentActor,
            &'a Arc<RuntimeStatus>,
            &'a Sequencer,
            &'a CancellationToken,
        ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>
        + Send
        + Sync,
>;

/// The host's composition count against the one a session was last built with: read through the
/// session's status, which may outlive its runtime.
#[derive(Debug, Clone)]
pub struct Composed {
    current: Arc<AtomicU64>,
    applied: Arc<AtomicU64>,
}

impl Composed {
    pub(super) fn stale(&self) -> bool {
        self.current.load(Ordering::Acquire) != self.applied.load(Ordering::Acquire)
    }
}

/// What rebuilds an open session. It holds the session service, so the runtime task alone owns it
/// and drops it when the session ends.
pub struct Recomposer {
    composed: Composed,
    apply: Recompose,
    /// Run before every message, a changed composition or not.
    refresh: Refresh,
}

/// Re-reads what may change with no new composition: the running model's provider.
pub type Refresh = Box<dyn Fn(&mut AgentActor, &Arc<RuntimeStatus>) + Send + Sync>;

impl std::fmt::Debug for Recomposer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Recomposer")
    }
}

impl Recomposer {
    /// For a session built with composition number `built_with` of `current`.
    pub fn new(
        current: Arc<AtomicU64>,
        built_with: u64,
        apply: Recompose,
        refresh: Refresh,
    ) -> Self {
        let applied = Arc::new(AtomicU64::new(built_with));
        Self {
            composed: Composed { current, applied },
            apply,
            refresh,
        }
    }

    pub(super) fn composed(&self) -> Composed {
        self.composed.clone()
    }

    pub(super) async fn run(
        &self,
        actor: &mut AgentActor,
        status: &Arc<RuntimeStatus>,
        sequencer: &Sequencer,
        cancel: &CancellationToken,
    ) {
        (self.refresh)(actor, status);
        // Read first: a composition installed while this one is applied is taken up next time.
        let number = self.composed.current.load(Ordering::Acquire);
        if number != self.composed.applied.load(Ordering::Acquire) {
            (self.apply)(actor, status, sequencer, cancel).await;
            self.composed.applied.store(number, Ordering::Release);
        }
    }
}
