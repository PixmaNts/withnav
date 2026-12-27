//! Pure execution concepts.

/// Whether a call may be made again when its outcome is in doubt; every attempt needs a permit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EffectClass {
    Read,
    Idempotent,
    NonIdempotent,
}

impl EffectClass {
    /// Whether a call of this class whose outcome is in doubt may simply be made again.
    pub fn may_be_made_again(self) -> bool {
        match self {
            Self::Read | Self::Idempotent => true,
            Self::NonIdempotent => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunState {
    Held,
    Queued,
    Running,
    Waiting,
    Succeeded,
    Failed,
    TimedOut,
    Stopped,
    Cancelled,
}

impl RunState {
    /// Whether a run in this state never leaves it.
    pub fn is_finished(self) -> bool {
        match self {
            Self::Succeeded | Self::Failed | Self::TimedOut | Self::Stopped | Self::Cancelled => {
                true
            }
            Self::Held | Self::Queued | Self::Running | Self::Waiting => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunEvent {
    Release,
    Claim,
    Checkpoint,
    Reclaim,
    Wait,
    Resume,
    Succeed,
    Fail,
    TimeOut,
    OutcomeUnknown,
    Cancel,
    /// The database was restored from a backup; old side effects may already exist.
    Restore,
}

pub fn run_transition(state: RunState, event: RunEvent) -> Option<RunState> {
    use RunEvent as E;
    use RunState as S;
    match (state, event) {
        (S::Held, E::Release) => Some(S::Queued),
        (S::Queued, E::Claim) => Some(S::Running),
        (S::Running, E::Checkpoint) => Some(S::Running),
        (S::Running, E::Reclaim) => Some(S::Queued),
        (S::Running, E::Wait) => Some(S::Waiting),
        (S::Waiting, E::Resume) => Some(S::Queued),
        (S::Running, E::Succeed) => Some(S::Succeeded),
        (S::Running, E::Fail) => Some(S::Failed),
        (S::Running, E::TimeOut) => Some(S::TimedOut),
        (S::Running, E::OutcomeUnknown) => Some(S::Stopped),
        (S::Running | S::Waiting, E::Cancel) => Some(S::Cancelled),
        (S::Held | S::Queued | S::Running | S::Waiting, E::Restore) => Some(S::Stopped),
        _ => None,
    }
}

/// A fence is valid only for the current owner and generation, strictly before expiry.
/// Times are Unix milliseconds; generation changes are persisted atomically by the store.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Claim {
    pub owner: String,
    pub generation: u64,
    pub expires_at: i64,
}

impl Claim {
    pub fn permits(&self, owner: &str, generation: u64, now: i64) -> bool {
        self.owner == owner && self.generation == generation && now < self.expires_at
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_wait_releases_and_requeues_before_claim() {
        assert_eq!(
            run_transition(RunState::Running, RunEvent::Wait),
            Some(RunState::Waiting)
        );
        assert_eq!(run_transition(RunState::Waiting, RunEvent::Claim), None);
        assert_eq!(
            run_transition(RunState::Waiting, RunEvent::Resume),
            Some(RunState::Queued)
        );
        assert_eq!(run_transition(RunState::Succeeded, RunEvent::Claim), None);
    }

    #[test]
    fn expired_or_superseded_claim_does_not_permit_writes() {
        let claim = Claim {
            owner: "worker".into(),
            generation: 4,
            expires_at: 100,
        };
        assert!(claim.permits("worker", 4, 99));
        assert!(!claim.permits("worker", 4, 100));
        assert!(!claim.permits("worker", 3, 99));
        assert!(!claim.permits("other", 4, 99));
    }

    #[test]
    fn run_transition_table_is_exhaustive() {
        use RunEvent as E;
        use RunState as S;
        let states = [
            S::Held,
            S::Queued,
            S::Running,
            S::Waiting,
            S::Succeeded,
            S::Failed,
            S::TimedOut,
            S::Stopped,
            S::Cancelled,
        ];
        let events = [
            E::Release,
            E::Claim,
            E::Checkpoint,
            E::Reclaim,
            E::Wait,
            E::Resume,
            E::Succeed,
            E::Fail,
            E::TimeOut,
            E::OutcomeUnknown,
            E::Cancel,
            E::Restore,
        ];
        let permitted = [
            (S::Held, E::Release, S::Queued),
            (S::Queued, E::Claim, S::Running),
            (S::Running, E::Checkpoint, S::Running),
            (S::Running, E::Reclaim, S::Queued),
            (S::Running, E::Wait, S::Waiting),
            (S::Waiting, E::Resume, S::Queued),
            (S::Running, E::Succeed, S::Succeeded),
            (S::Running, E::Fail, S::Failed),
            (S::Running, E::TimeOut, S::TimedOut),
            (S::Running, E::OutcomeUnknown, S::Stopped),
            (S::Running, E::Cancel, S::Cancelled),
            (S::Waiting, E::Cancel, S::Cancelled),
            (S::Held, E::Restore, S::Stopped),
            (S::Queued, E::Restore, S::Stopped),
            (S::Running, E::Restore, S::Stopped),
            (S::Waiting, E::Restore, S::Stopped),
        ];
        for state in states {
            for event in events {
                let expected = permitted.iter().find_map(|&(from, action, to)| {
                    (from == state && action == event).then_some(to)
                });
                assert_eq!(
                    run_transition(state, event),
                    expected,
                    "{state:?} {event:?}"
                );
            }
        }
    }
}
