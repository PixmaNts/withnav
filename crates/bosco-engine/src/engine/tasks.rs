//! Tasks a persona or the owner asks the engine to create, and the owner's edits. The engine
//! picks the id, the kind and the first state; the host names the creator from the caller it
//! authenticated, never from the request.

use crate::ids::fresh_id;
use bosco_core::time::instant;
use std::time::SystemTime;

use bosco_core::api::web::{Diagnostic, Page, TaskDetail, TaskItem, TaskQuery};
use bosco_core::kanban::{Assignee, Creator, TaskState};
use bosco_core::time::zone::{self, Resolved, Zone};
use time::format_description::well_known::Rfc3339;
use time::{Date, Month, OffsetDateTime, Time};

use super::query::{cursor, diagnostic, limit};
use super::{Engine, EngineError};
pub use crate::kanban::ASK_AGAIN;
use crate::kanban::{
    CreateTask, DependencyRefusal, MAX_OWNER_WAIT_REASON, OwnerChange, OwnerOutcome, TaskFields,
    valid_owner_wait_reason,
};
use crate::store::views::TaskFilter;

use bosco_core::kanban::fits;
pub(crate) use bosco_core::kanban::{MAX_CATEGORY, MAX_DESCRIPTION, MAX_TITLE};

/// What a persona may set on a task it creates.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewTask {
    pub title: String,
    pub description: String,
    pub category: String,
    /// An RFC 3339 instant, or a local date `YYYY-MM-DD` in the owner's zone, read as that
    /// day's 23:59: a task due on a day is due by its end.
    pub due_at: Option<String>,
    /// `owner` or `persona:<id>`. A task nobody is assigned to is never created this way.
    pub assignee: String,
    /// The owner asked for this task's result to be sent on Telegram when it ends done.
    pub result_request: bool,
}

const TASK_STATES: &[&str] = &[
    "todo",
    "running",
    "waiting",
    "blocked",
    "done",
    "failure",
    "cancelled",
];

