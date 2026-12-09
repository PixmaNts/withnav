//! Classify an effect in doubt; this module never performs I/O or grants a permit.

use assistant_core::execution::{
    DoubtRecovery, EffectClass, EffectEvent, EffectState, Verification, effect_transition,
};

/// A decision is not a committed transition or permission to call an actuator.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryDecision {
    /// The operation may be attempted again only after the live guard and limits.
    RetryWithGuard,
    /// Consult the connector using persisted verification data; do not resend.
    Verify,
    /// Commit the confirmed result and its associated checkpoint atomically.
    RecordSent,
    /// Commit a definite failure; a retry requires the live guard and the same effect key.
    RecordFailed,
    /// Atomically transition dispatching to unknown, stop the run and create one incident.
    RecordUnknownAndIncident,
}

/// Classify a dispatching record using the class stored when it was sent. A
/// decision does not override a stopped run or exhausted allowance; what
/// verification or retry can do after timeout is not yet specified.
/// The store must make incident creation unique on the transition to unknown.
pub fn on_doubt(persisted_class: EffectClass) -> RecoveryDecision {
    match persisted_class.on_doubt() {
        DoubtRecovery::RetryWithGuard => RecoveryDecision::RetryWithGuard,
        DoubtRecovery::Verify => RecoveryDecision::Verify,
        DoubtRecovery::StopUnknown => RecoveryDecision::RecordUnknownAndIncident,
    }
}

/// Only the class persisted at dispatch can validate a verification result.
/// `None` rejects the verification without deciding an effect transition.
pub fn on_verification(
    persisted_class: EffectClass,
    result: Verification,
) -> Option<RecoveryDecision> {
    match effect_transition(
        persisted_class,
        EffectState::Dispatching,
        EffectEvent::Verified(result),
    )? {
        EffectState::Sent => Some(RecoveryDecision::RecordSent),
        EffectState::Failed => Some(RecoveryDecision::RecordFailed),
        EffectState::Unknown => Some(RecoveryDecision::RecordUnknownAndIncident),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Decision-driven fake receiver; not the real actuator or guard port.
    struct FakeRemote {
        class: EffectClass,
        mutations: usize,
        calls: usize,
        searchable: bool,
    }

    impl FakeRemote {
        fn call(&mut self, accepted: bool) {
            self.calls += 1;
            if accepted
                && self.class != EffectClass::Read
                && (self.class != EffectClass::Idempotent || self.mutations == 0)
            {
                self.mutations += 1;
            }
        }

        fn verify(&self) -> Verification {
            if !self.searchable {
                Verification::Inconclusive
            } else if self.mutations > 0 {
                Verification::ConfirmedSent
            } else {
                Verification::ConfirmedNotSent
            }
        }
    }

    #[test]
    fn fake_recovery_decisions_limit_remote_mutations() {
        for class in [
            EffectClass::Read,
            EffectClass::Idempotent,
            EffectClass::Verifiable,
            EffectClass::NonIdempotent,
        ] {
            for accepted in [false, true] {
                for searchable in [false, true] {
                    let mut remote = FakeRemote {
                        class,
                        mutations: 0,
                        calls: 0,
                        searchable,
                    };
                    remote.call(accepted); // Response lost, irrespective of acceptance.
                    match on_doubt(class) {
                        RecoveryDecision::RetryWithGuard => remote.call(true), // Fake guard allows.
                        RecoveryDecision::Verify => {
                            match on_verification(class, remote.verify()).unwrap() {
                                RecoveryDecision::RecordFailed => remote.call(true), // Fake guard allows.
                                RecoveryDecision::RecordSent
                                | RecoveryDecision::RecordUnknownAndIncident => {}
                                other => panic!("unexpected verification decision: {other:?}"),
                            }
                        }
                        RecoveryDecision::RecordUnknownAndIncident => {}
                        other => panic!("unexpected recovery decision: {other:?}"),
                    }
                    assert!(
                        remote.mutations <= 1,
                        "{class:?} accepted={accepted} searchable={searchable}"
                    );
                    if class == EffectClass::Read {
                        assert_eq!(remote.mutations, 0);
                    }
                    if matches!(class, EffectClass::Read | EffectClass::Idempotent) {
                        assert_eq!(remote.calls, 2);
                    }
                    if class == EffectClass::Verifiable && !accepted && searchable {
                        assert_eq!(remote.mutations, 1);
                        assert_eq!(remote.calls, 2);
                    }
                    if class == EffectClass::NonIdempotent
                        || (class == EffectClass::Verifiable && (accepted || !searchable))
                    {
                        assert_eq!(remote.calls, 1);
                    }
                }
            }
        }
    }

    #[test]
    fn verification_is_accepted_only_for_persisted_verifiable_class() {
        for class in [
            EffectClass::Read,
            EffectClass::Idempotent,
            EffectClass::Verifiable,
            EffectClass::NonIdempotent,
        ] {
            for (result, decision) in [
                (Verification::ConfirmedSent, RecoveryDecision::RecordSent),
                (
                    Verification::ConfirmedNotSent,
                    RecoveryDecision::RecordFailed,
                ),
                (
                    Verification::Inconclusive,
                    RecoveryDecision::RecordUnknownAndIncident,
                ),
            ] {
                assert_eq!(
                    on_verification(class, result),
                    (class == EffectClass::Verifiable).then_some(decision)
                );
            }
        }
    }
}
