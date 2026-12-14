//! Pure task creation and state transition rules.

pub mod task;

/// The most characters of a task's title, description and category, whoever writes the task: a
/// persona through the engine, or a workflow step from an event.
pub const MAX_TITLE: usize = 200;
pub const MAX_DESCRIPTION: usize = 4000;
pub const MAX_CATEGORY: usize = 64;

/// Whether `text`, trimmed, is a title, description or category of 1 to `max` characters.
pub fn fits(text: &str, max: usize) -> bool {
    let text = text.trim();
    !text.is_empty() && text.chars().count() <= max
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
        Creator::Workflow { linked_persona } => {
            matches!(initial, TaskState::Todo | TaskState::Waiting)
                && match assignee {
                    Assignee::Owner | Assignee::Unassigned => true,
                    Assignee::Persona(id) => id == linked_persona,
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
        assert!(!may_create(
            &wf,
            &Assignee::Persona("other".into()),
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
        }
        assert!(may_transition(
            Actor::Dispatcher,
            TaskState::Todo,
            TaskState::Running
        ));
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
}
