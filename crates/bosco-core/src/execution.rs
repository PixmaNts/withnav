//! Pure execution concepts.

use std::time::Duration;

/// What a call does outside Bosco, noted before it leaves.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EffectClass {
    /// It changes nothing.
    Read,
    /// An app's write, which the app keeps once under the name of its effect.
    Idempotent,
    /// Anything else: it may act each time it is received.
    NonIdempotent,
}

/// What kept the answer of a call that left from reaching Bosco.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cut {
    /// The network fell, or nothing answered in time.
    Silence,
    /// Bosco stopped before the answer was recorded.
    Stop,
}

/// The most times a read leaves for one answer, the first included.
const MAX_READS: u32 = 3;

/// How long Bosco waits before a silent call leaves again: the connection to an MCP server that
/// fell is made again after one second.
pub const PAUSE_BEFORE_AGAIN: Duration = Duration::from_secs(2);

impl EffectClass {
    /// The class of a call to an outside tool, from what the tool says of itself.
    pub fn of_tool(only_reads: bool) -> Self {
        if only_reads {
            Self::Read
        } else {
            Self::NonIdempotent
        }
    }

    /// Whether a call that left `sent` times without an answer may leave again by itself: the one
    /// place this is decided, for a workflow's step, a persona's step, a task and a conversation.
    /// One that may have acted never does; a read does, [`MAX_READS`] times in all.
    pub fn may_leave_again(self, cut: Cut, sent: u32) -> bool {
        match (self, cut) {
            (Self::Read, _) => sent < MAX_READS,
            (Self::Idempotent, Cut::Stop) => true,
            // The app runs here: one that does not answer has failed.
            (Self::Idempotent, Cut::Silence) | (Self::NonIdempotent, _) => false,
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
