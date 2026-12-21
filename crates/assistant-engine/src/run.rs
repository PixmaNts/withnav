//! In-memory run transitions and claim fencing, without durable storage or effects.
//!
//! A storage implementation must check the fence and write the associated data in
//! the same transaction, using an authoritative current time. These values alone
//! do not provide durable or cross-process fencing or effect recovery and must
//! not be used to dispatch real effects.

use crate::ports::clock::Clock;
use assistant_core::execution::{Claim, RunEvent, RunState, run_transition};
use std::time::UNIX_EPOCH;

/// Identifies a particular claim, not just the worker that holds it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClaimToken {
    run_id: String,
    owner: String,
    generation: u64,
}

impl ClaimToken {
    pub(crate) fn new(run_id: String, owner: String, generation: u64) -> Result<Self, RunError> {
        i64::try_from(generation).map_err(|_| RunError::GenerationExhausted)?;
        Ok(Self {
            run_id,
            owner,
            generation,
        })
    }

    pub(crate) fn run_id(&self) -> &str {
        &self.run_id
    }
    pub(crate) fn owner(&self) -> &str {
        &self.owner
    }
    #[cfg(test)]
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }
    pub(crate) fn stored_generation(&self) -> Result<i64, RunError> {
        i64::try_from(self.generation).map_err(|_| RunError::GenerationExhausted)
    }
}

pub(crate) fn next_generation(current: u64) -> Result<u64, RunError> {
    let next = current
        .checked_add(1)
        .ok_or(RunError::GenerationExhausted)?;
    i64::try_from(next).map_err(|_| RunError::GenerationExhausted)?;
    Ok(next)
}

/// Convert the authoritative wall clock without making an invalid time look live.
pub(crate) fn clock_ms(clock: &dyn Clock) -> Result<i64, RunError> {
    let elapsed = clock
        .now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| RunError::InvalidClock)?;
    i64::try_from(elapsed.as_millis()).map_err(|_| RunError::InvalidClock)
}

/// A single run's state; callers must serialize access with their storage writes.
#[derive(Debug)]
pub struct Run {
    id: String,
    state: RunState,
    generation: u64,
    claim: Option<Claim>,
    #[allow(dead_code)] // The execution driver is not connected yet.
    position: Option<RunPosition>,
}

