//! Task-store value types: what a creator, the owner or a workflow step asks, and what the store
//! answers.

use bosco_core::api::web::TaskItem;
use bosco_core::kanban::{Assignee, Creator, TaskState};
use serde_json::{Map, Value};

/// A new task: what its creator sets. The creator is derived from the authenticated caller, never
/// from request data. Everything else of the row starts empty.
#[derive(Clone, Debug)]
pub struct CreateTask {
    pub id: String,
    pub title: String,
    pub description: String,
    pub category: String,
    pub assignee: Assignee,
    pub creator: Creator,
    pub due_at_ms: Option<i64>,
    pub data: Option<Value>,
    pub source_label: Option<String>,
    /// A task given pairs is created `waiting` for them, `todo` otherwise.
    pub waiting_for: Option<Map<String, Value>>,
    /// The tasks the created task waits for, each named by id.
    pub after: Vec<String>,
    /// The title and description come from outside text (an event), whoever created the task.
    pub external_text: bool,
    /// The task's workflow asked for an automatic start.
    pub auto_start: bool,
    /// The task's creation asked for its result to be sent to the owner on Telegram.
    pub result_request: bool,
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

/// What the owner asks of one task, each field already checked on its own.
#[derive(Clone, Debug)]
pub enum OwnerChange {
    /// Mark done a task or an incident that is to do or blocked, or a task waiting.
    Finish,
    /// Set these fields.
    Edit(TaskFields),
}

impl OwnerChange {
    /// The fields this change writes on `task`, or why the owner may not make it now.
    pub(crate) fn fields_for(self, task: &TaskItem) -> Result<TaskFields, String> {
        match self {
            Self::Finish => {
                if !is_waiting_on_owner(task) && !matches!(task.state.as_str(), "todo" | "blocked")
                {
                    return Err("the task cannot be finished".into());
                }
                Ok(TaskFields {
                    state: Some(TaskState::Done),
                    ..TaskFields::default()
                })
            }
            Self::Edit(fields) => match refused_edit(task, &fields) {
                Some(why) => Err(why),
                None => Ok(fields),
            },
        }
    }
}

/// Whether the task waits on the owner's say: his own manual wait, or a workflow's wait he may
/// end himself.
fn is_waiting_on_owner(task: &TaskItem) -> bool {
    task.wait_reason.is_some()
        || task
            .waiting_pairs
            .as_ref()
            .is_some_and(|pairs| !pairs.is_empty())
}

/// Why the owner may not make this edit of `task` now.
fn refused_edit(task: &TaskItem, fields: &TaskFields) -> Option<String> {
    if task.kind != "task" {
        return Some("only an ordinary task is edited here, not an incident".into());
    }
    let waiting = task.state == "waiting";
    if task.state == "running" || (waiting && !is_waiting_on_owner(task)) {
        return Some(BUSY.into());
    }
    // A workflow's wait only moves to done, cancelled or todo, its other fields untouched.
    if waiting && task.wait_reason.is_none() {
        let only_state = fields.title.is_none()
            && fields.description.is_none()
            && fields.category.is_none()
            && fields.due_at_ms.is_none()
            && fields.assignee.is_none()
            && fields.after.is_none();
        let leaves = matches!(
            fields.state,
            Some(TaskState::Done | TaskState::Cancelled | TaskState::Todo)
        );
        if !only_state || !leaves {
            return Some(BUSY.into());
        }
    }
    let target = fields
        .state
        .filter(|target| target.name() != task.state)
        .filter(|target| matches!(target, TaskState::Todo | TaskState::Waiting))?;
    if task.agent.is_some() {
        return Some(ASK_AGAIN.into());
    }
    // To do, automatic tasks would start a failed or stopped persona task again without a word.
    let to_persona = match &fields.assignee {
        Some(assignee) => matches!(assignee, Assignee::Persona(_)),
        None => task.assignee.kind == "persona",
    };
    if target == TaskState::Todo && task.relaunches() && to_persona {
        return Some(RELAUNCH_NOT_REOPEN.into());
    }
    if target == TaskState::Waiting && task.state != "todo" {
        return Some(format!(
            "a task cannot go from {} to {}",
            task.state,
            target.name()
        ));
    }
    None
}

/// The fields the owner sets on an ordinary task; each one absent is kept.
#[derive(Clone, Debug, Default)]
pub struct TaskFields {
    pub title: Option<String>,
    pub description: Option<String>,
    pub category: Option<String>,
    /// `Some(None)` removes the due date.
    pub due_at_ms: Option<Option<i64>>,
    pub assignee: Option<Assignee>,
    pub state: Option<TaskState>,
    /// The reason of a manual wait, only with `state` waiting.
    pub wait_reason: Option<String>,
    /// The predecessors to set, replacing the stored list.
    pub after: Option<Vec<String>>,
}

/// The store's answer to an [`OwnerChange`]; anything but `Applied` wrote nothing.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OwnerOutcome {
    Applied,
    Missing,
    /// The task is no longer at the revision the owner saw.
    Changed,
    /// Not a change the owner may make now.
    Refused(String),
    Dependency(DependencyRefusal),
}

/// What the owner reads when a persona task that [`TaskItem::relaunches`] is put back to todo
/// instead: it may already have called an outside tool.
const RELAUNCH_NOT_REOPEN: &str = "une tâche d’un persona échouée, ou arrêtée alors qu’elle a peut-être déjà envoyé quelque chose, se relance, elle ne redevient pas « à faire » : utilisez « Relancer ».";
const BUSY: &str = "a running or waiting task belongs to its session or to the event it waits on";

/// What the owner reads when he tries to start again work given to an outside agent.
pub const ASK_AGAIN: &str =
    "Bosco ne relance jamais un travail confié à un agent : redemandez-le dans la conversation.";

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

/// A workflow step's update of one task. The definition quotes the revision it computed the update
/// from, and the store refuses a task that moved since.
#[derive(Clone, Debug)]
pub struct TaskStepUpdate {
    pub task_id: String,
    pub target: TaskState,
    pub expected_revision: u64,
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
    /// The domain's transition rules do not allow a workflow to move that task there.
    TransitionRefused,
}

impl TaskUpdateRefusal {
    pub fn code(self) -> &'static str {
        match self {
            Self::NotFound => "task_not_found",
            Self::RevisionChanged => "task_revision_changed",
            Self::TransitionRefused => "task_transition_refused",
        }
    }
}
