//! Tasks a persona or the owner asks the engine to create, and the owner's edits. The engine
//! picks the id, the kind and the first state; the host names the creator from the caller it
//! authenticated, never from the request.

use crate::ids::fresh_id;
use assistant_core::time::instant;
use std::time::SystemTime;

use assistant_api::web::{Diagnostic, Page, TaskDetail, TaskItem, TaskQuery};
use assistant_core::kanban::{Assignee, Creator, TaskKind, TaskState, task::Task};
use assistant_core::time::zone::{self, Resolved, Zone};
use time::format_description::well_known::Rfc3339;
use time::{Date, Month, OffsetDateTime, Time};

use super::query::{cursor, diagnostic, limit};
use super::{Engine, EngineError};
use crate::kanban::{
    CreateResult, CreateTask, DependencyRefusal, EditTaskOutcome, MAX_OWNER_WAIT_REASON,
    TaskFields, UpdateResult, owner_wait_reason, valid_owner_wait_reason,
};
use crate::store::views::TaskFilter;
use assistant_core::kanban::Actor;

/// The persona that receives the engine's incidents; only checked for incident tasks.
const COORDINATOR: &str = "coordinator";
/// What the owner reads when he tries to start again work given to an outside agent.
pub const ASK_AGAIN: &str =
    "Bosco ne relance jamais un travail confié à un agent : redemandez-le dans la conversation.";
/// What the owner reads when a failed persona task is put back to todo instead of being
/// relaunched: it may already have called an outside tool.
const RELAUNCH_NOT_REOPEN: &str = "une tâche échouée d’un persona se relance, elle ne redevient pas « à faire » : utilisez « Relancer ».";

use assistant_core::kanban::fits;
pub(crate) use assistant_core::kanban::{MAX_CATEGORY, MAX_DESCRIPTION, MAX_TITLE};

/// A fresh id clashing with a stored one is drawn again this many times before the creation
/// fails; with 64 random bits a single clash is already unheard of.
pub(super) const ID_ATTEMPTS: usize = 4;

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

/// A new task's fields after every creation check passed, before an id is drawn.
#[derive(Clone, Debug)]
pub(super) struct NewTaskFields {
    title: String,
    description: String,
    category: String,
    due_at_ms: Option<i64>,
    assignee: Assignee,
    result_request: bool,
    after: Vec<String>,
}

