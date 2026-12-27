//! Pure task creation and state transition rules.

pub mod task;

/// The most characters of a task's title, description and category, whoever writes the task: a
/// persona through the engine, or a workflow step from an event.
pub const MAX_TITLE: usize = 200;
pub const MAX_DESCRIPTION: usize = 4000;
pub const MAX_CATEGORY: usize = 64;

/// The most predecessor tasks one task may name.
pub const MAX_DEPENDENCIES: usize = 8;

/// Whether `id` is a usable predecessor task id: non-empty, no surrounding whitespace and no
/// control characters.
pub fn valid_dependency_id(id: &str) -> bool {
    !id.is_empty() && id.trim() == id && !id.chars().any(char::is_control)
}

/// Check a predecessor list: at most [`MAX_DEPENDENCIES`] distinct ids. An empty list names no
/// predecessor.
pub fn valid_dependencies(after: &[String]) -> Result<(), &'static str> {
    if after.len() > MAX_DEPENDENCIES {
        return Err("at most 8 predecessors");
    }
    let mut seen = std::collections::BTreeSet::new();
    for id in after {
        if !valid_dependency_id(id) {
            return Err("a predecessor is a task id without surrounding spaces");
        }
        if !seen.insert(id.as_str()) {
            return Err("each predecessor is named once");
        }
    }
    Ok(())
}

/// The most keys a workflow task's `waiting_for` may name, the longest key, and the longest value
/// a pair may hold, in characters.
pub const MAX_WAITING_FOR_KEYS: usize = 8;
pub const MAX_WAITING_FOR_KEY: usize = 40;
pub const MAX_WAITING_FOR_VALUE: usize = 200;

/// Whether `text`, trimmed, is a title, description or category of 1 to `max` characters.
pub fn fits(text: &str, max: usize) -> bool {
    let text = text.trim();
    !text.is_empty() && text.chars().count() <= max
}

