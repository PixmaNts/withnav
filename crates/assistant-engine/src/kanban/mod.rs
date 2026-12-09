//! Task-store value types. Actor authentication is separate from the rule matrix.

use assistant_core::kanban::TaskState;

/// Only task-session interruption identity is specified here. Other incident
/// identities require their own domain decisions.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum IncidentIdentity {
    TaskInterruption { task_id: String, generation: u64 },
}

/// The creator must be derived from the authenticated caller, not request data.
#[derive(Clone, Debug)]
pub struct CreateTask {
    pub task: assistant_core::kanban::task::Task,
    pub creator: assistant_core::kanban::Creator,
    pub coordinator: String,
    pub incident: Option<IncidentIdentity>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CreateResult {
    Created,
    Refused,
    DuplicateId,
    DuplicateIncident,
    Invalid,
}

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
