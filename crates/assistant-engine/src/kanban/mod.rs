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
    /// The creating workflow or the engine asked for the task's result to be sent to the owner
    /// on Telegram when the task ends done.
    pub result_request: bool,
    /// The tasks the created task waits for, each named by id.
    pub after: Vec<String>,
}

/// Why a predecessor list was refused inside the store transaction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DependencyRefusal {
    /// A named predecessor does not exist.
    Missing,
    /// The task names itself as a predecessor.
    SelfReference,
    /// The named predecessors would make the task wait on itself through a cycle.
    Cycle,
}

impl DependencyRefusal {
    pub fn message(self) -> &'static str {
        match self {
            Self::Missing => "a predecessor task does not exist",
            Self::SelfReference => "a task cannot wait for itself",
            Self::Cycle => "predecessors would form a cycle",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CreateResult {
    Created,
    Refused,
    DuplicateId,
    DuplicateIncident,
    Invalid,
    /// A predecessor was missing, the task itself, or closed a cycle.
    Dependency(DependencyRefusal),
}

/// The owner's edit of a task: its new fields, written together with one revision. The caller
/// checked the owner's authority and the transition; the store checks the revision and that the
/// task is still an ordinary one and not running. A workflow's structured wait accepts only a
/// move to done, cancelled or todo with its other fields unchanged; a manual wait is edited as
/// before.
#[derive(Clone, Debug)]
pub struct TaskFields {
    pub id: String,
    pub expected_revision: u64,
    pub title: String,
    pub description: String,
    pub category: String,
    pub due_at_ms: Option<i64>,
    pub assignee: assistant_core::kanban::Assignee,
    pub state: TaskState,
    pub owner_wait_reason: Option<String>,
    /// The predecessors to set, replacing the stored list; `None` leaves them unchanged.
    pub after: Option<Vec<String>>,
}

/// The store's answer to one owner edit: an ordinary update outcome, or a predecessor list the
/// transaction refused before writing anything.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EditTaskOutcome {
    Updated(UpdateResult),
    Dependency(DependencyRefusal),
}

/// The owner can record a brief single-line reason for a manual wait.
pub(crate) const MAX_OWNER_WAIT_REASON: usize = 200;

pub(crate) fn valid_owner_wait_reason(reason: &str) -> bool {
    !reason.is_empty()
        && reason == reason.trim()
        && reason.chars().count() <= MAX_OWNER_WAIT_REASON
        && !reason.chars().any(char::is_control)
}

pub(crate) fn owner_wait_reason(value: &serde_json::Value) -> Option<&str> {
    let marker = value.as_object()?;
    if marker.len() != 2 || marker.get("kind")?.as_str()? != "owner" {
        return None;
    }
    marker
        .get("reason")?
        .as_str()
        .filter(|reason| valid_owner_wait_reason(reason))
}

/// A narrowly scoped state update; actor authority must be checked by the caller.
#[derive(Clone, Debug)]
pub struct StateUpdate {
    pub task_id: String,
    pub expected_revision: u64,
    pub target: TaskState,
    pub actor: assistant_core::kanban::Actor,
}

/// A workflow step's update of one task. Its `expected_revision` is `Some` only when the
/// definition quotes the revision it computed the update from; the store then refuses a task that
/// moved since, and reads the stored revision inside the same transaction otherwise.
#[derive(Clone, Debug)]
pub struct TaskStepUpdate {
    pub task_id: String,
    pub target: TaskState,
    pub expected_revision: Option<u64>,
    /// A short result to record on the task, or nothing to leave the stored one alone.
    pub result: Option<String>,
    /// Whether that result was computed from outside the workflow: the task is then marked as
    /// holding outside text, so nobody reads it as the owner's or the workflow's own words.
    pub external_text: bool,
    /// The persona the running workflow acts for. The store compares it with the task's recorded
    /// creator, so a workflow may close only the task it created for that same persona.
    pub acting_persona: String,
}

/// What a definition's find step looks a task up by: the literal fields it names and the waiting
/// pairs it matches, each matched exactly. A query that names nothing is refused by the validator,
/// never answered here.
#[derive(Clone, Debug, Default)]
pub struct TaskFind {
    pub state: Option<String>,
    pub assignee: Option<String>,
    pub category: Option<String>,
    /// Named waiting pairs; when non-empty, only waiting tasks whose index holds every named pair
    /// are selected.
    pub waiting_for: Vec<(String, String)>,
}

/// Why a workflow step's task update wrote nothing. Each has a name the run log carries, so an
/// operator can tell a lost race from a rule the definition broke.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaskUpdateRefusal {
    /// No task has that id.
    NotFound,
    /// The task moved since the definition quoted its revision.
    RevisionChanged,
    /// The revision cannot be bumped again.
    RevisionExhausted,
    /// The domain's transition rules do not allow this actor to move that task there.
    TransitionRefused,
}

impl TaskUpdateRefusal {
    pub fn code(self) -> &'static str {
        match self {
            Self::NotFound => "task_not_found",
            Self::RevisionChanged => "task_revision_changed",
            Self::RevisionExhausted => "task_revision_exhausted",
            Self::TransitionRefused => "task_transition_refused",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UpdateResult {
    Applied { revision: u64 },
    Missing,
    Stale,
    RevisionExhausted,
    Refused,
}
