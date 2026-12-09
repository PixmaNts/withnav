//! Pure retry and timeout decisions; no effects or scheduling are performed here.

use super::timeout::LimitStatus;
use std::time::Duration;

/// N1 limit overruns are not represented here and must not be mapped to either
/// ordinary definite failure or node timeout.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    Definite,
    /// A confirmed timeout; the exact deadline boundary remains undecided.
    NodeTimeout,
    EffectInDoubt,
    GuardRefused,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RetryPolicy {
    /// Retries already started, excluding the initial attempt.
    pub retries_used: u32,
    pub retry_limit: u32,
    pub delay: Duration,
    pub has_failure_branch: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RetryDecision {
    /// Recheck allowance, cancellation and the live guard before another attempt.
    RetryAfter(Duration),
    FailureBranch,
    Failed,
    /// Stop starting effects and end the run timed out. If an effect was in flight,
    /// record and recover its doubt before finalizing the outcome.
    TimedOut {
        effect_in_doubt: bool,
    },
    /// Requires recovery; this does not authorize a retry or settle the run.
    RecoverEffect,
    Refused,
    /// The exact allowance boundary has no specified ordering.
    Unresolved,
}

/// `effect_in_flight` is observed independently from the failure and allowance.
/// The caller must not dispatch a new effect on `TimedOut`, `RecoverEffect` or
/// `Unresolved`.
pub fn decide(
    failure: Failure,
    allowance: LimitStatus,
    effect_in_flight: bool,
    policy: RetryPolicy,
) -> RetryDecision {
    if failure == Failure::NodeTimeout || allowance == LimitStatus::Exceeded {
        return RetryDecision::TimedOut {
            effect_in_doubt: effect_in_flight || failure == Failure::EffectInDoubt,
        };
    }
    if effect_in_flight || failure == Failure::EffectInDoubt {
        return RetryDecision::RecoverEffect;
    }
    if allowance == LimitStatus::Boundary {
        return RetryDecision::Unresolved;
    }
    if failure == Failure::GuardRefused {
        return RetryDecision::Refused;
    }
    if policy.retries_used < policy.retry_limit {
        RetryDecision::RetryAfter(policy.delay)
    } else if policy.has_failure_branch {
        RetryDecision::FailureBranch
    } else {
        RetryDecision::Failed
    }
}

#[cfg(test)]
mod tests {
    use super::super::timeout::expired;
    use super::*;
    use std::time::Instant;

    fn policy() -> RetryPolicy {
        RetryPolicy {
            retries_used: 0,
            retry_limit: 2,
            delay: Duration::from_millis(100),
            has_failure_branch: true,
        }
    }

    #[test]
    fn node_timeout_stops_without_retry_or_failure_branch() {
        let start = Instant::now();
        let (node, allowance) = expired(
            start,
            start + Duration::from_millis(1100),
            Duration::from_secs(1),
            Duration::from_secs(10),
        )
        .unwrap();
        assert_eq!(node, LimitStatus::Exceeded);
        for effect_in_flight in [false, true] {
            for retries_used in [0, 2] {
                let policy = RetryPolicy {
                    retries_used,
                    ..policy()
                };
                assert_eq!(
                    decide(Failure::NodeTimeout, allowance, effect_in_flight, policy),
                    RetryDecision::TimedOut {
                        effect_in_doubt: effect_in_flight
                    }
                );
            }
        }
    }

    #[test]
    fn allowance_exhaustion_ends_run_and_preserves_effect_doubt() {
        for failure in [
            Failure::Definite,
            Failure::NodeTimeout,
            Failure::EffectInDoubt,
            Failure::GuardRefused,
        ] {
            for effect_in_flight in [false, true] {
                assert_eq!(
                    decide(failure, LimitStatus::Exceeded, effect_in_flight, policy()),
                    RetryDecision::TimedOut {
                        effect_in_doubt: effect_in_flight || failure == Failure::EffectInDoubt
                    }
                );
            }
        }
    }

    #[test]
    fn definite_failure_retries_then_takes_failure_branch() {
        let mut policy = policy();
        for count in 0..=2 {
            policy.retries_used = count;
            let expected = if count < 2 {
                RetryDecision::RetryAfter(policy.delay)
            } else {
                RetryDecision::FailureBranch
            };
            assert_eq!(
                decide(Failure::Definite, LimitStatus::NotReached, false, policy),
                expected
            );
        }
        policy.has_failure_branch = false;
        assert_eq!(
            decide(Failure::Definite, LimitStatus::NotReached, false, policy),
            RetryDecision::Failed
        );
    }

    #[test]
    fn doubt_refusal_and_undecided_boundary_never_retry() {
        assert_eq!(
            decide(Failure::Definite, LimitStatus::NotReached, true, policy()),
            RetryDecision::RecoverEffect
        );
        assert_eq!(
            decide(
                Failure::EffectInDoubt,
                LimitStatus::NotReached,
                false,
                policy()
            ),
            RetryDecision::RecoverEffect
        );
        assert_eq!(
            decide(
                Failure::GuardRefused,
                LimitStatus::NotReached,
                false,
                policy()
            ),
            RetryDecision::Refused
        );
        assert_eq!(
            decide(Failure::Definite, LimitStatus::Boundary, false, policy()),
            RetryDecision::Unresolved
        );
        assert_eq!(
            decide(Failure::Definite, LimitStatus::Boundary, true, policy()),
            RetryDecision::RecoverEffect
        );
        assert_eq!(
            decide(
                Failure::EffectInDoubt,
                LimitStatus::Boundary,
                false,
                policy()
            ),
            RetryDecision::RecoverEffect
        );
        assert_eq!(
            decide(Failure::NodeTimeout, LimitStatus::Boundary, true, policy()),
            RetryDecision::TimedOut {
                effect_in_doubt: true
            }
        );
    }
}
