//! Controlled wall and monotonic clock for deterministic tests.

use crate::ports::clock::{Clock, Wait};
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant, SystemTime};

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

#[derive(Clone)]
pub struct ControlledClock(Arc<Mutex<State>>);

impl ControlledClock {
    pub fn new(now: SystemTime) -> Self {
        Self(Arc::new(Mutex::new(State {
            now,
            monotonic: Instant::now(),
            next_id: 0,
            waiters: BTreeMap::new(),
        })))
    }

    pub fn advance(&self, duration: Duration) {
        self.update(|state| {
            state.now += duration;
            state.monotonic += duration;
        });
    }

    pub fn set_wall(&self, now: SystemTime) {
        self.update(|state| state.now = now);
    }

    pub fn pending_waits(&self) -> usize {
        self.0.lock().unwrap().waiters.len()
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::clock::Clock;

    #[test]
    fn shared_clock_implements_unified_port() {
        let clock = ControlledClock::new(SystemTime::UNIX_EPOCH);
        let cloned = clock.clone();
        let before = cloned.monotonic_now();
        clock.advance(Duration::from_millis(125));
        assert_eq!(
            cloned.now(),
            SystemTime::UNIX_EPOCH + Duration::from_millis(125)
        );
        assert_eq!(
            cloned.monotonic_now().duration_since(before),
            Duration::from_millis(125)
        );
    }
}
