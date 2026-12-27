//! Pure execution concepts.

/// Whether a call may be made again when its outcome is in doubt; every attempt needs a permit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EffectClass {
    Read,
    Idempotent,
    NonIdempotent,
}

impl EffectClass {
    /// Whether a call of this class whose outcome is in doubt may simply be made again.
    pub fn may_be_made_again(self) -> bool {
        match self {
            Self::Read | Self::Idempotent => true,
            Self::NonIdempotent => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunState {
    Held,
    Queued,
    Running,
    Waiting,
    Succeeded,
    Failed,
    TimedOut,
    Stopped,
    Cancelled,
}

impl RunState {
    /// Whether a run in this state never leaves it.
    pub fn is_finished(self) -> bool {
        match self {
            Self::Succeeded | Self::Failed | Self::TimedOut | Self::Stopped | Self::Cancelled => {
                true
            }
            Self::Held | Self::Queued | Self::Running | Self::Waiting => false,
        }
    }
}

/// A fence is valid only for the current owner and generation, strictly before expiry.
/// Times are Unix milliseconds; generation changes are persisted atomically by the store.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Claim {
    pub owner: String,
    pub generation: u64,
    pub expires_at: i64,
}
