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

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll, Wake, Waker};
    use std::time::{Duration, Instant, SystemTime};

    use super::{Clock, Future, Pin, Wait};

    struct State {
        now: SystemTime,
        monotonic: Instant,
        next_id: usize,
        waiters: BTreeMap<usize, (Deadline, Waker)>,
    }

    #[derive(Clone, Copy)]
    enum Deadline {
        Wall(SystemTime),
        Monotonic(Instant),
    }

    impl Deadline {
        fn is_due(self, state: &State) -> bool {
            match self {
                Self::Wall(deadline) => state.now >= deadline,
                Self::Monotonic(deadline) => state.monotonic >= deadline,
            }
        }
    }

    struct ControlledClock(Arc<Mutex<State>>);

    impl ControlledClock {
        fn new(now: SystemTime) -> Self {
            Self(Arc::new(Mutex::new(State {
                now,
                monotonic: Instant::now(),
                next_id: 0,
                waiters: BTreeMap::new(),
            })))
        }

        fn advance(&self, duration: Duration) {
            self.update(|state| {
                state.now += duration;
                state.monotonic += duration;
            });
        }

        fn set_wall(&self, now: SystemTime) {
            self.update(|state| state.now = now);
        }

        fn update(&self, change: impl FnOnce(&mut State)) {
            let wakes = {
                let mut state = self.0.lock().unwrap();
                change(&mut state);
                let due: Vec<_> = state
                    .waiters
                    .iter()
                    .filter_map(|(&id, (deadline, _))| deadline.is_due(&state).then_some(id))
                    .collect();
                due.into_iter()
                    .map(|id| state.waiters.remove(&id).unwrap().1)
                    .collect::<Vec<_>>()
            };
            for waker in wakes {
                waker.wake();
            }
        }
    }

    struct ControlledWait {
        state: Arc<Mutex<State>>,
        deadline: Deadline,
        id: Option<usize>,
    }

    impl Future for ControlledWait {
        type Output = ();

        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
            let state = Arc::clone(&self.state);
            let mut state = state.lock().unwrap();
            if self.deadline.is_due(&state) {
                if let Some(id) = self.id.take() {
                    state.waiters.remove(&id);
                }
                return Poll::Ready(());
            }
            let id = *self.id.get_or_insert_with(|| {
                let id = state.next_id;
                state.next_id += 1;
                id
            });
            state
                .waiters
                .insert(id, (self.deadline, cx.waker().clone()));
            Poll::Pending
        }
    }

    impl Drop for ControlledWait {
        fn drop(&mut self) {
            if let Some(id) = self.id {
                self.state.lock().unwrap().waiters.remove(&id);
            }
        }
    }

    impl Clock for ControlledClock {
        fn now(&self) -> SystemTime {
            self.0.lock().unwrap().now
        }

        fn wait_until(&self, deadline: SystemTime) -> Wait<'_> {
            Box::pin(ControlledWait {
                state: Arc::clone(&self.0),
                deadline: Deadline::Wall(deadline),
                id: None,
            })
        }

        fn monotonic_now(&self) -> Instant {
            self.0.lock().unwrap().monotonic
        }

        fn wait_until_monotonic(&self, deadline: Instant) -> Wait<'_> {
            Box::pin(ControlledWait {
                state: Arc::clone(&self.0),
                deadline: Deadline::Monotonic(deadline),
                id: None,
            })
        }
    }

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
        assert!(clock.0.lock().unwrap().waiters.is_empty());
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
