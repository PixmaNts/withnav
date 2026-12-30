//! Pure rules of a task: who holds it, its states and the limits of its text.

/// The most characters of a task's title, description and category, whoever writes the task: a
/// persona through the engine, or a workflow step from an event.
pub const MAX_TITLE: usize = 200;
pub const MAX_DESCRIPTION: usize = 4000;
pub const MAX_CATEGORY: usize = 64;

/// The most predecessor tasks one task may name.
pub const MAX_DEPENDENCIES: usize = 8;

/// Whether `id` is a usable predecessor task id: non-empty, no surrounding whitespace and no
/// control characters.
pub(crate) fn valid_dependency_id(id: &str) -> bool {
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
pub(crate) const MAX_WAITING_FOR_KEY: usize = 40;
pub const MAX_WAITING_FOR_VALUE: usize = 200;

/// Whether `text`, trimmed, is a title, description or category of 1 to `max` characters.
pub fn fits(text: &str, max: usize) -> bool {
    let text = text.trim();
    !text.is_empty() && text.chars().count() <= max
}

/// Whether `name` is a structured wait key: a lowercase letter, then lowercase letters, digits or
/// underscores, at most [`MAX_WAITING_FOR_KEY`] characters.
pub(crate) fn valid_waiting_for_key(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        && name.len() <= MAX_WAITING_FOR_KEY
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Assignee {
    Owner,
    Persona(String),
}

/// Who creates a task. Incidents are opened by the engine itself, without one of these.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Creator {
    Owner,
    Persona(String),
    Workflow { linked_persona: String },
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

/// The moves a workflow step may make: it ends or reopens a wait, and it may close a task to do
/// only when that same workflow created it for the persona it now acts for (`own`).
pub fn workflow_may_move(from: TaskState, to: TaskState, own: bool) -> bool {
    use TaskState as S;
    matches!((from, to), (S::Waiting, S::Done | S::Todo))
        || (own && (from, to) == (S::Todo, S::Done))
}

#[cfg(test)]
mod tests {
    use super::{TaskState as S, workflow_may_move};

    #[test]
    fn a_workflow_ends_a_wait_and_closes_only_the_task_it_created() {
        let states = [
            S::Todo,
            S::Running,
            S::Waiting,
            S::Blocked,
            S::Done,
            S::Failure,
            S::Cancelled,
        ];
        for own in [false, true] {
            for from in states {
                for to in states {
                    let expected = [(S::Waiting, S::Done), (S::Waiting, S::Todo)]
                        .contains(&(from, to))
                        || (own && (from, to) == (S::Todo, S::Done));
                    assert_eq!(
                        workflow_may_move(from, to, own),
                        expected,
                        "own={own} {from:?} -> {to:?}"
                    );
                }
            }
        }
    }
}
