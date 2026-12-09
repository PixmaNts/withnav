//! Pure workflow failure-streak decisions; the store owns ordering and atomicity.

/// One completed run's classification, after applying the specified exclusions.
/// Node retries are not run completions and must not be passed here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompletedRun {
    Failed,
    TimedOut,
    Succeeded,
    FailureBranch,
    Cancelled,
    Revoked,
    OutsideServiceUnavailable,
}

/// The streak is capped at the invalidation threshold. These values do not
/// imply that a workflow is enabled or that an incident has been committed.
/// Re-enabling without resetting `Invalid` prevents another invalidation decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Streak {
    Zero,
    One,
    Two,
    Invalid,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Decision {
    pub streak: Streak,
    /// The workflow must be invalidated and its incident created atomically
    /// with this completion. Not proof that either operation happened.
    pub invalidate_and_create_incident: bool,
}

/// Fold one run in committed finish order. The caller must classify revocation
/// before failure-branch handling. Mixed outage outcomes require a specification
/// decision before they can be classified here.
/// Once invalid, this helper does not reopen the workflow or request another incident.
pub fn finish(streak: Streak, run: CompletedRun) -> Decision {
    let next = if streak == Streak::Invalid {
        Streak::Invalid
    } else {
        match run {
            CompletedRun::Failed | CompletedRun::TimedOut => match streak {
                Streak::Zero => Streak::One,
                Streak::One => Streak::Two,
                Streak::Two => Streak::Invalid,
                Streak::Invalid => Streak::Invalid,
            },
            CompletedRun::Succeeded | CompletedRun::FailureBranch => Streak::Zero,
            CompletedRun::Cancelled
            | CompletedRun::Revoked
            | CompletedRun::OutsideServiceUnavailable => streak,
        }
    };
    Decision {
        streak: next,
        invalidate_and_create_incident: streak != Streak::Invalid && next == Streak::Invalid,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streak_fold_ignores_cancelled_and_outage() {
        let mut streak = Streak::Zero;
        for outcome in [
            CompletedRun::Failed,
            CompletedRun::Cancelled,
            CompletedRun::OutsideServiceUnavailable,
            CompletedRun::TimedOut,
        ] {
            let decision = finish(streak, outcome);
            assert!(!decision.invalidate_and_create_incident);
            streak = decision.streak;
        }
        assert_eq!(streak, Streak::Two);
        let third = finish(streak, CompletedRun::Failed);
        assert_eq!(
            third,
            Decision {
                streak: Streak::Invalid,
                invalidate_and_create_incident: true
            }
        );
        assert_eq!(
            finish(third.streak, CompletedRun::TimedOut),
            Decision {
                streak: Streak::Invalid,
                invalidate_and_create_incident: false
            }
        );
        for outcome in [CompletedRun::Succeeded, CompletedRun::FailureBranch] {
            assert_eq!(finish(Streak::Two, outcome).streak, Streak::Zero);
        }
    }

    #[test]
    fn preclassified_revocation_is_neutral_at_every_streak() {
        for streak in [Streak::Zero, Streak::One, Streak::Two, Streak::Invalid] {
            assert_eq!(
                finish(streak, CompletedRun::Revoked),
                Decision {
                    streak,
                    invalidate_and_create_incident: false
                }
            );
        }
    }

    #[test]
    fn completion_order_controls_whether_the_workflow_becomes_invalid() {
        let fold = |runs: &[CompletedRun]| {
            runs.iter()
                .fold(Streak::Zero, |state, &run| finish(state, run).streak)
        };
        assert_eq!(
            fold(&[
                CompletedRun::Failed,
                CompletedRun::Failed,
                CompletedRun::Succeeded,
                CompletedRun::Failed
            ]),
            Streak::One
        );
        assert_eq!(
            fold(&[
                CompletedRun::Succeeded,
                CompletedRun::Failed,
                CompletedRun::Failed,
                CompletedRun::Failed
            ]),
            Streak::Invalid
        );
    }

    #[test]
    fn invalid_streak_never_emits_a_second_incident() {
        for outcome in [
            CompletedRun::Failed,
            CompletedRun::TimedOut,
            CompletedRun::Succeeded,
            CompletedRun::FailureBranch,
            CompletedRun::Cancelled,
            CompletedRun::Revoked,
            CompletedRun::OutsideServiceUnavailable,
        ] {
            assert_eq!(
                finish(Streak::Invalid, outcome),
                Decision {
                    streak: Streak::Invalid,
                    invalidate_and_create_incident: false
                }
            );
        }
    }
}
