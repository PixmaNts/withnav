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

/// Perform the connector check outside the store transaction and commit its fenced result.
#[allow(dead_code)] // Recovery scheduling is not wired yet.
pub(crate) async fn verify_reclaimed(
    store: &crate::store::Store,
    hold: crate::store::claim::RecoveryHold,
    request: crate::ports::verification::VerificationRequest,
    verifier: &dyn crate::ports::verification::Verifier,
    coordinator: String,
    clock: std::sync::Arc<dyn crate::ports::clock::Clock>,
) -> Result<(), crate::run::RunError> {
    let effect_id = request.effect_id.clone();
    let result = verifier.verify(request).await;
    store
        .resolve_verified(hold, effect_id, result, coordinator, clock)
        .await
}

/// Recover one known expired running claim; never dispatches or authorizes effects.
/// The caller owns trusted verifier routing and may call again after a hold expires.
/// A deadline leaves the hold unresolved; a later pass must reclaim it again.
#[allow(dead_code)] // Startup orchestration and verifier routing are not wired yet.
pub(crate) async fn recover_expired_run(
    store: &crate::store::Store,
    run_id: String,
    recovery_owner: String,
    lease_ms: i64,
    coordinator: String,
    clock: std::sync::Arc<dyn crate::ports::clock::Clock>,
    verifier: &dyn crate::ports::verification::Verifier,
) -> Result<(), crate::run::RunError> {
    use crate::store::claim::ReclaimOutcome;
    // Count queue time conservatively so verification never gets a fresh lease budget.
    let started = clock.monotonic_now();
    match store
        .reclaim_expired(
            run_id,
            recovery_owner,
            lease_ms,
            clock.clone(),
            coordinator.clone(),
        )
        .await?
    {
        ReclaimOutcome::Absent | ReclaimOutcome::Queued | ReclaimOutcome::Stopped => Ok(()),
        ReclaimOutcome::Verify { hold, request, .. } => {
            let deadline = started
                .checked_add(std::time::Duration::from_millis(
                    u64::try_from(lease_ms).map_err(|_| crate::run::RunError::InvalidExpiry)?,
                ))
                .ok_or(crate::run::RunError::InvalidExpiry)?;
            tokio::select! {
                biased;
                _ = clock.wait_until_monotonic(deadline) => Err(crate::run::RunError::StaleClaim),
                result = verify_reclaimed(store, hold, request, verifier, coordinator, clock.clone()) => result,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::Permit;
    use crate::guard::Dispatching;
    use crate::ports::actuator::{Actuator, EffectOutcome};
    use crate::test_support::ports::{ActuatorMode, RecordingActuator};

    #[cfg(unix)]
    #[test]
    #[ignore = "only invoked as a subprocess by the restart test"]
    fn restart_receiver_child() {
        use crate::test_support::ports::RestartReceiver;
        const CHILD: &str = "ASSISTANT_FAKE_RECEIVER_DIR";
        const CLASS: &str = "ASSISTANT_FAKE_RECEIVER_CLASS";
        let class = match std::env::var(CLASS).unwrap().as_str() {
            "read" => EffectClass::Read,
            "idempotent" => EffectClass::Idempotent,
            "verifiable" => EffectClass::Verifiable,
            _ => panic!("unknown class"),
        };
        {
            let fake = RestartReceiver::new(
                std::env::var_os(CHILD).unwrap().into(),
                class,
                ActuatorMode::AcceptedThenTimeout,
            );
            let runtime = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            let result = runtime.block_on(
                fake.perform(Permit::issue(Dispatching::fake("effect")), "request".into()),
            );
            assert!(matches!(result, EffectOutcome::InDoubt));
            crate::test_support::crash_points::park("FAKE_ACCEPTED").unwrap();
            unreachable!();
        }
    }

    #[cfg(unix)]
    #[test]
    fn fake_receiver_counts_survive_process_restart() {
        use crate::test_support::{crash_points::kill_at_marker, ports::RestartReceiver};
        use std::process::Command;
        const CHILD: &str = "ASSISTANT_FAKE_RECEIVER_DIR";
        const CLASS: &str = "ASSISTANT_FAKE_RECEIVER_CLASS";
        let parse = |name: &str| match name {
            "read" => EffectClass::Read,
            "idempotent" => EffectClass::Idempotent,
            "verifiable" => EffectClass::Verifiable,
            _ => panic!("unknown class"),
        };
        for name in ["read", "idempotent", "verifiable"] {
            let dir = tempfile::tempdir().unwrap();
            let mut child = Command::new(std::env::current_exe().unwrap());
            child
                .args([
                    "--exact",
                    "effects::recovery::tests::restart_receiver_child",
                    "--nocapture",
                    "--ignored",
                ])
                .env(CHILD, dir.path())
                .env(CLASS, name);
            kill_at_marker(&mut child, "FAKE_ACCEPTED");
            let class = parse(name);
            let receiver = RestartReceiver::new(dir.path().into(), class, ActuatorMode::Success);
            assert_eq!(
                receiver.counts().unwrap(),
                (1, usize::from(class != EffectClass::Read))
            );
            let runtime = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            match on_doubt(class) {
                RecoveryDecision::RetryWithGuard => assert!(matches!(
                    runtime.block_on(
                        receiver
                            .perform(Permit::issue(Dispatching::fake("effect")), "request".into())
                    ),
                    EffectOutcome::Succeeded(())
                )),
                RecoveryDecision::Verify => {
                    let result = if receiver.delivered("effect").unwrap() {
                        Verification::ConfirmedSent
                    } else {
                        Verification::ConfirmedNotSent
                    };
                    assert_eq!(
                        on_verification(class, result),
                        Some(RecoveryDecision::RecordSent)
                    );
                }
                other => panic!("unexpected decision: {other:?}"),
            }
            let expected_calls = if class == EffectClass::Verifiable {
                1
            } else {
                2
            };
            assert_eq!(
                receiver.counts().unwrap(),
                (expected_calls, usize::from(class != EffectClass::Read))
            );
        }
    }

    #[tokio::test]
    async fn fake_doubt_recovery_follows_class_decisions() {
        for class in [
            EffectClass::Read,
            EffectClass::Idempotent,
            EffectClass::Verifiable,
            EffectClass::NonIdempotent,
        ] {
            for mode in [ActuatorMode::Timeout, ActuatorMode::AcceptedThenTimeout] {
                for searchable in [false, true] {
                    let fake = RecordingActuator::new(class, [mode, ActuatorMode::Success]);
                    let permit = || Permit::issue(Dispatching::fake("effect"));
                    assert_eq!(
                        fake.perform(permit(), "request".into()).await,
                        EffectOutcome::InDoubt
                    );
                    match on_doubt(class) {
                        RecoveryDecision::RetryWithGuard => {
                            // A fake guard allows the retry; no real authorization is exercised.
                            assert_eq!(
                                fake.perform(permit(), "request".into()).await,
                                EffectOutcome::Succeeded(())
                            );
                        }
                        RecoveryDecision::Verify => {
                            let verified = if !searchable {
                                Verification::Inconclusive
                            } else if fake.deliveries() > 0 {
                                Verification::ConfirmedSent
                            } else {
                                Verification::ConfirmedNotSent
                            };
                            match on_verification(class, verified).unwrap() {
                                RecoveryDecision::RecordFailed => assert_eq!(
                                    fake.perform(permit(), "request".into()).await,
                                    EffectOutcome::Succeeded(())
                                ),
                                RecoveryDecision::RecordSent
                                | RecoveryDecision::RecordUnknownAndIncident => {}
                                other => panic!("unexpected verification: {other:?}"),
                            }
                        }
                        RecoveryDecision::RecordUnknownAndIncident => {}
                        other => panic!("unexpected decision: {other:?}"),
                    }
                    assert!(
                        fake.deliveries() <= 1,
                        "{class:?} {mode:?} searchable={searchable}"
                    );
                    if class == EffectClass::Read {
                        assert_eq!(fake.deliveries(), 0);
                    }
                    if matches!(class, EffectClass::Read | EffectClass::Idempotent) {
                        assert_eq!(fake.calls().len(), 2);
                    }
                    if class == EffectClass::Verifiable
                        && mode == ActuatorMode::Timeout
                        && searchable
                    {
                        assert_eq!(fake.calls().len(), 2);
                        assert_eq!(fake.deliveries(), 1);
                    }
                    if class == EffectClass::NonIdempotent
                        || (class == EffectClass::Verifiable
                            && (mode == ActuatorMode::AcceptedThenTimeout || !searchable))
                    {
                        assert_eq!(fake.calls().len(), 1);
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