/// Whether `name` is a structured wait key: a lowercase letter, then lowercase letters, digits or
/// underscores, at most [`MAX_WAITING_FOR_KEY`] characters.
pub fn valid_waiting_for_key(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        && name.len() <= MAX_WAITING_FOR_KEY
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Assignee {
    Owner,
    Unassigned,
    Persona(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Creator {
    Owner,
    Persona(String),
    Workflow { linked_persona: String },
    Watchdog,
    EffectRecovery,
    WorkflowFailure,
}

impl Creator {
    /// The creator the store records as `creator_kind` and `creator_id`; `None` for a kind this
    /// domain has no creator for, or for a kind that needs an id the row does not carry.
    pub fn from_stored(kind: &str, id: Option<String>) -> Option<Self> {
        Some(match kind {
            "owner" => Self::Owner,
            "persona" => Self::Persona(id?),
            "workflow" => Self::Workflow {
                linked_persona: id?,
            },
            "watchdog" => Self::Watchdog,
            "effect_recovery" => Self::EffectRecovery,
            "workflow_failure" => Self::WorkflowFailure,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaskKind {
    Task,
    Suggestion,
    Incident,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaskState {
    Todo,
    Running,
    Waiting,
    Blocked,
    Done,
    Failure,
    Cancelled,
}

impl TaskState {
    /// The stored and published name of this state: the one text a step, a row and a definition
    /// all agree on.
    pub fn name(self) -> &'static str {
        match self {
            Self::Todo => "todo",
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::Blocked => "blocked",
            Self::Done => "done",
            Self::Failure => "failure",
            Self::Cancelled => "cancelled",
        }
    }

    /// The state `name` designates, or `None` for text the domain has no state for. A workflow
    /// step names its target this way, so unknown text fails the step instead of guessing.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "todo" => Self::Todo,
            "running" => Self::Running,
            "waiting" => Self::Waiting,
            "blocked" => Self::Blocked,
            "done" => Self::Done,
            "failure" => Self::Failure,
            "cancelled" => Self::Cancelled,
            _ => return None,
        })
    }
}

pub fn may_create(
    creator: &Creator,
    assignee: &Assignee,
    kind: TaskKind,
    initial: TaskState,
    coordinator: &str,
) -> bool {
    if kind == TaskKind::Suggestion && *assignee != Assignee::Owner {
        return false;
    }
    if kind == TaskKind::Incident
        && !matches!(
            creator,
            Creator::Watchdog | Creator::EffectRecovery | Creator::WorkflowFailure
        )
    {
        return false;
    }
    match creator {
        Creator::Owner => initial == TaskState::Todo,
        Creator::Persona(_) => initial == TaskState::Todo && *assignee != Assignee::Unassigned,
        Creator::Workflow { .. } => {
            matches!(initial, TaskState::Todo | TaskState::Waiting)
                && match assignee {
                    Assignee::Owner | Assignee::Unassigned => true,
                    // The host's proposal check restricts the literal to a persona this home
                    // serves; the domain only refuses an empty persona id.
                    Assignee::Persona(id) => !id.is_empty(),
                }
        }
        Creator::Watchdog | Creator::EffectRecovery | Creator::WorkflowFailure => {
            initial == TaskState::Todo
                && kind == TaskKind::Incident
                && matches!(assignee, Assignee::Persona(id) if id == coordinator)
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Actor {
    Owner,
    Coordinator,
    AssignedPersona,
    Workflow,
    Dispatcher,
    Recovery,
    Creator,
    Persona,
    System,
    SuggestionExpiry,
}

/// The caller verifies persona or workflow receipt matches the waiting keys, and that
/// `SuggestionExpiry` acts only on an expired suggestion.
/// Storage must check the revision and atomically invalidate the lock when another actor
/// moves a running task, preventing the old session from writing or starting an effect.
pub fn may_transition(actor: Actor, from: TaskState, to: TaskState) -> bool {
    use Actor as A;
    use TaskState as S;
    if from == to {
        return false;
    }
    if actor == A::Owner && to != S::Running {
        return true;
    }
    match (from, to) {
        (S::Todo, S::Running) => actor == A::Dispatcher,
        (S::Running, S::Blocked) => matches!(actor, A::AssignedPersona | A::Recovery),
        (S::Running, S::Failure) => matches!(actor, A::AssignedPersona | A::System),
        (S::Running, S::Done | S::Waiting) => actor == A::AssignedPersona,
        (S::Waiting, S::Done | S::Todo) => {
            matches!(actor, A::Workflow | A::Persona | A::AssignedPersona)
        }
        (S::Blocked, S::Todo) => matches!(actor, A::System | A::Coordinator),
        (S::Failure, S::Todo) => actor == A::Coordinator,
        (S::Running, S::Todo) => actor == A::Recovery,
        (S::Todo, S::Cancelled) if actor == A::SuggestionExpiry => true,
        (S::Todo | S::Running | S::Waiting | S::Blocked, S::Cancelled) => actor == A::Creator,
        _ => false,
    }
}

/// Whether `actor` may claim a task in `from` to run it under a lock: a `todo` task by the
/// normal dispatcher start, or a `failure` task directly by the owner's confirmed relaunch.
/// The failed task never passes through `todo`, where the automatic dispatcher could claim it
/// before confirmation or after a cancel (observed 2026-12-20). Every other state stays out
/// of reach of a claim.
pub fn may_claim(actor: Actor, from: TaskState) -> bool {
    match from {
        TaskState::Todo => may_transition(actor, TaskState::Todo, TaskState::Running),
        TaskState::Failure => actor == Actor::Dispatcher,
        _ => false,
    }
}

/// [`may_transition`], widened by the one move a workflow needs to close a task it opened itself:
/// *todo* to *done*, and only when the task's creator is that same workflow acting for the
/// persona it recorded at creation. A task the owner, a persona or another workflow created stays
/// out of reach, and every other actor keeps [`may_transition`]'s answer. `acting_persona` is the
/// persona the workflow is running for; `None` when the caller has none to compare.
pub fn may_transition_as(
    actor: Actor,
    from: TaskState,
    to: TaskState,
    creator: &Creator,
    acting_persona: Option<&str>,
) -> bool {
    if may_transition(actor, from, to) {
        return true;
    }
    actor == Actor::Workflow
        && from == TaskState::Todo
        && to == TaskState::Done
        && matches!(
            (creator, acting_persona),
            (Creator::Workflow { linked_persona }, Some(persona)) if linked_persona == persona
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creation_restricts_workflows_and_incidents() {
        let wf = Creator::Workflow {
            linked_persona: "budget".into(),
        };
        assert!(may_create(
            &wf,
            &Assignee::Persona("budget".into()),
            TaskKind::Task,
            TaskState::Waiting,
            "coord"
        ));
        assert!(may_create(
            &wf,
            &Assignee::Persona("other".into()),
            TaskKind::Task,
            TaskState::Todo,
            "coord"
        ));
        assert!(!may_create(
            &wf,
            &Assignee::Persona(String::new()),
            TaskKind::Task,
            TaskState::Todo,
            "coord"
        ));
        assert!(may_create(
            &Creator::Watchdog,
            &Assignee::Persona("coord".into()),
            TaskKind::Incident,
            TaskState::Todo,
            "coord"
        ));
        assert!(!may_create(
            &Creator::Watchdog,
            &Assignee::Owner,
            TaskKind::Incident,
            TaskState::Todo,
            "coord"
        ));
        assert!(!may_create(
            &Creator::Owner,
            &Assignee::Unassigned,
            TaskKind::Suggestion,
            TaskState::Todo,
            "coord"
        ));
    }

    #[test]
    fn task_transition_actor_matrix() {
        for actor in [
            Actor::Owner,
            Actor::Coordinator,
            Actor::AssignedPersona,
            Actor::Workflow,
            Actor::Recovery,
            Actor::Creator,
            Actor::Persona,
            Actor::System,
            Actor::SuggestionExpiry,
        ] {
            assert!(!may_transition(actor, TaskState::Todo, TaskState::Running));
            assert!(!may_claim(actor, TaskState::Todo));
            assert!(!may_claim(actor, TaskState::Failure));
        }
        assert!(may_transition(
            Actor::Dispatcher,
            TaskState::Todo,
            TaskState::Running
        ));
        assert!(may_claim(Actor::Dispatcher, TaskState::Todo));
        assert!(may_claim(Actor::Dispatcher, TaskState::Failure));
        for state in [
            TaskState::Running,
            TaskState::Waiting,
            TaskState::Blocked,
            TaskState::Done,
            TaskState::Cancelled,
        ] {
            assert!(!may_claim(Actor::Dispatcher, state), "{state:?}");
        }
        assert!(!may_transition(
            Actor::Workflow,
            TaskState::Failure,
            TaskState::Todo
        ));
        assert!(may_transition(
            Actor::Owner,
            TaskState::Failure,
            TaskState::Todo
        ));
        assert!(may_transition(
            Actor::Owner,
            TaskState::Done,
            TaskState::Todo
        ));
        assert!(may_transition(
            Actor::Coordinator,
            TaskState::Blocked,
            TaskState::Todo
        ));
        assert!(!may_transition(
            Actor::Creator,
            TaskState::Done,
            TaskState::Cancelled
        ));
        assert!(may_transition(
            Actor::SuggestionExpiry,
            TaskState::Todo,
            TaskState::Cancelled
        ));
        assert!(!may_create(
            &Creator::Persona("p".into()),
            &Assignee::Unassigned,
            TaskKind::Task,
            TaskState::Todo,
            "coord"
        ));
        assert!(!may_create(
            &Creator::Owner,
            &Assignee::Owner,
            TaskKind::Incident,
            TaskState::Todo,
            "coord"
        ));
    }

    #[test]
    fn workflow_closes_only_the_todo_task_it_created_for_its_persona() {
        let own = Creator::Workflow {
            linked_persona: "budget".into(),
        };
        let other = Creator::Workflow {
            linked_persona: "ops".into(),
        };
        // The plain matrix keeps `todo -> done` closed to a workflow; only the creator-aware
        // form opens it, and only for the workflow that created the task for the persona it
        // still runs for.
        assert!(!may_transition(
            Actor::Workflow,
            TaskState::Todo,
            TaskState::Done
        ));
        assert!(may_transition_as(
            Actor::Workflow,
            TaskState::Todo,
            TaskState::Done,
            &own,
            Some("budget")
        ));
        // Another workflow, the owner, or a persona created this task: no move.
        assert!(!may_transition_as(
            Actor::Workflow,
            TaskState::Todo,
            TaskState::Done,
            &other,
            Some("budget")
        ));
        assert!(!may_transition_as(
            Actor::Workflow,
            TaskState::Todo,
            TaskState::Done,
            &Creator::Owner,
            Some("budget")
        ));
        assert!(!may_transition_as(
            Actor::Workflow,
            TaskState::Todo,
            TaskState::Done,
            &Creator::Persona("budget".into()),
            Some("budget")
        ));
        // No acting persona to compare, or a persona other than the creator's: no move.
        assert!(!may_transition_as(
            Actor::Workflow,
            TaskState::Todo,
            TaskState::Done,
            &own,
            None
        ));
        assert!(!may_transition_as(
            Actor::Workflow,
            TaskState::Todo,
            TaskState::Done,
            &own,
            Some("ops")
        ));
        // The widening is one pair in one direction: a workflow gains no other move.
        assert!(!may_transition_as(
            Actor::Workflow,
            TaskState::Done,
            TaskState::Todo,
            &own,
            Some("budget")
        ));
        assert!(!may_transition_as(
            Actor::Workflow,
            TaskState::Blocked,
            TaskState::Todo,
            &own,
            Some("budget")
        ));
        // `waiting -> done` is unchanged for a workflow, whether or not it created the task.
        assert!(may_transition_as(
            Actor::Workflow,
            TaskState::Waiting,
            TaskState::Done,
            &Creator::Owner,
            Some("budget")
        ));
        // No other actor gains the close: the widening is keyed on the workflow actor.
        for actor in [
            Actor::Owner,
            Actor::Coordinator,
            Actor::AssignedPersona,
            Actor::Dispatcher,
            Actor::Recovery,
            Actor::Creator,
            Actor::Persona,
            Actor::System,
            Actor::SuggestionExpiry,
        ] {
            assert_eq!(
                may_transition_as(
                    actor,
                    TaskState::Todo,
                    TaskState::Done,
                    &own,
                    Some("budget")
                ),
                may_transition(actor, TaskState::Todo, TaskState::Done),
                "{actor:?} must not gain the todo-to-done close"
            );
        }
    }
}
