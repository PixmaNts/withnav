//! The engine as a host sees it: open `engine.db`, then read tasks and cards as the web API's
//! bodies. Nothing here writes, starts an effect or hands out a permit.

use std::path::Path;

use assistant_api::web::{
    CardItem, CardQuery, DEFAULT_LIMIT, Diagnostic, MAX_LIMIT, Page, TaskDetail, TaskItem,
    TaskQuery,
};

use crate::store::{
    Store,
    views::{CardFilter, TaskFilter},
};

const TASK_STATES: &[&str] = &[
    "todo",
    "running",
    "waiting",
    "blocked",
    "done",
    "failure",
    "cancelled",
];
const CARD_STATES: &[&str] = &["pending", "approved", "refused", "expired", "withdrawn"];

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    /// Another process (a running `assistant serve`) holds this engine.db.
    #[error("{0} is in use by another process; stop `assistant serve` on this home first")]
    InUse(String),
    /// Demonstration data goes only into a home marked as a demo home.
    #[error("{0} is not a demo home: its demo marker is missing")]
    NotDemo(String),
    /// The database could not be opened, upgraded or read. The text names the cause, never data.
    #[error("engine store: {0}")]
    Store(String),
    /// A query parameter is not acceptable; one diagnostic per parameter.
    #[error("invalid query")]
    Invalid(Vec<Diagnostic>),
}

impl From<crate::store::StoreError> for EngineError {
    fn from(error: crate::store::StoreError) -> Self {
        match error {
            crate::store::StoreError::InUse(path) => Self::InUse(path.display().to_string()),
            other => Self::Store(other.to_string()),
        }
    }
}

/// An open `engine.db`. Cloning shares the one writer thread. While it lives, no other
/// `Engine` (in this or another process) can open the same file: the second gets
/// [`EngineError::InUse`].
///
/// Every read is a short blocking snapshot: an async caller runs it on a blocking thread.
#[derive(Clone)]
pub struct Engine {
    store: Store,
}

impl Engine {
    /// Open `path`, creating it or upgrading it to the latest schema first (with a backup of the
    /// previous version). A database from a newer engine is refused.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, EngineError> {
        Ok(Self {
            store: Store::open(path)?,
        })
    }

    /// Wait until this handle's writer closed engine.db and released it (when no clone of the
    /// handle remains), so another `open` finds it free at once.
    pub fn close(self) {
        self.store.close();
    }

    /// Tasks, newest first, filtered by equality on state, assignee and category.
    pub fn tasks(&self, query: &TaskQuery) -> Result<Page<TaskItem>, EngineError> {
        let mut errors = Vec::new();
        let state = query.state.clone();
        if let Some(state) = &state
            && !TASK_STATES.contains(&state.as_str())
        {
            errors.push(diagnostic("state", "unknown task state"));
        }
        let assignee = match query.assignee.as_deref() {
            None => None,
            Some("owner") => Some(("owner".to_owned(), None)),
            Some("unassigned") => Some(("unassigned".to_owned(), None)),
            Some(other) => match other.strip_prefix("persona:") {
                Some(id) if !id.is_empty() => Some(("persona".to_owned(), Some(id.to_owned()))),
                _ => {
                    errors.push(diagnostic(
                        "assignee",
                        "expected owner, unassigned or persona:<id>",
                    ));
                    None
                }
            },
        };
        if query.category.as_deref() == Some("") {
            errors.push(diagnostic("category", "empty category"));
        }
        let after = cursor(query.cursor.as_deref(), &mut errors);
        let limit = limit(query.limit, &mut errors);
        if !errors.is_empty() {
            return Err(EngineError::Invalid(errors));
        }
        Ok(self.store.task_page(TaskFilter {
            state,
            assignee,
            category: query.category.clone(),
            after,
            limit,
        })?)
    }

    pub fn task(&self, id: &str) -> Result<Option<TaskDetail>, EngineError> {
        Ok(self.store.task_detail(id.to_owned())?)
    }

    /// Cards, newest first, filtered by state.
    pub fn cards(&self, query: &CardQuery) -> Result<Page<CardItem>, EngineError> {
        let mut errors = Vec::new();
        if let Some(state) = &query.state
            && !CARD_STATES.contains(&state.as_str())
        {
            errors.push(diagnostic("state", "unknown card state"));
        }
        let after = cursor(query.cursor.as_deref(), &mut errors);
        let limit = limit(query.limit, &mut errors);
        if !errors.is_empty() {
            return Err(EngineError::Invalid(errors));
        }
        Ok(self.store.card_page(CardFilter {
            state: query.state.clone(),
            after,
            limit,
        })?)
    }

    pub fn card(&self, id: &str) -> Result<Option<CardItem>, EngineError> {
        Ok(self.store.card_detail(id.to_owned())?)
    }
}

fn diagnostic(path: &str, message: &str) -> Diagnostic {
    Diagnostic {
        code: "invalid_query".into(),
        path: path.into(),
        step_id: None,
        message: message.into(),
    }
}

/// A cursor is the `next_cursor` of an earlier page; clients never build one.
fn cursor(text: Option<&str>, errors: &mut Vec<Diagnostic>) -> Option<i64> {
    let text = text?;
    match text.parse::<i64>() {
        Ok(sequence) if sequence > 0 && text == sequence.to_string() => Some(sequence),
        _ => {
            errors.push(diagnostic("cursor", "not a cursor this server returned"));
            None
        }
    }
}

fn limit(limit: Option<u32>, errors: &mut Vec<Diagnostic>) -> u32 {
    match limit {
        None => DEFAULT_LIMIT,
        Some(limit) if (1..=MAX_LIMIT).contains(&limit) => limit,
        Some(_) => {
            errors.push(diagnostic("limit", "between 1 and 200"));
            DEFAULT_LIMIT
        }
    }
}

#[cfg(test)]
mod tests;
