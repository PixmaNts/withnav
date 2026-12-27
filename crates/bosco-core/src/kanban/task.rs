//! Task metadata and revision checks; persistence and caller authentication are separate.

use super::{Assignee, Creator, TaskKind, TaskState};
use crate::execution::Claim;
use serde_json::Value;

/// Creator identity must come from the authenticated engine caller, not task data.
#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub description: String,
    pub kind: TaskKind,
    pub category: String,
    pub state: TaskState,
    pub assignee: Assignee,
    pub creator: Creator,
    pub parent: Option<String>,
    pub required_rights: Vec<String>,
    pub due_at_ms: Option<i64>,
    pub expires_at_ms: Option<i64>,
    pub data: Option<Value>,
    pub source_label: Option<String>,
    pub result: Option<Value>,
    pub evidence: Vec<String>,
    pub waiting_for: Option<Value>,
    pub block_reason: Option<String>,
    pub trigger_reason: Option<String>,
    pub lock: Option<Claim>,
    /// The last issued generation remains after the current lock is released.
    pub last_lock_generation: u64,
    /// Whether this task has ever reached a terminal state, even if reopened.
    pub ever_terminal: bool,
    pub revision: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RevisionError {
    Stale,
    Exhausted,
}

/// Calculate the next revision after comparing against the stored revision.
/// Store must perform this check and the corresponding write atomically.
pub fn next_revision(current: u64, expected: u64) -> Result<u64, RevisionError> {
    if current != expected {
        return Err(RevisionError::Stale);
    }
    current.checked_add(1).ok_or(RevisionError::Exhausted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kanban::{Assignee, Creator, TaskKind, TaskState};

    use crate::kanban::{Actor, may_create, may_transition};

    #[test]
    fn task_transition_actor_matrix() {
        use Actor as A;
        use TaskState as S;
        let states = [
            S::Todo,
            S::Running,
            S::Waiting,
            S::Blocked,
            S::Done,
            S::Failure,
            S::Cancelled,
        ];
        let actors = [
            A::Owner,
            A::Bosco,
            A::AssignedPersona,
            A::Workflow,
            A::Dispatcher,
            A::Recovery,
            A::Creator,
            A::Persona,
            A::System,
            A::SuggestionExpiry,
        ];
        let explicit = [
            (A::Dispatcher, S::Todo, S::Running),
            (A::AssignedPersona, S::Running, S::Done),
            (A::AssignedPersona, S::Running, S::Failure),
            (A::AssignedPersona, S::Running, S::Blocked),
            (A::AssignedPersona, S::Running, S::Waiting),
            (A::Recovery, S::Running, S::Blocked),
            (A::Recovery, S::Running, S::Todo),
            (A::System, S::Running, S::Failure),
            (A::System, S::Blocked, S::Todo),
            (A::Bosco, S::Blocked, S::Todo),
            (A::Bosco, S::Failure, S::Todo),
            (A::Workflow, S::Waiting, S::Done),
            (A::Workflow, S::Waiting, S::Todo),
            (A::Persona, S::Waiting, S::Done),
            (A::Persona, S::Waiting, S::Todo),
            (A::AssignedPersona, S::Waiting, S::Done),
            (A::AssignedPersona, S::Waiting, S::Todo),
            (A::Creator, S::Todo, S::Cancelled),
            (A::Creator, S::Running, S::Cancelled),
            (A::Creator, S::Waiting, S::Cancelled),
            (A::Creator, S::Blocked, S::Cancelled),
            (A::SuggestionExpiry, S::Todo, S::Cancelled),
        ];
        for actor in actors {
            for from in states {
                for to in states {
                    let expected = (actor == A::Owner && from != to && to != S::Running)
                        || explicit.contains(&(actor, from, to));
                    assert_eq!(
                        may_transition(actor, from, to),
                        expected,
                        "{actor:?} {from:?} -> {to:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn revision_compare_and_increment_never_wraps() {
        assert_eq!(next_revision(5, 5), Ok(6));
        assert_eq!(next_revision(5, 4), Err(RevisionError::Stale));
        assert_eq!(
            next_revision(u64::MAX, u64::MAX),
            Err(RevisionError::Exhausted)
        );
    }

    #[test]
    fn creation_authority_covers_all_creator_assignee_kind_state_combinations() {
        use TaskState as S;
        let creators = [
            Creator::Owner,
            Creator::Persona("p".into()),
            Creator::Workflow {
                linked_persona: "p".into(),
            },
            Creator::Watchdog,
            Creator::EffectRecovery,
        ];
        let assignees = [
            Assignee::Owner,
            Assignee::Unassigned,
            Assignee::Persona("p".into()),
            Assignee::Persona("other".into()),
            Assignee::Persona("coord".into()),
        ];
        let kinds = [TaskKind::Task, TaskKind::Suggestion, TaskKind::Incident];
        let states = [
            S::Todo,
            S::Running,
            S::Waiting,
            S::Blocked,
            S::Done,
            S::Failure,
            S::Cancelled,
        ];
        // Indices identify the explicit allowed cells above; every other cell is denied.
        let allowed = [
            (0, 0, TaskKind::Task, S::Todo),
            (0, 1, TaskKind::Task, S::Todo),
            (0, 2, TaskKind::Task, S::Todo),
            (0, 3, TaskKind::Task, S::Todo),
            (0, 4, TaskKind::Task, S::Todo),
            (0, 0, TaskKind::Suggestion, S::Todo),
            (1, 0, TaskKind::Task, S::Todo),
            (1, 2, TaskKind::Task, S::Todo),
            (1, 3, TaskKind::Task, S::Todo),
            (1, 4, TaskKind::Task, S::Todo),
            (1, 0, TaskKind::Suggestion, S::Todo),
            (2, 0, TaskKind::Task, S::Todo),
            (2, 1, TaskKind::Task, S::Todo),
            (2, 2, TaskKind::Task, S::Todo),
            (2, 3, TaskKind::Task, S::Todo),
            (2, 4, TaskKind::Task, S::Todo),
            (2, 0, TaskKind::Suggestion, S::Todo),
            (2, 0, TaskKind::Task, S::Waiting),
            (2, 1, TaskKind::Task, S::Waiting),
            (2, 2, TaskKind::Task, S::Waiting),
            (2, 3, TaskKind::Task, S::Waiting),
            (2, 4, TaskKind::Task, S::Waiting),
            (2, 0, TaskKind::Suggestion, S::Waiting),
            (3, 4, TaskKind::Incident, S::Todo),
            (4, 4, TaskKind::Incident, S::Todo),
        ];
        for (creator_index, creator) in creators.iter().enumerate() {
            for (assignee_index, assignee) in assignees.iter().enumerate() {
                for kind in kinds {
                    for state in states {
                        let expected =
                            allowed.contains(&(creator_index, assignee_index, kind, state));
                        assert_eq!(
                            may_create(creator, assignee, kind, state, "coord"),
                            expected,
                            "{creator:?} {assignee:?} {kind:?} {state:?}"
                        );
                    }
                }
            }
        }
        assert!(may_create(
            &Creator::Workflow {
                linked_persona: "coord".into()
            },
            &Assignee::Persona("coord".into()),
            TaskKind::Task,
            S::Todo,
            "coord"
        ));
    }
}