impl NewTaskFields {
    /// The task record to insert for `id`, with `creator` recorded as its creator.
    pub(super) fn record(&self, creator: &Creator, id: String) -> Task {
        Task {
            id,
            title: self.title.clone(),
            description: self.description.clone(),
            kind: TaskKind::Task,
            category: self.category.clone(),
            state: TaskState::Todo,
            assignee: self.assignee.clone(),
            creator: creator.clone(),
            parent: None,
            required_rights: vec![],
            due_at_ms: self.due_at_ms,
            expires_at_ms: None,
            data: None,
            source_label: None,
            result: None,
            evidence: vec![],
            waiting_for: None,
            block_reason: None,
            wake_reason: None,
            lock: None,
            last_lock_generation: 0,
            ever_terminal: false,
            revision: 0,
        }
    }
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
        self.checked_new_task(task.clone(), after.to_vec(), now)?;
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
        let fields = self.checked_new_task(task, after, now)?;
        for _ in 0..ID_ATTEMPTS {
            let id = task_id(now);
            let input = Self::create_input(&creator, &fields, id.clone());
            let created = self.store.create_task(input).await?;
            match created {
                CreateResult::Created => {
                    self.notify_board_changed();
                    return self.task(&id)?.ok_or_else(|| {
                        EngineError::Store("a created task could not be read back".into())
                    });
                }
                CreateResult::DuplicateId => continue,
                CreateResult::Dependency(refusal) => {
                    return Err(EngineError::Invalid(vec![invalid(
                        "after",
                        refusal.message(),
                    )]));
                }
                other => {
                    return Err(EngineError::Store(format!(
                        "the task store refused a checked task: {other:?}"
                    )));
                }
            }
        }
        Err(EngineError::Store("no free task id".into()))
    }

    /// Check `task`'s fields and assignee as every creation path requires, returning what
    /// is stored; nothing is written.
    pub(super) fn checked_new_task(
        &self,
        task: NewTask,
        after: Vec<String>,
        now: SystemTime,
    ) -> Result<NewTaskFields, EngineError> {
        let mut errors = Vec::new();
        let title = task.title.trim();
        if !fits(title, MAX_TITLE) {
            errors.push(invalid(
                "title",
                &format!("between 1 and {MAX_TITLE} characters"),
            ));
        }
        if task.description.chars().count() > MAX_DESCRIPTION {
            errors.push(invalid(
                "description",
                &format!("at most {MAX_DESCRIPTION} characters"),
            ));
        }
        let category = task.category.trim();
        if !fits(category, MAX_CATEGORY) {
            errors.push(invalid(
                "category",
                &format!("between 1 and {MAX_CATEGORY} characters"),
            ));
        }
        let due_at_ms = match task
            .due_at
            .as_deref()
            .map(|text| due_instant(text, now, self.owner_zone().1))
            .transpose()
        {
            Ok(due) => due,
            Err(message) => {
                errors.push(invalid("due_at", message));
                None
            }
        };
        let assignee = match self.assignee(&task.assignee) {
            Ok(assignee) => Some(assignee),
            Err(error) => {
                errors.push(error);
                None
            }
        };
        if let Err(message) = assistant_core::kanban::valid_dependencies(&after) {
            errors.push(invalid("after", message));
        }
        if !errors.is_empty() {
            return Err(EngineError::Invalid(errors));
        }
        let Some(assignee) = assignee else {
            return Err(EngineError::Store(
                "a checked task has no valid assignee".into(),
            ));
        };
        Ok(NewTaskFields {
            title: title.to_owned(),
            description: task.description,
            category: category.to_owned(),
            due_at_ms,
            assignee,
            result_request: task.result_request,
            after,
        })
    }

    /// The store input for `fields` under `id`, with `creator` recorded as its creator.
    pub(super) fn create_input(
        creator: &Creator,
        fields: &NewTaskFields,
        id: String,
    ) -> CreateTask {
        CreateTask {
            task: fields.record(creator, id),
            creator: creator.clone(),
            coordinator: COORDINATOR.into(),
            incident: None,
            result_request: fields.result_request,
            after: fields.after.clone(),
        }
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
    /// workflow subscribed to that task at `expected_revision` (`kanban.owner_done@1`). The state
    /// is read first; the write then checks the revision in its own transaction, so a task that
    /// moved in between (its revision changed) is [`Finish::Changed`], never finished from a
    /// state not checked.
    pub async fn finish_task_as_owner(
        &self,
        id: &str,
        expected_revision: u64,
    ) -> Result<Finish, EngineError> {
        let Some(current) = self.task(id)? else {
            return Ok(Finish::Missing);
        };
        if current.item.revision != expected_revision {
            return Ok(Finish::Changed);
        }
        let workflow_wait = current.item.state == "waiting"
            && current
                .item
                .waiting_pairs
                .as_ref()
                .is_some_and(|pairs| !pairs.is_empty());
        if current.item.wait_reason.is_some() || workflow_wait {
            let edit = TaskEdit {
                state: Some("done".into()),
                ..TaskEdit::default()
            };
            return Ok(
                match self
                    .edit_task_as_owner(id, expected_revision, edit, self.clock.now())
                    .await?
                {
                    Edit::Edited(task) => Finish::Done(task),
                    Edit::Missing => Finish::Missing,
                    Edit::Changed => Finish::Changed,
                    Edit::Refused(_) => Finish::Refused,
                },
            );
        }
        if !matches!(current.item.state.as_str(), "todo" | "blocked") {
            return Ok(Finish::Refused);
        }
        let applied = self
            .store
            .finish_task_as_owner(
                id.to_owned(),
                expected_revision,
                self.store.owner_done_wake(self.clock.clone()),
            )
            .await?;
        Ok(match applied {
            UpdateResult::Applied { .. } => {
                // Committed: a workflow woken by this completion has a run for its worker.
                self.owner_done.notify_one();
                // Committed: the completed task frees its persona's running start and may
                // unblock another automatic task.
                self.notify_board_changed();
                Finish::Done(Box::new(self.task(id)?.ok_or_else(|| {
                    EngineError::Store("a finished task could not be read back".into())
                })?))
            }
            UpdateResult::Missing => Finish::Missing,
            UpdateResult::Stale => Finish::Changed,
            UpdateResult::Refused | UpdateResult::RevisionExhausted => Finish::Refused,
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
    /// ordinary task (not a suggestion or an incident) that is not running is edited. A workflow's
    /// structured wait accepts only a move to `done`, `cancelled` or `todo`, with every other
    /// field untouched; its index rows go with the state change. Only a task to do can enter a
    /// manual wait. A task is never set running here. Every field is checked as at creation.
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
        let Some(mut task) = self.store.load_task(id.to_owned()).await? else {
            return Ok(Edit::Missing);
        };
        if task.revision != expected_revision {
            return Ok(Edit::Changed);
        }
        if task.kind != TaskKind::Task {
            return Ok(Edit::Refused(
                "only an ordinary task is edited here, not a suggestion or an incident".into(),
            ));
        }
        let manual_reason = task.waiting_for.as_ref().and_then(owner_wait_reason);
        let structured_wait = task
            .waiting_for
            .as_ref()
            .and_then(serde_json::Value::as_object)
            .is_some_and(|pairs| {
                !pairs.is_empty() && pairs.values().all(serde_json::Value::is_string)
            });
        let workflow_wait =
            task.state == TaskState::Waiting && manual_reason.is_none() && structured_wait;
        if task.lock.is_some()
            || task.state == TaskState::Running
            || (task.state == TaskState::Waiting && manual_reason.is_none() && !workflow_wait)
        {
            return Ok(Edit::Refused(
                "a running or waiting task belongs to its session or to the event it waits on"
                    .into(),
            ));
        }
        if workflow_wait {
            let only_state = edit.title.is_none()
                && edit.description.is_none()
                && edit.category.is_none()
                && edit.due_at.is_none()
                && edit.assignee.is_none()
                && edit.waiting_for.is_none()
                && edit.after.is_none();
            let allowed_target =
                matches!(edit.state.as_deref(), Some("done" | "cancelled" | "todo"));
            if !only_state || !allowed_target {
                return Ok(Edit::Refused(
                    "a running or waiting task belongs to its session or to the event it waits on"
                        .into(),
                ));
            }
        }
        let mut errors = Vec::new();
        if let Some(title) = &edit.title {
            if fits(title, MAX_TITLE) {
                task.title = title.trim().to_owned();
            } else {
                errors.push(invalid(
                    "title",
                    &format!("between 1 and {MAX_TITLE} characters"),
                ));
            }
        }
        if let Some(description) = &edit.description {
            if description.chars().count() <= MAX_DESCRIPTION {
                task.description = description.clone();
            } else {
                errors.push(invalid(
                    "description",
                    &format!("at most {MAX_DESCRIPTION} characters"),
                ));
            }
        }
        if let Some(category) = &edit.category {
            if fits(category, MAX_CATEGORY) {
                task.category = category.trim().to_owned();
            } else {
                errors.push(invalid(
                    "category",
                    &format!("between 1 and {MAX_CATEGORY} characters"),
                ));
            }
        }
        match &edit.due_at {
            None => {}
            Some(None) => task.due_at_ms = None,
            Some(Some(text)) => match due_instant(text, now, self.owner_zone().1) {
                Ok(due) => task.due_at_ms = Some(due),
                Err(message) => errors.push(invalid("due_at", message)),
            },
        }
        if let Some(assignee) = &edit.assignee {
            match self.assignee(assignee) {
                Ok(assignee) => task.assignee = assignee,
                Err(error) => errors.push(error),
            }
        }
        if let Some(after) = &edit.after
            && let Err(message) = assistant_core::kanban::valid_dependencies(after)
        {
            errors.push(invalid("after", message));
        }
        let target = match edit.state.as_deref() {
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
        let wait_reason = match (target, edit.waiting_for.as_deref().map(str::trim)) {
            (Some(TaskState::Waiting), Some(reason)) if valid_owner_wait_reason(reason) => {
                Some(reason.to_owned())
            }
            (Some(TaskState::Waiting), _) => {
                errors.push(invalid(
                    "waiting_for",
                    &format!(
                        "give a single-line reason of 1 to {MAX_OWNER_WAIT_REASON} characters"
                    ),
                ));
                None
            }
            (_, Some(_)) => {
                errors.push(invalid("waiting_for", "only accepted with state waiting"));
                None
            }
            (None, None) if task.state == TaskState::Waiting => manual_reason.map(str::to_owned),
            (_, None) => None,
        };
        if !errors.is_empty() {
            return Err(EngineError::Invalid(errors));
        }
        if let Some(target) = target.filter(|target| *target != task.state) {
            if matches!(target, TaskState::Todo | TaskState::Waiting)
                && self.task(id)?.is_some_and(|task| task.item.agent.is_some())
            {
                return Ok(Edit::Refused(ASK_AGAIN.to_owned()));
            }
            if target == TaskState::Todo
                && task.state == TaskState::Failure
                && matches!(task.assignee, Assignee::Persona(_))
            {
                return Ok(Edit::Refused(RELAUNCH_NOT_REOPEN.to_owned()));
            }
            if (target == TaskState::Waiting && task.state != TaskState::Todo)
                || !assistant_core::kanban::may_transition(Actor::Owner, task.state, target)
            {
                return Ok(Edit::Refused(format!(
                    "a task cannot go from {} to {}",
                    state_word(task.state),
                    state_word(target)
                )));
            }
            task.state = target;
        }
        let applied = self
            .store
            .edit_task(
                TaskFields {
                    id: id.to_owned(),
                    expected_revision,
                    title: task.title,
                    description: task.description,
                    category: task.category,
                    due_at_ms: task.due_at_ms,
                    assignee: task.assignee,
                    state: task.state,
                    owner_wait_reason: wait_reason,
                    after: edit.after.clone(),
                },
                self.store.owner_done_wake(self.clock.clone()),
            )
            .await?;
        Ok(match applied {
            EditTaskOutcome::Updated(UpdateResult::Applied { .. }) => {
                // Committed: a workflow woken by this edit to done has a run for its worker.
                self.owner_done.notify_one();
                // Committed: an edited or reopened task may be eligible for an automatic start,
                // or closing one frees its persona's running start.
                self.notify_board_changed();
                Edit::Edited(Box::new(self.task(id)?.ok_or_else(|| {
                    EngineError::Store("an edited task could not be read back".into())
                })?))
            }
            EditTaskOutcome::Updated(UpdateResult::Missing) => Edit::Missing,
            EditTaskOutcome::Updated(UpdateResult::Stale) => Edit::Changed,
            EditTaskOutcome::Updated(UpdateResult::Refused | UpdateResult::RevisionExhausted) => {
                Edit::Refused("the task cannot be edited now".into())
            }
            EditTaskOutcome::Dependency(refusal) => {
                return Err(EngineError::Invalid(vec![invalid(
                    "after",
                    refusal.message(),
                )]));
            }
        })
    }
}

fn state_word(state: TaskState) -> &'static str {
    match state {
        TaskState::Todo => "todo",
        TaskState::Running => "running",
        TaskState::Waiting => "waiting",
        TaskState::Blocked => "blocked",
        TaskState::Done => "done",
        TaskState::Failure => "failure",
        TaskState::Cancelled => "cancelled",
    }
}

/// The local date at `now` in the owner's `zone`, with its weekday: what "today" means to the owner, so a
/// persona can turn "vendredi" into a date.
pub fn local_today(now: SystemTime, zone: &dyn Zone) -> Result<String, EngineError> {
    let local = zone::to_local(OffsetDateTime::from(now), zone)
        .map_err(|_| EngineError::Store("the clock is out of range".into()))?;
    Ok(format!("{} ({})", local.date(), local.weekday()))
}

pub(super) fn invalid(path: &str, message: &str) -> Diagnostic {
    Diagnostic {
        code: "invalid_task".into(),
        path: path.into(),
        step_id: None,
        message: message.into(),
    }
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
