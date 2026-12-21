//! Loop position decisions. Durable and nested-loop identity are not wired here.

/// The next zero-based iteration to execute. This value is not itself a durable
/// checkpoint; the caller must commit advancement atomically with completed work.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LoopCheckpoint {
    next_iteration: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LoopDecision {
    Execute(u64),
    Complete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LoopError {
    PositionBeyondBound,
    NoIterationToAdvance,
}

impl LoopCheckpoint {
    pub fn new() -> Self {
        Self { next_iteration: 0 }
    }

    /// Reconstruct a value read from storage. Validation happens at use.
    pub fn from_persisted(next_iteration: u64) -> Self {
        Self { next_iteration }
    }

    pub fn next_iteration(self) -> u64 {
        self.next_iteration
    }

    /// Execute exactly `iteration_count` iterations. The caller must validate
    /// this count against the workflow's maximum; zero means no body execution.
    pub fn decide(self, iteration_count: u64) -> Result<LoopDecision, LoopError> {
        match self.next_iteration.cmp(&iteration_count) {
            std::cmp::Ordering::Less => Ok(LoopDecision::Execute(self.next_iteration)),
            std::cmp::Ordering::Equal => Ok(LoopDecision::Complete),
            std::cmp::Ordering::Greater => Err(LoopError::PositionBeyondBound),
        }
    }

    /// Produce the checkpoint to commit after the current iteration finishes.
    pub fn completed_iteration(self, iteration_count: u64) -> Result<Self, LoopError> {
        match self.decide(iteration_count)? {
            LoopDecision::Execute(_) => Ok(Self {
                next_iteration: self.next_iteration + 1,
            }),
            LoopDecision::Complete => Err(LoopError::NoIterationToAdvance),
        }
    }
}

impl Default for LoopCheckpoint {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loop_checkpoint_round_trip_preserves_next_iteration() {
        let mut persisted = LoopCheckpoint::new().next_iteration();
        for iteration in 0..3 {
            let resumed = LoopCheckpoint::from_persisted(persisted);
            assert_eq!(resumed.decide(3), Ok(LoopDecision::Execute(iteration)));
            persisted = resumed.completed_iteration(3).unwrap().next_iteration();
        }
        let resumed = LoopCheckpoint::from_persisted(persisted);
        assert_eq!(resumed.decide(3), Ok(LoopDecision::Complete));
        assert_eq!(
            resumed.completed_iteration(3),
            Err(LoopError::NoIterationToAdvance)
        );
    }

    #[test]
    fn loop_bound_rejects_out_of_range_checkpoint() {
        assert_eq!(LoopCheckpoint::new().decide(0), Ok(LoopDecision::Complete));
        assert_eq!(
            LoopCheckpoint::from_persisted(4).decide(3),
            Err(LoopError::PositionBeyondBound)
        );
        assert_eq!(
            LoopCheckpoint::from_persisted(u64::MAX - 1)
                .completed_iteration(u64::MAX)
                .unwrap()
                .decide(u64::MAX),
            Ok(LoopDecision::Complete)
        );
    }
}
