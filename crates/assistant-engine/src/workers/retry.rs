//! Pure retry decisions; the caller still owns scheduling and effect recovery.

use super::timeout::LimitStatus;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    /// A definite failure with no unresolved external effect.
    Definite,
    /// The specification disagrees with the implementation plan on retrying this.
    /// A timeout with an effect in flight must be classified as `EffectInDoubt`.
    NodeTimeout,
    /// An external operation may have happened; recovery must classify it first.
    EffectInDoubt,
    /// A guard refusal is not an ordinary retryable failure.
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
    /// Before another attempt, recheck allowance, cancellation and the live guard.
    RetryAfter(Duration),
    FailureBranch,
    Failed,
    /// Recovery is required, but does not authorize a retry or settle the run.
    RecoverEffect,
    Refused,
    /// The specification does not resolve the combination of conditions.
    Unresolved,
}

/// A timeout or exhausted allowance is never converted into an ordinary retry.
/// Passing `EffectInDoubt` requires recovery, including when time is exhausted.
pub fn decide(failure: Failure, allowance: LimitStatus, policy: RetryPolicy) -> RetryDecision {
    if failure == Failure::EffectInDoubt {
        return RetryDecision::RecoverEffect;
    }
    if failure == Failure::GuardRefused {
        return RetryDecision::Refused;
    }
    if failure == Failure::NodeTimeout || allowance != LimitStatus::NotReached {
        return RetryDecision::Unresolved;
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
    use super::super::timeout::{LimitStatus, expired};
    use super::*;
    use std::time::Instant;

    #[test]
    fn definite_failure_retries_then_takes_failure_branch() {
        // The planned outcome is conditional on resolving the spec contradiction.
        // A timeout does not authorize it in this slice.
        let start = Instant::now();
        let timeout = Duration::from_secs(1);
        let elapsed = Duration::from_millis(1100);
        let allowance_at_start = Duration::from_secs(10);
        assert_eq!(
            expired(start, start + elapsed, timeout, allowance_at_start),
            Some((LimitStatus::Exceeded, LimitStatus::NotReached))
        );
        let mut policy = RetryPolicy {
            retries_used: 0,
            retry_limit: 2,
            delay: Duration::from_millis(100),
            has_failure_branch: true,
        };
        assert_eq!(
            decide(Failure::NodeTimeout, LimitStatus::NotReached, policy),
            RetryDecision::Unresolved
        );
        for count in 0..=2 {
            policy.retries_used = count;
            let expected = if count < 2 {
                RetryDecision::RetryAfter(policy.delay)
            } else {
                RetryDecision::FailureBranch
            };
            assert_eq!(
                decide(Failure::Definite, LimitStatus::NotReached, policy),
                expected
            );
        }
    }

    #[test]
    fn no_retry_is_authorized_for_doubt_or_unsettled_limits() {
        let policy = RetryPolicy {
            retries_used: 0,
            retry_limit: 2,
            delay: Duration::ZERO,
            has_failure_branch: true,
        };
        for allowance in [
            LimitStatus::NotReached,
            LimitStatus::Exceeded,
            LimitStatus::Boundary,
        ] {
            assert_eq!(
                decide(Failure::EffectInDoubt, allowance, policy),
                RetryDecision::RecoverEffect
            );
            assert_eq!(
                decide(Failure::GuardRefused, allowance, policy),
                RetryDecision::Refused
            );
            assert_eq!(
                decide(Failure::NodeTimeout, allowance, policy),
                RetryDecision::Unresolved
            );
        }
        assert_eq!(
            decide(Failure::Definite, LimitStatus::Exceeded, policy),
            RetryDecision::Unresolved
        );
        assert_eq!(
            decide(Failure::Definite, LimitStatus::Boundary, policy),
            RetryDecision::Unresolved
        );
        let exhausted = RetryPolicy {
            retries_used: 2,
            has_failure_branch: false,
            ..policy
        };
        assert_eq!(
            decide(Failure::Definite, LimitStatus::NotReached, exhausted),
            RetryDecision::Failed
        );
    }
}