/// The position after a run's last step, where it waits to be finished. `$` is never part of a
/// step id, so no step can take it.
pub(crate) const END_NODE: &str = "$end";

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RunPosition {
    pub(crate) next_node: String,
    pub(crate) iteration: i64,
    pub(crate) remaining_ms: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunError {
    InvalidTransition,
    InvalidExpiry,
    GenerationExhausted,
    StaleClaim,
    IterationMismatch,
    /// The task a step creates was refused (already there, or against the task rules): the run
    /// did not advance.
    TaskRefused,
    /// The task a step updates was refused, and why (no such task, a revision the definition did
    /// not see, or a transition the domain forbids): nothing was written and the run did not
    /// advance.
    TaskUpdateRefused(crate::kanban::TaskUpdateRefusal),
    /// The task step exhausted its active allowance before committing.
    AllowanceExhausted,
    InvalidClock,
    StoreBusy,
    Store,
}

impl Run {
    /// Create an already-admitted run. Admission itself is outside this module.
    /// `id` must be unique among runs in the storage domain.
    pub fn new(id: String, held: bool) -> Self {
        Self {
            id,
            state: if held {
                RunState::Held
            } else {
                RunState::Queued
            },
            generation: 0,
            claim: None,
            position: None,
        }
    }

    pub fn state(&self) -> RunState {
        self.state
    }

    #[allow(dead_code)] // The execution driver is not connected yet.
    pub(crate) fn from_claim(token: &ClaimToken, expires_at: i64, position: RunPosition) -> Self {
        Self {
            id: token.run_id.clone(),
            state: RunState::Running,
            generation: token.generation,
            claim: Some(Claim {
                owner: token.owner.clone(),
                generation: token.generation,
                expires_at,
            }),
            position: Some(position),
        }
    }

    #[allow(dead_code)] // The execution driver is not connected yet.
    pub(crate) fn position(&self) -> Option<&RunPosition> {
        self.position.as_ref()
    }

    #[allow(dead_code)] // The execution driver is not connected yet.
    pub(crate) fn take_checkpoint_position(
        &mut self,
        token: &ClaimToken,
    ) -> Result<RunPosition, RunError> {
        if self.state != RunState::Running
            || self.id != token.run_id
            || self.generation != token.generation
            || self
                .claim
                .as_ref()
                .is_none_or(|claim| claim.owner != token.owner)
        {
            return Err(RunError::StaleClaim);
        }
        self.position.take().ok_or(RunError::InvalidTransition)
    }

    /// Apply only a position acknowledged by the store; the transaction owns the fence check.
    #[allow(dead_code)] // The execution driver is not connected yet.
    pub(crate) fn checkpoint_committed(
        &mut self,
        token: &ClaimToken,
        position: RunPosition,
    ) -> Result<(), RunError> {
        if self.state != RunState::Running
            || self.id != token.run_id
            || self.generation != token.generation
            || self
                .claim
                .as_ref()
                .is_none_or(|claim| claim.owner != token.owner)
        {
            return Err(RunError::StaleClaim);
        }
        self.position = Some(position);
        Ok(())
    }

    /// Times are Unix milliseconds, as in the core claim rules.
    pub fn claim(
        &mut self,
        owner: String,
        now: i64,
        expires_at: i64,
    ) -> Result<ClaimToken, RunError> {
        let next =
            run_transition(self.state, RunEvent::Claim).ok_or(RunError::InvalidTransition)?;
        if expires_at <= now {
            return Err(RunError::InvalidExpiry);
        }
        let generation = next_generation(self.generation)?;
        let token = ClaimToken::new(self.id.clone(), owner, generation)?;
        self.claim = Some(Claim {
            owner: token.owner.clone(),
            generation,
            expires_at,
        });
        self.generation = generation;
        self.state = next;
        Ok(token)
    }

    /// Renew only a live claim, without changing its generation.
    pub fn renew(&mut self, token: &ClaimToken, now: i64, lease_ms: i64) -> Result<i64, RunError> {
        if lease_ms <= 0 {
            return Err(RunError::InvalidExpiry);
        }
        let expires_at = now.checked_add(lease_ms).ok_or(RunError::InvalidExpiry)?;
        self.check_claim(token, now)?;
        let claim = self.claim.as_mut().ok_or(RunError::StaleClaim)?;
        claim.expires_at = claim.expires_at.max(expires_at);
        Ok(claim.expires_at)
    }

    /// Return an expired running claim to the queue; effects are not modeled here.
    pub fn reclaim_expired(&mut self, now: i64) -> Result<(), RunError> {
        let claim = self.claim.as_ref().ok_or(RunError::InvalidTransition)?;
        if now < claim.expires_at {
            return Err(RunError::InvalidTransition);
        }
        self.state =
            run_transition(self.state, RunEvent::Reclaim).ok_or(RunError::InvalidTransition)?;
        self.claim = None;
        Ok(())
    }

    /// Transition work owned by a worker. Data writes must share this operation's transaction.
    pub fn advance(
        &mut self,
        token: &ClaimToken,
        now: i64,
        event: RunEvent,
    ) -> Result<(), RunError> {
        if !matches!(
            event,
            RunEvent::Checkpoint
                | RunEvent::Wait
                | RunEvent::Succeed
                | RunEvent::Fail
                | RunEvent::TimeOut
                | RunEvent::OutcomeUnknown
                | RunEvent::Cancel
        ) {
            return Err(RunError::InvalidTransition);
        }
        self.check_claim(token, now)?;
        self.state = run_transition(self.state, event).ok_or(RunError::InvalidTransition)?;
        if self.state != RunState::Running {
            self.claim = None;
        }
        Ok(())
    }

    /// Apply a transition that does not belong to a worker.
    pub fn transition(&mut self, event: RunEvent) -> Result<(), RunError> {
        if !matches!(
            event,
            RunEvent::Release | RunEvent::Resume | RunEvent::Restore
        ) && !(event == RunEvent::Cancel && self.state == RunState::Waiting)
        {
            return Err(RunError::InvalidTransition);
        }
        self.state = run_transition(self.state, event).ok_or(RunError::InvalidTransition)?;
        if self.state != RunState::Running {
            self.claim = None;
        }
        Ok(())
    }

    fn check_claim(&self, token: &ClaimToken, now: i64) -> Result<(), RunError> {
        if self.state == RunState::Running
            && token.run_id == self.id
            && self
                .claim
                .as_ref()
                .is_some_and(|claim| claim.permits(&token.owner, token.generation, now))
        {
            Ok(())
        } else {
            Err(RunError::StaleClaim)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicI64, Ordering};

    struct ControlledClock(AtomicI64);

    impl ControlledClock {
        fn set(&self, now: i64) {
            self.0.store(now, Ordering::SeqCst);
        }

        fn now(&self) -> i64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    // The lock represents one fake transaction, not a persistence or crash-safety proof.
    struct FakeStore(Mutex<(Run, Vec<&'static str>)>);

    impl FakeStore {
        fn checkpoint(
            &self,
            token: &ClaimToken,
            clock: &ControlledClock,
            result: &'static str,
        ) -> Result<(), RunError> {
            let mut data = self.0.lock().unwrap();
            data.0.advance(token, clock.now(), RunEvent::Checkpoint)?;
            data.1.push(result);
            Ok(())
        }
    }

    #[test]
    fn expired_and_superseded_claims_cannot_checkpoint() {
        let store = FakeStore(Mutex::new((Run::new("one".into(), false), Vec::new())));
        let clock = ControlledClock(AtomicI64::new(10));
        let first = store
            .0
            .lock()
            .unwrap()
            .0
            .claim("worker".into(), clock.now(), 20)
            .unwrap();
        clock.set(19);
        assert_eq!(store.checkpoint(&first, &clock, "first"), Ok(()));
        clock.set(20);
        assert_eq!(
            store.checkpoint(&first, &clock, "expired"),
            Err(RunError::StaleClaim)
        );
        let second = {
            let mut data = store.0.lock().unwrap();
            data.0.reclaim_expired(clock.now()).unwrap();
            data.0.claim("worker".into(), clock.now(), 30).unwrap()
        };
        clock.set(21);
        assert_eq!(
            store.checkpoint(&first, &clock, "superseded"),
            Err(RunError::StaleClaim)
        );
        assert_eq!(store.checkpoint(&second, &clock, "second"), Ok(()));
        assert_eq!(store.0.lock().unwrap().1, ["first", "second"]);
    }

    #[test]
    fn wait_resume_restore_and_renew_keep_fences() {
        let mut run = Run::new("one".into(), true);
        assert_eq!(
            run.claim("w".into(), 0, 10),
            Err(RunError::InvalidTransition)
        );
        run.transition(RunEvent::Release).unwrap();
        let first = run.claim("w".into(), 0, 10).unwrap();
        assert_eq!(run.renew(&first, 9, 1), Ok(10));
        assert_eq!(run.renew(&first, 9, 11), Ok(20));
        assert_eq!(run.reclaim_expired(10), Err(RunError::InvalidTransition));
        run.advance(&first, 10, RunEvent::Wait).unwrap();
        assert_eq!(
            run.advance(&first, 10, RunEvent::Checkpoint),
            Err(RunError::StaleClaim)
        );
        run.transition(RunEvent::Resume).unwrap();
        let second = run.claim("w".into(), 10, 30).unwrap();
        assert_eq!(
            run.advance(&first, 11, RunEvent::Succeed),
            Err(RunError::StaleClaim)
        );
        run.transition(RunEvent::Restore).unwrap();
        assert_eq!(run.state(), RunState::Stopped);
        assert_eq!(
            run.advance(&second, 11, RunEvent::Succeed),
            Err(RunError::StaleClaim)
        );
    }

    #[test]
    fn token_from_another_run_cannot_write() {
        let mut first = Run::new("one".into(), false);
        let mut second = Run::new("two".into(), false);
        let token = first.claim("w".into(), 0, 10).unwrap();
        second.claim("w".into(), 0, 10).unwrap();
        assert_eq!(
            second.advance(&token, 1, RunEvent::Checkpoint),
            Err(RunError::StaleClaim)
        );
    }

    #[test]
    fn simultaneous_claims_have_one_winner() {
        let run = Mutex::new(Run::new("one".into(), false));
        let claims = std::thread::scope(|scope| {
            let first = scope.spawn(|| run.lock().unwrap().claim("first".into(), 0, 10));
            let second = scope.spawn(|| run.lock().unwrap().claim("second".into(), 0, 10));
            [first.join().unwrap(), second.join().unwrap()]
        });
        assert_eq!(claims.iter().filter(|result| result.is_ok()).count(), 1);
    }

    #[test]
    fn exhausted_generation_keeps_run_queued() {
        let mut run = Run::new("one".into(), false);
        run.generation = i64::MAX as u64;
        assert_eq!(
            run.claim("worker".into(), 0, 10),
            Err(RunError::GenerationExhausted)
        );
        assert_eq!(run.state(), RunState::Queued);
        assert!(run.claim.is_none());
    }

    #[test]
    fn wall_clock_conversion_rejects_invalid_times_and_floors_milliseconds() {
        use crate::ports::clock::Wait;
        use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
        struct Fixed(SystemTime);
        impl Clock for Fixed {
            fn now(&self) -> SystemTime {
                self.0
            }
            fn wait_until(&self, _: SystemTime) -> Wait<'_> {
                Box::pin(std::future::pending())
            }
            fn monotonic_now(&self) -> Instant {
                Instant::now()
            }
            fn wait_until_monotonic(&self, _: Instant) -> Wait<'_> {
                Box::pin(std::future::pending())
            }
        }
        assert_eq!(clock_ms(&Fixed(UNIX_EPOCH)), Ok(0));
        assert_eq!(
            clock_ms(&Fixed(UNIX_EPOCH + Duration::from_micros(1999))),
            Ok(1)
        );
        assert_eq!(
            clock_ms(&Fixed(UNIX_EPOCH - Duration::from_nanos(1))),
            Err(RunError::InvalidClock)
        );
        assert_eq!(
            clock_ms(&Fixed(
                UNIX_EPOCH + Duration::from_secs(i64::MAX as u64 / 1000 + 1)
            )),
            Err(RunError::InvalidClock)
        );
    }

    #[test]
    fn control_path_cannot_apply_worker_events_or_reclaim() {
        let mut run = Run::new("one".into(), false);
        assert_eq!(
            run.transition(RunEvent::Claim),
            Err(RunError::InvalidTransition)
        );
        assert_eq!(run.state(), RunState::Queued);
        let token = run.claim("w".into(), 0, 10).unwrap();
        for event in [
            RunEvent::Claim,
            RunEvent::Checkpoint,
            RunEvent::Reclaim,
            RunEvent::Wait,
            RunEvent::Succeed,
            RunEvent::Fail,
            RunEvent::TimeOut,
            RunEvent::OutcomeUnknown,
            RunEvent::Cancel,
            RunEvent::Release,
            RunEvent::Resume,
        ] {
            assert_eq!(
                run.transition(event),
                Err(RunError::InvalidTransition),
                "{event:?}"
            );
            assert_eq!(run.state(), RunState::Running);
        }
        assert_eq!(run.advance(&token, 1, RunEvent::Checkpoint), Ok(()));
        assert_eq!(run.transition(RunEvent::Restore), Ok(()));
    }

    #[test]
    fn worker_path_cannot_apply_control_events() {
        let mut run = Run::new("one".into(), false);
        let token = run.claim("w".into(), 0, 10).unwrap();
        for event in [
            RunEvent::Claim,
            RunEvent::Release,
            RunEvent::Reclaim,
            RunEvent::Resume,
            RunEvent::Restore,
        ] {
            assert_eq!(
                run.advance(&token, 1, event),
                Err(RunError::InvalidTransition),
                "{event:?}"
            );
            assert_eq!(run.state(), RunState::Running);
        }
        assert_eq!(run.advance(&token, 1, RunEvent::Checkpoint), Ok(()));
    }

    #[test]
    fn renew_rejects_expired_superseded_and_foreign_tokens() {
        let mut run = Run::new("one".into(), false);
        let old = run.claim("w".into(), 0, 10).unwrap();
        assert_eq!(run.renew(&old, 10, 20), Err(RunError::StaleClaim));
        run.reclaim_expired(10).unwrap();
        let current = run.claim("w".into(), 10, 20).unwrap();
        assert_eq!(run.renew(&old, 11, 30), Err(RunError::StaleClaim));
        let mut other = Run::new("two".into(), false);
        let foreign = other.claim("w".into(), 10, 20).unwrap();
        assert_eq!(run.renew(&foreign, 11, 30), Err(RunError::StaleClaim));
        let wrong_owner = ClaimToken {
            run_id: "one".into(),
            owner: "other".into(),
            generation: current.generation,
        };
        assert_eq!(run.renew(&wrong_owner, 11, 30), Err(RunError::StaleClaim));
        assert_eq!(run.renew(&current, 11, 30), Ok(41));
    }
}