impl Engine {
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
            Some(other) => match other.strip_prefix("persona:") {
                Some(id) if !id.is_empty() => Some(("persona".to_owned(), Some(id.to_owned()))),
                _ => {
                    errors.push(diagnostic("assignee", "expected owner or persona:<id>"));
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

    /// Refuses an empty creating persona with the diagnostic every creation path gives.
    pub(super) fn check_creator(creator: &str) -> Result<(), EngineError> {
        if creator.is_empty() {
            return Err(EngineError::Invalid(vec![invalid(
                "creator",
                "the creating persona is unknown",
            )]));
        }
        Ok(())
    }

    /// Create `task` as persona `creator`, in state `todo`, and return it as the API shows it.
    /// The caller authenticated `creator`; nothing in `task` can change who created it. `after`
    /// names the predecessor tasks the new task waits for: each must exist, none may be the new
    /// task itself, and together they may not form a cycle, checked inside the write transaction
    /// that inserts the task.
    ///
    /// # Errors
    /// [`EngineError::Invalid`] with one diagnostic per refused field, nothing written.
    pub async fn create_task_after(
        &self,
        creator: &str,
        task: NewTask,
        after: Vec<String>,
        now: SystemTime,
    ) -> Result<TaskDetail, EngineError> {
        Self::check_creator(creator)?;
        self.create(Creator::Persona(creator.to_owned()), task, after, now)
            .await
    }

    /// Whether `task` waiting for `after` would be created; nothing is written.
    ///
    /// # Errors
    /// [`EngineError::Invalid`] with one diagnostic per refused field.
    pub fn check_new_task(
        &self,
        task: &NewTask,
        after: &[String],
        now: SystemTime,
    ) -> Result<(), EngineError> {
        self.checked_new_task(Creator::Owner, task.clone(), after.to_vec(), now)?;
        for id in after {
            if self.task(id)?.is_none() {
                return Err(EngineError::Invalid(vec![invalid(
                    "after",
                    DependencyRefusal::Missing.message(),
                )]));
            }
        }
        Ok(())
    }

    /// Create `task` as the owner, in state `todo`, waiting for the tasks `after` names. The
    /// caller authenticated the owner.
    ///
    /// # Errors
    /// [`EngineError::Invalid`] with one diagnostic per refused field, nothing written.
    pub async fn create_owner_task_after(
        &self,
        task: NewTask,
        after: Vec<String>,
        now: SystemTime,
    ) -> Result<TaskDetail, EngineError> {
        self.create(Creator::Owner, task, after, now).await
    }

    /// `assignee` as the engine stores it: `owner`, or `persona:<id>` of a persona the host
    /// runs when it named them ([`Engine::set_personas`]).
    fn assignee(&self, assignee: &str) -> Result<Assignee, Diagnostic> {
        match assignee {
            "owner" => Ok(Assignee::Owner),
            other => match other.strip_prefix("persona:") {
                Some(id) if !id.is_empty() => {
                    let known = self.personas();
                    if !known.is_empty() && !known.iter().any(|p| p == id) {
                        return Err(invalid(
                            "assignee",
                            &format!("no persona {id}; expected one of {}", known.join(", ")),
                        ));
                    }
                    Ok(Assignee::Persona(id.to_owned()))
                }
                _ => Err(invalid("assignee", "expected owner or persona:<id>")),
            },
        }
    }

    async fn create(
        &self,
        creator: Creator,
        task: NewTask,
        after: Vec<String>,
        now: SystemTime,
    ) -> Result<TaskDetail, EngineError> {
        let create = self.checked_new_task(creator, task, after, now)?;
        let id = create.id.clone();
        if let Err(refusal) = self.store.create_task(create).await? {
            return Err(refused_dependency(refusal));
        }
        self.notify_board_changed();
        self.task(&id)?
            .ok_or_else(|| EngineError::Store("a created task could not be read back".into()))
    }

    /// The task `creator` asks for, under a fresh id, once every field passed; nothing is written.
    pub(super) fn checked_new_task(
        &self,
        creator: Creator,
        task: NewTask,
        after: Vec<String>,
        now: SystemTime,
    ) -> Result<CreateTask, EngineError> {
        let fields = self
            .checked_fields(
                &TaskEdit {
                    title: Some(task.title),
                    description: Some(task.description),
                    category: Some(task.category),
                    due_at: task.due_at.map(Some),
                    assignee: Some(task.assignee),
                    after: Some(after),
                    ..TaskEdit::default()
                },
                now,
            )
            .map_err(EngineError::Invalid)?;
        let Some(assignee) = fields.assignee else {
            return Err(EngineError::Store("a checked task has no assignee".into()));
        };
        Ok(CreateTask {
            id: task_id(now),
            title: fields.title.unwrap_or_default(),
            description: fields.description.unwrap_or_default(),
            category: fields.category.unwrap_or_default(),
            assignee,
            creator,
            due_at_ms: fields.due_at_ms.flatten(),
            data: None,
            source_label: None,
            waiting_for: None,
            after: fields.after.unwrap_or_default(),
            external_text: false,
            auto_start: false,
            result_request: task.result_request,
        })
    }

    /// Check each field `edit` gives, the one way for a new task and for an edit; every refused
    /// field is reported.
    fn checked_fields(
        &self,
        edit: &TaskEdit,
        now: SystemTime,
    ) -> Result<TaskFields, Vec<Diagnostic>> {
        let mut errors = Vec::new();
        let title = checked_text(&mut errors, "title", &edit.title, MAX_TITLE);
        if let Some(description) = &edit.description
            && description.chars().count() > MAX_DESCRIPTION
        {
            errors.push(invalid(
                "description",
                &format!("at most {MAX_DESCRIPTION} characters"),
            ));
        }
        let mut fields = TaskFields {
            title,
            description: edit.description.clone(),
            category: checked_text(&mut errors, "category", &edit.category, MAX_CATEGORY),
            ..TaskFields::default()
        };
        match &edit.due_at {
            None => {}
            Some(None) => fields.due_at_ms = Some(None),
            Some(Some(due)) => match due_instant(due, now, self.owner_zone().1) {
                Ok(due) => fields.due_at_ms = Some(Some(due)),
                Err(message) => errors.push(invalid("due_at", message)),
            },
        }
        if let Some(assignee) = &edit.assignee {
            match self.assignee(assignee) {
                Ok(assignee) => fields.assignee = Some(assignee),
                Err(error) => errors.push(error),
            }
        }
        if let Some(after) = &edit.after {
            if let Err(message) = bosco_core::kanban::valid_dependencies(after) {
                errors.push(invalid("after", message));
            }
            fields.after = Some(after.clone());
        }
        fields.state = match edit.state.as_deref() {
            None => None,
            Some("todo") => Some(TaskState::Todo),
            Some("waiting") => Some(TaskState::Waiting),
            Some("done") => Some(TaskState::Done),
            Some("cancelled") => Some(TaskState::Cancelled),
            Some(_) => {
                errors.push(invalid("state", "todo, waiting, done or cancelled"));
                None
            }
        };
        match (fields.state, edit.waiting_for.as_deref().map(str::trim)) {
            (Some(TaskState::Waiting), Some(reason)) if valid_owner_wait_reason(reason) => {
                fields.wait_reason = Some(reason.to_owned());
            }
            (Some(TaskState::Waiting), _) => errors.push(invalid(
                "waiting_for",
                &format!("give a single-line reason of 1 to {MAX_OWNER_WAIT_REASON} characters"),
            )),
            (_, Some(_)) => {
                errors.push(invalid("waiting_for", "only accepted with state waiting"));
            }
            (_, None) => {}
        }
        if !errors.is_empty() {
            return Err(errors);
        }
        Ok(fields)
    }
}

/// What the owner's request to finish a task did.
#[derive(Clone, Debug, PartialEq)]
pub enum Finish {
    /// The task is done; its new revision is in the detail.
    Done(Box<TaskDetail>),
    Missing,
    /// The task changed since the revision the owner saw: nothing was written.
    Changed,
    /// The owner finishes only a task to do, blocked, manually waiting or a workflow's structured
    /// wait. Nothing was written.
    Refused,
}

impl Engine {
    /// Mark task `id` done for the owner, if it is still at `expected_revision` and to do,
    /// blocked, manually waiting or a workflow's structured wait. The caller authenticated the
    /// owner. An ordinary task moved from to do to done wakes, in the same write, every approved
    /// workflow subscribed to that task at `expected_revision` (`kanban.owner_done@1`).
    pub async fn finish_task_as_owner(
        &self,
        id: &str,
        expected_revision: u64,
    ) -> Result<Finish, EngineError> {
        Ok(
            match self
                .change_as_owner(id, expected_revision, OwnerChange::Finish)
                .await?
            {
                Edit::Edited(task) => Finish::Done(task),
                Edit::Missing => Finish::Missing,
                Edit::Changed => Finish::Changed,
                Edit::Refused(_) => Finish::Refused,
            },
        )
    }

    async fn change_as_owner(
        &self,
        id: &str,
        expected_revision: u64,
        change: OwnerChange,
    ) -> Result<Edit, EngineError> {
        let outcome = self
            .store
            .change_task_as_owner(
                id.to_owned(),
                expected_revision,
                change,
                self.store.owner_done_wake(self.clock.clone()),
            )
            .await?;
        Ok(match outcome {
            OwnerOutcome::Applied => {
                // Committed: a workflow woken by a move to done has a run for its worker.
                self.owner_done.notify_one();
                // Committed: the task may now start by itself, or closing it frees its
                // persona's running start and may unblock another.
                self.notify_board_changed();
                Edit::Edited(Box::new(self.task(id)?.ok_or_else(|| {
                    EngineError::Store("a changed task could not be read back".into())
                })?))
            }
            OwnerOutcome::Missing => Edit::Missing,
            OwnerOutcome::Changed => Edit::Changed,
            OwnerOutcome::Refused(why) => Edit::Refused(why),
            OwnerOutcome::Dependency(refusal) => return Err(refused_dependency(refusal)),
        })
    }
}

/// What the owner changes in a task: each field present is set, the others are kept.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TaskEdit {
    pub title: Option<String>,
    pub description: Option<String>,
    pub category: Option<String>,
    /// `Some(None)` removes the due date.
    pub due_at: Option<Option<String>>,
    /// `owner` or `persona:<id>`.
    pub assignee: Option<String>,
    /// `todo` (reopen or resume), `waiting`, `done` or `cancelled`. Never `running`.
    pub state: Option<String>,
    /// Required to enter or edit `waiting`; not accepted with other states.
    pub waiting_for: Option<String>,
    /// The predecessors to set, replacing the stored list; `None` leaves them unchanged and
    /// `Some(vec![])` removes every dependency.
    pub after: Option<Vec<String>>,
}

/// What the owner's edit of a task did.
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    /// Applied; the new revision is in the detail.
    Edited(Box<TaskDetail>),
    Missing,
    /// The task changed since the revision the owner saw: nothing was written.
    Changed,
    /// Not an edit the owner may make now; nothing was written.
    Refused(String),
}

