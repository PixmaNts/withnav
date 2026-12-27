//! A wall clock the test moves by hand, for the engine's reminders. Waits poll it: a test advances
//! it and the reminder worker notices within a few milliseconds.

#![allow(dead_code)]

use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use assistant_engine::ports::clock::{Clock, Wait};

#[derive(Debug)]
pub struct HandClock(Mutex<SystemTime>);

impl HandClock {
    pub fn new(now: SystemTime) -> Self {
        Self(Mutex::new(now))
    }

    pub fn advance(&self, by: Duration) {
        *self.0.lock().unwrap() += by;
    }

    pub fn set(&self, now: SystemTime) {
        *self.0.lock().unwrap() = now;
    }
}

impl Clock for HandClock {
    fn now(&self) -> SystemTime {
        *self.0.lock().unwrap()
    }

    fn wait_until(&self, deadline: SystemTime) -> Wait<'_> {
        Box::pin(async move {
            while self.now() < deadline {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
    }

    fn monotonic_now(&self) -> Instant {
        Instant::now()
    }

    fn wait_until_monotonic(&self, deadline: Instant) -> Wait<'_> {
        Box::pin(tokio::time::sleep_until(deadline.into()))
    }
}
