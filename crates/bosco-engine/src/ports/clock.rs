//! Time boundary used by engine scheduling and deadlines.

use std::future::Future;
use std::pin::Pin;
use std::time::{Instant, SystemTime};

/// A wait which can be cancelled by dropping it.
pub type Wait<'a> = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

/// Wall time for calendar deadlines, monotonic time for elapsed deadlines.
pub trait Clock: Send + Sync {
    fn now(&self) -> SystemTime;

    /// Completes once the clock reaches `deadline`, including if already due.
    /// Dropping the returned future cancels the wait without advancing time.
    fn wait_until(&self, deadline: SystemTime) -> Wait<'_>;

    /// Current monotonic time; only compare instants from the same clock.
    fn monotonic_now(&self) -> Instant;

    /// Completes at a monotonic deadline; dropping the future cancels it.
    /// Wall clock adjustments must not change this deadline.
    fn wait_until_monotonic(&self, deadline: Instant) -> Wait<'_>;
}

/// The machine's clocks: wall time from the system, monotonic time from [`Instant`].
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }

    fn wait_until(&self, deadline: SystemTime) -> Wait<'_> {
        let delay = deadline
            .duration_since(SystemTime::now())
            .unwrap_or_default();
        Box::pin(tokio::time::sleep(delay))
    }

    fn monotonic_now(&self) -> Instant {
        Instant::now()
    }

    fn wait_until_monotonic(&self, deadline: Instant) -> Wait<'_> {
        Box::pin(tokio::time::sleep_until(deadline.into()))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::task::{Context, Wake, Waker};
    use std::time::{Duration, SystemTime};

    use super::Clock;
    use crate::test_support::clock::ControlledClock;

    #[derive(Default)]
    struct WakeCount(std::sync::atomic::AtomicUsize);

    impl Wake for WakeCount {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    #[test]
    fn headless_clock_controls_wait() {
        let start = SystemTime::UNIX_EPOCH;
        let clock = ControlledClock::new(start);
        let count = Arc::new(WakeCount::default());
        let waker = Waker::from(Arc::clone(&count));
        let mut cx = Context::from_waker(&waker);
        let deadline = start + Duration::from_secs(10);
        let mut wait = clock.wait_until(deadline);
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        clock.advance(Duration::from_secs(9));
        assert_eq!(clock.now(), start + Duration::from_secs(9));
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        assert_eq!(count.0.load(std::sync::atomic::Ordering::SeqCst), 0);
        clock.advance(Duration::from_secs(1));
        assert_eq!(count.0.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(wait.as_mut().poll(&mut cx).is_ready());
        assert!(clock.wait_until(deadline).as_mut().poll(&mut cx).is_ready());
    }

    #[test]
    fn dropping_wait_cancels_it_without_a_wake() {
        let clock = ControlledClock::new(SystemTime::UNIX_EPOCH);
        let count = Arc::new(WakeCount::default());
        let waker = Waker::from(Arc::clone(&count));
        let mut cx = Context::from_waker(&waker);
        let mut wait = clock.wait_until(clock.now() + Duration::from_secs(1));
        let mut monotonic_wait =
            clock.wait_until_monotonic(clock.monotonic_now() + Duration::from_secs(1));
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        assert!(monotonic_wait.as_mut().poll(&mut cx).is_pending());
        drop(wait);
        drop(monotonic_wait);
        assert_eq!(clock.pending_waits(), 0);
        clock.advance(Duration::from_secs(1));
        assert_eq!(count.0.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[test]
    fn wall_jump_does_not_change_monotonic_deadline() {
        let start = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
        let clock = ControlledClock::new(start);
        let monotonic_start = clock.monotonic_now();
        let count = Arc::new(WakeCount::default());
        let waker = Waker::from(Arc::clone(&count));
        let mut cx = Context::from_waker(&waker);
        let deadline = monotonic_start + Duration::from_secs(10);
        let mut wait = clock.wait_until_monotonic(deadline);
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        clock.set_wall(start + Duration::from_secs(3600));
        clock.set_wall(start - Duration::from_secs(60));
        assert_eq!(clock.monotonic_now(), monotonic_start);
        assert_eq!(count.0.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        clock.advance(Duration::from_secs(9));
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        clock.advance(Duration::from_secs(1));
        assert_eq!(count.0.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(wait.as_mut().poll(&mut cx).is_ready());
        assert!(
            clock
                .wait_until_monotonic(deadline)
                .as_mut()
                .poll(&mut cx)
                .is_ready()
        );
    }
}