impl Engine {
    /// Apply `edit` to task `id` for the owner, if it is still at `expected_revision`. Only an
    /// ordinary task (not an incident) that is not running is edited. A workflow's structured
    /// wait accepts only a move to `done`, `cancelled` or `todo`, with every other field
    /// untouched. Only a task to do can enter a manual wait. A task is never set running here.
    /// Every field is checked as at creation.
    ///
    /// # Errors
    /// [`EngineError::Invalid`] with one diagnostic per refused field, nothing written.
    pub async fn edit_task_as_owner(
        &self,
        id: &str,
        expected_revision: u64,
        edit: TaskEdit,
        now: SystemTime,
    ) -> Result<Edit, EngineError> {
        if edit == TaskEdit::default() {
            return Err(EngineError::Invalid(vec![invalid(
                "",
                "nothing to change: give at least one field",
            )]));
        }
        let fields = match self.checked_fields(&edit, now) {
            Ok(fields) => fields,
            // A stale form is told to read again before it is told to correct itself.
            Err(errors) => {
                return match self.task(id)? {
                    None => Ok(Edit::Missing),
                    Some(task) if task.item.revision != expected_revision => Ok(Edit::Changed),
                    Some(_) => Err(EngineError::Invalid(errors)),
                };
            }
        };
        self.change_as_owner(id, expected_revision, OwnerChange::Edit(fields))
            .await
    }
}

