//! ScheduledTasks the owner schedules: "in four hours, have Shopper check my shortlist", or "every
//! fifteen minutes, have Ops read the status report". Unlike a reminder, each firing spends a
//! model turn: the host claims it ([`Engine::claim_due_scheduled_task`]) and runs the persona's turn
//! as a delegation, then closes its task with [`Engine::close_delegated_task`]. The timing
//! rules are the reminders' ([`super::reminders::schedule`]); a scheduled task is never set by a persona and
//! never derived from a reminder or a task already on the board.

use crate::ids::fresh_id;
use std::time::Duration;

use assistant_api::web::{Diagnostic, NewScheduledTask, ScheduledTaskItem};

pub(super) use super::reminders::millis;
use super::{Engine, EngineError};
use crate::store::kanban::SCHEDULED_TASK_LOCK;
use crate::store::scheduled_tasks::{NewScheduledTaskRow, Stopped};

/// The most active scheduled tasks at once.
pub const MAX_ACTIVE_SCHEDULED_TASKS: i64 = 20;
/// The longest title made of the goal when none is given, in characters.
const TITLE_CHARS: usize = 80;
/// A scheduled task as [`Engine::create_scheduled_task`] would store it now; nothing is written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckedScheduledTask {
    pub persona: String,
    pub title: String,
    pub goal: String,
    /// When it would first come due if scheduled at `now_ms`, in milliseconds since the epoch.
    pub first_due_ms: i64,
    pub interval_ms: Option<i64>,
    pub now_ms: i64,
}

/// What a stop did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StopScheduledTask {
    Stopped(ScheduledTaskItem),
    Missing,
    /// It already fired (a one-shot) or was stopped.
    NotActive(ScheduledTaskItem),
}

/// A firing the host claimed: its task runs under `lock` at `generation` until the host closes
/// it with the turn's outcome.
#[derive(Clone, Debug, PartialEq)]
pub struct ClaimedScheduledTask {
    /// The extension and the rendez-vous this firing is for.
    pub trigger: Option<(String, String)>,
    /// The scheduled task as the claim left it (advanced, its last task this one).
    pub scheduled_task: ScheduledTaskItem,
    pub task_id: String,
    pub lock: String,
    pub generation: u64,
}

fn invalid(path: &str, message: &str) -> Diagnostic {
    Diagnostic {
        code: "invalid_scheduled_task".into(),
        path: path.into(),
        step_id: None,
        message: message.into(),
    }
}

impl Engine {
    /// Checks `scheduled task` as [`Engine::create_scheduled_task`] would at this instant, without writing
    /// anything: the scheduled task as it would be stored (trimmed persona and goal, the title it
    /// would get) and when it would first come due if scheduled now.
    ///
    /// # Errors
    /// [`EngineError::Invalid`] with one diagnostic per refused field.
    pub fn check_scheduled_task(
        &self,
        scheduled_task: &NewScheduledTask,
    ) -> Result<CheckedScheduledTask, EngineError> {
        let now = millis(self.clock.now());
        let mut errors = Vec::new();
        let persona = scheduled_task.persona.trim();
        if !self.personas().iter().any(|p| p == persona) {
            let known = self.personas().join(", ");
            errors.push(invalid(
                "persona",
                &format!("no persona {persona:?}; expected one of: {known}"),
            ));
        }
        let goal = scheduled_task.goal.trim();
        if !assistant_core::kanban::fits(goal, assistant_core::kanban::MAX_DESCRIPTION) {
            errors.push(invalid(
                "goal",
                &format!(
                    "between 1 and {} characters",
                    assistant_core::kanban::MAX_DESCRIPTION
                ),
            ));
        }
        let title = match scheduled_task.title.as_deref().map(str::trim) {
            Some(title) => title.to_owned(),
            None => goal
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(TITLE_CHARS)
                .collect(),
        };
        if !assistant_core::kanban::fits(&title, assistant_core::kanban::MAX_TITLE) {
            errors.push(invalid(
                "title",
                &format!(
                    "between 1 and {} characters",
                    assistant_core::kanban::MAX_TITLE
                ),
            ));
        }
        let mut timing = Vec::new();
        let (first, interval) = super::reminders::schedule(
            scheduled_task.in_minutes,
            scheduled_task.at.as_deref(),
            scheduled_task.every_minutes,
            now,
            &mut timing,
        );
        errors.extend(timing.into_iter().map(|d| invalid(&d.path, &d.message)));
        if !errors.is_empty() {
            return Err(EngineError::Invalid(errors));
        }
        Ok(CheckedScheduledTask {
            persona: persona.to_owned(),
            title,
            goal: goal.to_owned(),
            first_due_ms: first,
            interval_ms: interval,
            now_ms: now,
        })
    }

    /// Schedules `scheduled task` for the owner, the only one who schedules scheduled tasks.
    ///
    /// # Errors
    /// [`EngineError::Invalid`] with one diagnostic per refused field (a persona the host does
    /// not run, an empty or too long goal or title, a refused timing), or when
    /// [`MAX_ACTIVE_SCHEDULED_TASKS`] are already active; nothing written.
    pub async fn create_scheduled_task(
        &self,
        scheduled_task: NewScheduledTask,
    ) -> Result<ScheduledTaskItem, EngineError> {
        self.schedule_scheduled_task(scheduled_task, None).await
    }

