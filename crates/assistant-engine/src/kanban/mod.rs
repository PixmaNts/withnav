//! Task-store value types. Actor authentication is separate from the rule matrix.

use assistant_core::kanban::TaskState;

/// A narrowly scoped state update; actor authority must be checked by the caller.
#[derive(Clone, Debug)]
pub struct StateUpdate {
    pub task_id: String,
    pub expected_revision: u64,
    pub target: TaskState,
    pub actor: assistant_core::kanban::Actor,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UpdateResult {
    Applied { revision: u64 },
    Missing,
    Stale,
    RevisionExhausted,
    Refused,
}
