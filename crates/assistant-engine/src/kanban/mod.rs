//! Task-store value types. Actor authentication is separate from the rule matrix.

use assistant_core::kanban::TaskState;

/// A checked N0 match with decoded incoming fields; its internals cannot be forged.
///
/// ```compile_fail
/// use assistant_engine::kanban::ValidatedMatch;
/// let value = ValidatedMatch { expression: (), waiting_type: (), fields: () };
/// ```
#[derive(Clone, Debug)]
pub struct ValidatedMatch {
    expression: assistant_core::n0::syntax::Expr,
    waiting_type: assistant_core::n0::schema::Type,
    fields: assistant_core::n0::value::Value,
}

impl ValidatedMatch {
    pub fn new(
        expression: assistant_core::n0::syntax::Expr,
        waiting_type: assistant_core::n0::schema::Type,
        fields_type: assistant_core::n0::schema::Type,
        fields: &serde_json::Value,
    ) -> Result<Self, assistant_core::n0::diagnostics::Diagnostic> {
        use assistant_core::n0::{check, value::Value};
        let scope = check::Scope::new(std::collections::BTreeMap::from([
            ("waiting_for".into(), waiting_type.clone()),
            ("fields".into(), fields_type.clone()),
        ]))?;
        check::check_condition(&expression, &scope)?;
        Ok(Self {
            expression,
            waiting_type,
            fields: Value::from_json(fields, &fields_type)?,
        })
    }
    pub(crate) fn parts(
        &self,
    ) -> (
        &assistant_core::n0::syntax::Expr,
        &assistant_core::n0::schema::Type,
        &assistant_core::n0::value::Value,
    ) {
        (&self.expression, &self.waiting_type, &self.fields)
    }
}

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

/// The owner's edit of a task: its new fields, written together with one revision. The caller
/// checked the owner's authority and the transition; the store checks the revision and that the
/// task is still an ordinary one, neither running nor automatically waiting.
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
    /// The persona the running workflow acts for. The store compares it with the task's recorded
    /// creator, so a workflow may close only the task it created for that same persona.
    pub acting_persona: String,
}

/// What a definition's find step looks a task up by: the literal fields it names, each matched
/// exactly. A query that names nothing is refused by the validator, never answered here.
#[derive(Clone, Debug, Default)]
pub struct TaskFind {
    pub state: Option<String>,
    pub assignee: Option<String>,
    pub category: Option<String>,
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