    /// [`Engine::create_scheduled_task`] of what `proposal` proposed, settling it as accepted in the same
    /// transaction: a stop between the two never leaves it to be scheduled twice.
    pub async fn accept_scheduled_task(
        &self,
        scheduled_task: NewScheduledTask,
        proposal: &str,
    ) -> Result<ScheduledTaskItem, EngineError> {
        self.schedule_scheduled_task(scheduled_task, Some(proposal.to_owned()))
            .await
    }

    async fn schedule_scheduled_task(
        &self,
        scheduled_task: NewScheduledTask,
        settles: Option<String>,
    ) -> Result<ScheduledTaskItem, EngineError> {
        let checked = self.check_scheduled_task(&scheduled_task)?;
        let created = self
            .store
            .create_scheduled_task(
                NewScheduledTaskRow {
                    id: fresh_id("scheduled_task", self.clock.now()),
                    persona: checked.persona,
                    title: checked.title,
                    goal: checked.goal,
                    interval_ms: checked.interval_ms,
                    first_due: checked.first_due_ms,
                    created_at: checked.now_ms,
                    display: None,
                },
                MAX_ACTIVE_SCHEDULED_TASKS,
                settles,
            )
            .await?;
        let Some(created) = created else {
            return Err(EngineError::Invalid(vec![invalid(
                "",
                &format!(
                    "{MAX_ACTIVE_SCHEDULED_TASKS} scheduled_tasks are already active: stop one first"
                ),
            )]));
        };
        self.scheduled_tasks.notify_one();
        Ok(created)
    }

    /// Stops scheduled task `id`'s future firings. A task already started for it goes on.
    pub async fn stop_scheduled_task(&self, id: &str) -> Result<StopScheduledTask, EngineError> {
        let (outcome, scheduled_task) = self.store.stop_scheduled_task(id.to_owned()).await?;
        self.scheduled_tasks.notify_one();
        Ok(match (outcome, scheduled_task) {
            (Stopped::Done, Some(scheduled_task)) => StopScheduledTask::Stopped(scheduled_task),
            (Stopped::Refused, Some(scheduled_task)) => {
                StopScheduledTask::NotActive(scheduled_task)
            }
            _ => StopScheduledTask::Missing,
        })
    }

    /// The rendez-vous of extension `id`: name, paused, next due in milliseconds.
    pub fn triggers_of(&self, id: &str) -> Result<Vec<(String, bool, Option<i64>)>, EngineError> {
        Ok(self.store.triggers_of(id.to_owned())?)
    }

    /// Pauses or resumes a rendez-vous; `false` when there is none of that name.
    pub async fn pause_trigger(
        &self,
        id: &str,
        name: &str,
        paused: bool,
    ) -> Result<bool, EngineError> {
        let now = millis(self.clock.now());
        let found = self
            .store
            .pause_trigger(id.to_owned(), name.to_owned(), paused, now)
            .await?;
        self.scheduled_tasks.notify_one();
        Ok(found)
    }

    /// ScheduledTasks, newest first (at most 200): the active ones, or all.
    pub fn scheduled_tasks(
        &self,
        active_only: bool,
    ) -> Result<Vec<ScheduledTaskItem>, EngineError> {
        Ok(self.store.scheduled_tasks(active_only)?)
    }

    /// Claims the earliest firing due now, if any: the scheduled task advanced and its task created,
    /// running under the firing's own lock for `lease`, in one transaction, before any model
    /// is called. A due firing whose previous task still runs is skipped, and one whose persona
    /// is paused is put off ([`Engine::pause_persona`]). The caller runs the
    /// turn and closes the task with [`Engine::close_delegated_task`] (`lock` as the session);
    /// one it never closes is failed at the next start
    /// ([`Engine::fail_interrupted_delegations`]).
    pub async fn claim_due_scheduled_task(
        &self,
        lease: Duration,
    ) -> Result<Option<ClaimedScheduledTask>, EngineError> {
        let now = self.clock.now();
        let task_id = fresh_id("task", now);
        let lock = format!("{SCHEDULED_TASK_LOCK}{task_id}");
        let lease_ms = i64::try_from(lease.as_millis()).unwrap_or(i64::MAX);
        self.store
            .put_off_paused_scheduled_tasks(millis(now))
            .await?;
        let claim = || {
            self.store.claim_due_scheduled_task(
                millis(now),
                task_id.clone(),
                lock.clone(),
                lease_ms,
            )
        };
        let claimed = match claim().await {
            // A pause committed between the two writes makes the start of the claimed task fail
            // and the whole claim roll back: the scheduled task is put off, then the others are claimed.
            Err(_)
                if self
                    .store
                    .put_off_paused_scheduled_tasks(millis(now))
                    .await?
                    > 0 =>
            {
                claim().await?
            }
            claimed => claimed?,
        };
        Ok(claimed.map(|row| ClaimedScheduledTask {
            trigger: row.trigger,
            scheduled_task: row.scheduled_task,
            task_id: row.task_id,
            lock,
            generation: row.generation,
        }))
    }

    /// Waits until the next scheduled task is due, a scheduled task is created or stopped, or a minute
    /// passed, whichever comes first.
    pub async fn wait_for_scheduled_tasks(&self) {
        let next = self
            .store
            .next_scheduled_task_due()
            .unwrap_or_else(|error| {
                tracing::error!(%error, "reading the next scheduled_task failed");
                None
            });
        self.sleep_until_due(next, self.scheduled_tasks.notified())
            .await;
    }
}

#[cfg(test)]
mod tests;