/// `value` trimmed, with a diagnostic when it is not 1 to `max` characters.
fn checked_text(
    errors: &mut Vec<Diagnostic>,
    path: &str,
    value: &Option<String>,
    max: usize,
) -> Option<String> {
    let value = value.as_deref()?;
    if !fits(value, max) {
        errors.push(invalid(path, &format!("between 1 and {max} characters")));
    }
    Some(value.trim().to_owned())
}

fn refused_dependency(refusal: DependencyRefusal) -> EngineError {
    EngineError::Invalid(vec![invalid("after", refusal.message())])
}

/// The local date at `now` in the owner's `zone`, with its weekday: what "today" means to the owner, so a
/// persona can turn "vendredi" into a date.
pub fn local_today(now: SystemTime, zone: &dyn Zone) -> Result<String, EngineError> {
    let local = zone::to_local(OffsetDateTime::from(now), zone)
        .map_err(|_| EngineError::Store("the clock is out of range".into()))?;
    Ok(format!("{} ({})", local.date(), local.weekday()))
}

pub(super) fn invalid(path: &str, message: &str) -> Diagnostic {
    Diagnostic::new("invalid_task", path, message)
}

/// `text` as milliseconds since the epoch: an RFC 3339 instant, or a local date at 23:59. A due
/// day before today, or a due instant before `now`, is refused: a task due in the past is a
/// mistake about the date, most often a weekday resolved in the wrong week. A date is compared as
/// a date, so today stays acceptable in its last minute, past its 23:59.
fn due_instant(text: &str, now: SystemTime, zone: &dyn Zone) -> Result<i64, &'static str> {
    const EXPECTED: &str = "expected a date YYYY-MM-DD or an RFC 3339 instant";
    const PAST: &str = "in the past: give a date from today on";
    let instant = if text.len() == 10 {
        let parts: Vec<&str> = text.split('-').collect();
        let [year, month, day] = parts[..] else {
            return Err(EXPECTED);
        };
        // Digits only: `u16::from_str` also takes a leading `+`.
        let number = |part: &str| {
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                return Err(EXPECTED);
            }
            part.parse::<u16>().map_err(|_| EXPECTED)
        };
        let month = Month::try_from(u8::try_from(number(month)?).map_err(|_| EXPECTED)?)
            .map_err(|_| EXPECTED)?;
        let date = Date::from_calendar_date(
            i32::from(number(year)?),
            month,
            u8::try_from(number(day)?).map_err(|_| EXPECTED)?,
        )
        .map_err(|_| "no such day")?;
        let today = zone::to_local(OffsetDateTime::from(now), zone)
            .map_err(|_| "the clock is out of range")?
            .date();
        if date < today {
            return Err(PAST);
        }
        let local = date.with_time(Time::from_hms(23, 59, 0).map_err(|_| EXPECTED)?);
        match zone::resolve(local, zone).map_err(|_| "a date the zone cannot place")? {
            Resolved::One(at) | Resolved::Twice(at, _) => at,
            Resolved::Skipped { next } => next,
        }
    } else {
        let instant = OffsetDateTime::parse(text, &Rfc3339).map_err(|_| EXPECTED)?;
        if instant < OffsetDateTime::from(now) {
            return Err(PAST);
        }
        instant
    };
    instant::to_ms(instant).ok_or("out of range")
}

pub(super) fn task_id(now: SystemTime) -> String {
    fresh_id("task", now)
}

#[cfg(test)]
mod tests;
