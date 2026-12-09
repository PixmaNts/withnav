//! Pure deadline and cancellation decisions. The caller supplies monotonic instants.

use std::time::{Duration, Instant};

/// An exact boundary requires the product's deadline convention to be settled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LimitStatus {
    NotReached,
    Boundary,
    Exceeded,
}

/// Checks elapsed time without constructing a potentially overflowing deadline.
/// `None` indicates that `now` predates `started` and must not authorize work.
/// `remaining_allowance` is the allowance at `started`, not at `now`.
pub fn expired(
    started: Instant,
    now: Instant,
    node_timeout: Duration,
    remaining_allowance: Duration,
) -> Option<(LimitStatus, LimitStatus)> {
    let elapsed = now.checked_duration_since(started)?;
    let status = |limit| match elapsed.cmp(&limit) {
        std::cmp::Ordering::Less => LimitStatus::NotReached,
        std::cmp::Ordering::Equal => LimitStatus::Boundary,
        std::cmp::Ordering::Greater => LimitStatus::Exceeded,
    };
    Some((status(node_timeout), status(remaining_allowance)))
}

/// What can be interrupted when cancellation has been requested.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ActiveWork {
    BetweenNodes,
    ToolFreeModel,
    OtherNode,
    EffectInFlight,
    WaitingCard,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cancellation {
    Cancel,
    InterruptModel,
    WaitForNode,
    WaitForEffect,
    WithdrawCard,
}

/// Returns a decision only; the caller performs any interruption or withdrawal.
pub fn cancellation(work: ActiveWork) -> Cancellation {
    match work {
        ActiveWork::BetweenNodes => Cancellation::Cancel,
        ActiveWork::ToolFreeModel => Cancellation::InterruptModel,
        ActiveWork::OtherNode => Cancellation::WaitForNode,
        ActiveWork::EffectInFlight => Cancellation::WaitForEffect,
        ActiveWork::WaitingCard => Cancellation::WithdrawCard,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_use_elapsed_monotonic_time_and_report_simultaneous_expiry() {
        let start = Instant::now();
        let second = Duration::from_secs(1);
        assert_eq!(
            expired(start, start, second, second * 2),
            Some((LimitStatus::NotReached, LimitStatus::NotReached))
        );
        assert_eq!(
            expired(start, start + second, second, second * 2),
            Some((LimitStatus::Boundary, LimitStatus::NotReached))
        );
        assert_eq!(
            expired(start, start + second, second * 2, second),
            Some((LimitStatus::NotReached, LimitStatus::Boundary))
        );
        assert_eq!(
            expired(start, start + second * 2, second, second),
            Some((LimitStatus::Exceeded, LimitStatus::Exceeded))
        );
        assert_eq!(expired(start + second, start, second, second), None);
        assert_eq!(
            expired(start, start, Duration::ZERO, second),
            Some((LimitStatus::Boundary, LimitStatus::NotReached))
        );
    }

    #[test]
    fn cancellation_preserves_active_effects() {
        assert_eq!(cancellation(ActiveWork::BetweenNodes), Cancellation::Cancel);
        assert_eq!(
            cancellation(ActiveWork::ToolFreeModel),
            Cancellation::InterruptModel
        );
        assert_eq!(
            cancellation(ActiveWork::OtherNode),
            Cancellation::WaitForNode
        );
        assert_eq!(
            cancellation(ActiveWork::EffectInFlight),
            Cancellation::WaitForEffect
        );
        assert_eq!(
            cancellation(ActiveWork::WaitingCard),
            Cancellation::WithdrawCard
        );
    }
}
