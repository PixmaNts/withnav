//! Tasks a persona asks the engine to create. The engine picks the id, the kind and the first
//! state; the host names the creator from the persona it authenticated, never from the request.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use assistant_api::web::{Diagnostic, TaskDetail};
use assistant_core::kanban::{Assignee, Creator, TaskKind, TaskState, task::Task};
use assistant_core::time::zone::{self, PARIS, Resolved, Zone};
use time::format_description::well_known::Rfc3339;
use time::{Date, Month, OffsetDateTime, Time};

use super::{Engine, EngineError};
use crate::kanban::{CreateResult, CreateTask, StateUpdate, UpdateResult};
use assistant_core::kanban::Actor;

/// The owner's zone. Europe/Paris until the owner's settings carry one; a date without a time
/// is read in it, and "today" is its local date.
const OWNER_ZONE: &dyn Zone = &PARIS;

/// The persona that receives the engine's incidents; only checked for incident tasks.
const COORDINATOR: &str = "coordinator";

pub(crate) const MAX_TITLE: usize = 200;
pub(crate) const MAX_DESCRIPTION: usize = 4000;
const MAX_CATEGORY: usize = 64;

/// A fresh id clashing with a stored one is drawn again this many times before the creation
/// fails; with 64 random bits a single clash is already unheard of.
const ID_ATTEMPTS: usize = 4;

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
}

impl Engine {
    /// Create `task` as persona `creator`, in state `todo`, and return it as the API shows it.
    /// The caller authenticated `creator`; nothing in `task` can change who created it.
    ///
    /// # Errors
    /// [`EngineError::Invalid`] with one diagnostic per refused field, nothing written.
    pub async fn create_task(
        &self,
        creator: &str,
        task: NewTask,
        now: SystemTime,
    ) -> Result<TaskDetail, EngineError> {
        let mut errors = Vec::new();
        if creator.is_empty() {
            errors.push(invalid("creator", "the creating persona is unknown"));
        }
        let title = task.title.trim();
        if title.is_empty() || title.chars().count() > MAX_TITLE {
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
        if category.is_empty() || category.chars().count() > MAX_CATEGORY {
            errors.push(invalid(
                "category",
                &format!("between 1 and {MAX_CATEGORY} characters"),
            ));
        }
        let due_at_ms = match task
            .due_at
            .as_deref()
            .map(|text| due_instant(text, now))
            .transpose()
        {
            Ok(due) => due,
            Err(message) => {
                errors.push(invalid("due_at", message));
                None
            }
        };
        let assignee = match task.assignee.as_str() {
            "owner" => Some(Assignee::Owner),
            other => match other.strip_prefix("persona:") {
                Some(id) if !id.is_empty() => Some(Assignee::Persona(id.to_owned())),
                _ => {
                    errors.push(invalid("assignee", "expected owner or persona:<id>"));
                    None
                }
            },
        };
        let Some(assignee) = assignee.filter(|_| errors.is_empty()) else {
            return Err(EngineError::Invalid(errors));
        };
        let creator = Creator::Persona(creator.to_owned());
        for _ in 0..ID_ATTEMPTS {
            let id = task_id(now);
            let record = Task {
                id: id.clone(),
                title: title.to_owned(),
                description: task.description.clone(),
                kind: TaskKind::Task,
                category: category.to_owned(),
                state: TaskState::Todo,
                assignee: assignee.clone(),
                creator: creator.clone(),
                parent: None,
                required_rights: vec![],
                due_at_ms,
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
            };
            let created = self
                .store
                .create_task(CreateTask {
                    task: record,
                    creator: creator.clone(),
                    coordinator: COORDINATOR.into(),
                    incident: None,
                })
                .await?;
            match created {
                CreateResult::Created => {
                    return self.task(&id)?.ok_or_else(|| {
                        EngineError::Store("a created task could not be read back".into())
                    });
                }
                CreateResult::DuplicateId => continue,
                other => {
                    return Err(EngineError::Store(format!(
                        "the task store refused a checked task: {other:?}"
                    )));
                }
            }
        }
        Err(EngineError::Store("no free task id".into()))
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
    /// The owner finishes only a task to do or blocked: one already done, failed or cancelled
    /// is closed, and a running or waiting one belongs to the session or the event it waits
    /// on. Nothing was written.
    Refused,
}

impl Engine {
    /// Mark task `id` done for the owner, if it is still at `expected_revision` and to do or
    /// blocked. The caller authenticated the owner. The state is read first; the write then
    /// checks the revision in its own transaction, so a task that moved in between (its
    /// revision changed) is [`Finish::Changed`], never finished from a state not checked.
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
        if !matches!(current.item.state.as_str(), "todo" | "blocked") {
            return Ok(Finish::Refused);
        }
        let applied = self
            .store
            .update_task_state(StateUpdate {
                task_id: id.to_owned(),
                expected_revision,
                target: TaskState::Done,
                actor: Actor::Owner,
            })
            .await?;
        Ok(match applied {
            UpdateResult::Applied { .. } => {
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

/// The owner's local date at `now`, with its weekday: what "today" means to the owner, so a
/// persona can turn "vendredi" into a date.
pub fn local_today(now: SystemTime) -> Result<String, EngineError> {
    let local = zone::to_local(OffsetDateTime::from(now), OWNER_ZONE)
        .map_err(|_| EngineError::Store("the clock is out of range".into()))?;
    Ok(format!("{} ({})", local.date(), local.weekday()))
}

fn invalid(path: &str, message: &str) -> Diagnostic {
    Diagnostic {
        code: "invalid_task".into(),
        path: path.into(),
        step_id: None,
        message: message.into(),
    }
}

/// `text` as milliseconds since the epoch: an RFC 3339 instant, or a local date at 23:59. A due
/// instant before `now` is refused: a task due in the past is a mistake about the date, most
/// often a weekday resolved in the wrong week.
fn due_instant(text: &str, now: SystemTime) -> Result<i64, &'static str> {
    const EXPECTED: &str = "expected a date YYYY-MM-DD or an RFC 3339 instant";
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
        let local = date.with_time(Time::from_hms(23, 59, 0).map_err(|_| EXPECTED)?);
        match zone::resolve(local, OWNER_ZONE).map_err(|_| "a date the zone cannot place")? {
            Resolved::One(at) | Resolved::Twice(at, _) => at,
            Resolved::Skipped { next } => next,
        }
    } else {
        OffsetDateTime::parse(text, &Rfc3339).map_err(|_| EXPECTED)?
    };
    if instant < OffsetDateTime::from(now) {
        return Err("in the past: give a date from today on");
    }
    i64::try_from(instant.unix_timestamp_nanos() / 1_000_000).map_err(|_| "out of range")
}

/// `task-` and 16 hex digits drawn from the process's random hash keys, the clock and a
/// counter, so two creations in the same instant still differ.
fn task_id(now: SystemTime) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u128(
        now.duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default(),
    );
    hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    format!("task-{:016x}", hasher.finish())
}

#[cfg(test)]
mod tests;
