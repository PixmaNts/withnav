//! Pure execution concepts.

/// How an effect in doubt may be recovered; every retry needs a new permit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EffectClass {
    Read,
    Idempotent,
    Verifiable,
    NonIdempotent,
}

/// What to do when a dispatched effect may already have happened.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DoubtRecovery {
    RetryWithGuard,
    Verify,
    StopUnknown,
}

impl EffectClass {
    pub fn on_doubt(self) -> DoubtRecovery {
        match self {
            Self::Read | Self::Idempotent => DoubtRecovery::RetryWithGuard,
            Self::Verifiable => DoubtRecovery::Verify,
            Self::NonIdempotent => DoubtRecovery::StopUnknown,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Verification {
    ConfirmedSent,
    ConfirmedNotSent,
    Inconclusive,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EffectState {
    Intent,
    Dispatching,
    Sent,
    Failed,
    Refused,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EffectEvent {
    GuardAllowed,
    GuardRefused,
    Sent,
    DefiniteFailure,
    Doubt,
    RetryDoubt,
    Verified(Verification),
    RetryAllowed,
}

/// Transition a record only; the caller must atomically persist it with the corresponding work.
/// Recovery must use the class persisted at dispatch, not a newly supplied actuator value.
pub fn effect_transition(
    class: EffectClass,
    state: EffectState,
    event: EffectEvent,
) -> Option<EffectState> {
    use EffectEvent as E;
    use EffectState as S;
    match (state, event) {
        (S::Intent, E::GuardAllowed) => Some(S::Dispatching),
        (S::Intent, E::GuardRefused) => Some(S::Refused),
        (S::Dispatching, E::Sent) => Some(S::Sent),
        (S::Dispatching, E::DefiniteFailure) => Some(S::Failed),
        (S::Dispatching, E::Doubt) if class == EffectClass::NonIdempotent => Some(S::Unknown),
        (S::Dispatching, E::RetryDoubt)
            if matches!(class, EffectClass::Read | EffectClass::Idempotent) =>
        {
            Some(S::Intent)
        }
        (S::Dispatching, E::Verified(result)) if class == EffectClass::Verifiable => {
            Some(match result {
                Verification::ConfirmedSent => S::Sent,
                Verification::ConfirmedNotSent => S::Failed,
                Verification::Inconclusive => S::Unknown,
            })
        }
        (S::Failed, E::RetryAllowed) => Some(S::Intent),
        _ => None,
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
    fn doubt_never_blindly_retries_a_non_idempotent_effect() {
        assert_eq!(EffectClass::Read.on_doubt(), DoubtRecovery::RetryWithGuard);
        assert_eq!(
            EffectClass::Idempotent.on_doubt(),
            DoubtRecovery::RetryWithGuard
        );
        assert_eq!(EffectClass::Verifiable.on_doubt(), DoubtRecovery::Verify);
        assert_eq!(
            EffectClass::NonIdempotent.on_doubt(),
            DoubtRecovery::StopUnknown
        );
        assert_eq!(
            effect_transition(
                EffectClass::NonIdempotent,
                EffectState::Dispatching,
                EffectEvent::Doubt
            ),
            Some(EffectState::Unknown)
        );
        assert_eq!(
            effect_transition(
                EffectClass::NonIdempotent,
                EffectState::Unknown,
                EffectEvent::RetryAllowed
            ),
            None
        );
    }

    #[test]
    fn effect_transition_requires_dispatch_and_definite_negative_for_retry() {
        assert_eq!(
            effect_transition(EffectClass::Read, EffectState::Intent, EffectEvent::Sent),
            None
        );
        assert_eq!(
            effect_transition(
                EffectClass::Read,
                EffectState::Intent,
                EffectEvent::GuardRefused
            ),
            Some(EffectState::Refused)
        );
        assert_eq!(
            effect_transition(
                EffectClass::Verifiable,
                EffectState::Dispatching,
                EffectEvent::Verified(Verification::ConfirmedNotSent)
            ),
            Some(EffectState::Failed)
        );
        assert_eq!(
            effect_transition(
                EffectClass::Verifiable,
                EffectState::Failed,
                EffectEvent::RetryAllowed
            ),
            Some(EffectState::Intent)
        );
        assert_eq!(
            effect_transition(
                EffectClass::Verifiable,
                EffectState::Refused,
                EffectEvent::RetryAllowed
            ),
            None
        );
    }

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
    fn run_effect_transition_table() {
        use EffectClass::*;
        use EffectEvent as E;
        use EffectState as S;
        let classes = [Read, Idempotent, Verifiable, NonIdempotent];
        let states = [
            S::Intent,
            S::Dispatching,
            S::Sent,
            S::Failed,
            S::Refused,
            S::Unknown,
        ];
        let events = [
            E::GuardAllowed,
            E::GuardRefused,
            E::Sent,
            E::DefiniteFailure,
            E::Doubt,
            E::RetryDoubt,
            E::Verified(Verification::ConfirmedSent),
            E::Verified(Verification::ConfirmedNotSent),
            E::Verified(Verification::Inconclusive),
            E::RetryAllowed,
        ];
        for class in classes {
            for state in states {
                for event in events {
                    let expected = match (state, event) {
                        (S::Intent, E::GuardAllowed) => Some(S::Dispatching),
                        (S::Intent, E::GuardRefused) => Some(S::Refused),
                        (S::Dispatching, E::Sent) => Some(S::Sent),
                        (S::Dispatching, E::DefiniteFailure) => Some(S::Failed),
                        (S::Dispatching, E::Doubt) if class == NonIdempotent => Some(S::Unknown),
                        (S::Dispatching, E::RetryDoubt) if matches!(class, Read | Idempotent) => {
                            Some(S::Intent)
                        }
                        (S::Dispatching, E::Verified(Verification::ConfirmedSent))
                            if class == Verifiable =>
                        {
                            Some(S::Sent)
                        }
                        (S::Dispatching, E::Verified(Verification::ConfirmedNotSent))
                            if class == Verifiable =>
                        {
                            Some(S::Failed)
                        }
                        (S::Dispatching, E::Verified(Verification::Inconclusive))
                            if class == Verifiable =>
                        {
                            Some(S::Unknown)
                        }
                        (S::Failed, E::RetryAllowed) => Some(S::Intent),
                        _ => None,
                    };
                    assert_eq!(
                        effect_transition(class, state, event),
                        expected,
                        "{class:?} {state:?} {event:?}"
                    );
                }
            }
            match class.on_doubt() {
                DoubtRecovery::RetryWithGuard => assert_eq!(
                    effect_transition(class, S::Dispatching, E::RetryDoubt),
                    Some(S::Intent)
                ),
                DoubtRecovery::Verify => {
                    assert_eq!(effect_transition(class, S::Dispatching, E::Doubt), None)
                }
                DoubtRecovery::StopUnknown => assert_eq!(
                    effect_transition(class, S::Dispatching, E::Doubt),
                    Some(S::Unknown)
                ),
            }
        }
        assert_eq!(
            run_transition(RunState::Running, RunEvent::Reclaim),
            Some(RunState::Queued)
        );
    }
}
