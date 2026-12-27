//! Missions the owner schedules: "in four hours, have Shopper check my shortlist", or "every
//! fifteen minutes, have Ops read the status report". Unlike a reminder, each firing spends a
//! model turn: the host claims it ([`Engine::claim_due_mission`]) and runs the persona's turn
//! as a delegation, then closes its task with [`Engine::close_delegated_task`]. The timing
//! rules are the reminders' ([`super::reminders::schedule`]); a mission is never set by a persona and
//! never derived from a reminder, a notice or a task already on the board.

use crate::ids::fresh_id;
use std::time::Duration;

use assistant_api::web::{Diagnostic, MissionItem, NewMission};

pub(super) use super::reminders::millis;
use super::{Engine, EngineError};
use crate::store::kanban::MISSION_LOCK;
use crate::store::missions::{NewMissionRow, Stopped};

/// The most active missions at once.
pub const MAX_ACTIVE_MISSIONS: i64 = 20;
/// The longest title made of the goal when none is given, in characters.
const TITLE_CHARS: usize = 80;
/// A mission as [`Engine::create_mission`] would store it now; nothing is written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckedMission {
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
pub enum StopMission {
    Stopped(MissionItem),
    Missing,
    /// It already fired (a one-shot) or was stopped.
    NotActive(MissionItem),
}

/// A firing the host claimed: its task runs under `lock` at `generation` until the host closes
/// it with the turn's outcome.
#[derive(Clone, Debug, PartialEq)]
pub struct ClaimedMission {
    /// The extension and the rendez-vous this firing is for.
    pub meeting: Option<(String, String)>,
    /// The mission as the claim left it (advanced, its last task this one).
    pub mission: MissionItem,
    pub task_id: String,
    pub lock: String,
    pub generation: u64,
}

fn invalid(path: &str, message: &str) -> Diagnostic {
    Diagnostic {
        code: "invalid_mission".into(),
        path: path.into(),
        step_id: None,
        message: message.into(),
    }
}

impl Engine {
    /// Checks `mission` as [`Engine::create_mission`] would at this instant, without writing
    /// anything: the mission as it would be stored (trimmed persona and goal, the title it
    /// would get) and when it would first come due if scheduled now.
    ///
    /// # Errors
    /// [`EngineError::Invalid`] with one diagnostic per refused field.
    pub fn check_mission(&self, mission: &NewMission) -> Result<CheckedMission, EngineError> {
        let now = millis(self.clock.now());
        let mut errors = Vec::new();
        let persona = mission.persona.trim();
        if !self.personas().iter().any(|p| p == persona) {
            let known = self.personas().join(", ");
            errors.push(invalid(
                "persona",
                &format!("no persona {persona:?}; expected one of: {known}"),
            ));
        }
        let goal = mission.goal.trim();
        if !assistant_core::kanban::fits(goal, assistant_core::kanban::MAX_DESCRIPTION) {
            errors.push(invalid(
                "goal",
                &format!(
                    "between 1 and {} characters",
                    assistant_core::kanban::MAX_DESCRIPTION
                ),
            ));
        }
        let title = match mission.title.as_deref().map(str::trim) {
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
            mission.in_minutes,
            mission.at.as_deref(),
            mission.every_minutes,
            now,
            &mut timing,
        );
        errors.extend(timing.into_iter().map(|d| invalid(&d.path, &d.message)));
        if !errors.is_empty() {
            return Err(EngineError::Invalid(errors));
        }
        Ok(CheckedMission {
            persona: persona.to_owned(),
            title,
            goal: goal.to_owned(),
            first_due_ms: first,
            interval_ms: interval,
            now_ms: now,
        })
    }

    /// Schedules `mission` for the owner, the only one who schedules missions.
    ///
    /// # Errors
    /// [`EngineError::Invalid`] with one diagnostic per refused field (a persona the host does
    /// not run, an empty or too long goal or title, a refused timing), or when
    /// [`MAX_ACTIVE_MISSIONS`] are already active; nothing written.
    pub async fn create_mission(&self, mission: NewMission) -> Result<MissionItem, EngineError> {
        self.schedule_mission(mission, None).await
    }

    /// [`Engine::create_mission`] of what `proposal` proposed, settling it as accepted in the same
    /// transaction: a stop between the two never leaves it to be scheduled twice.
    pub async fn accept_mission(
        &self,
        mission: NewMission,
        proposal: &str,
    ) -> Result<MissionItem, EngineError> {
        self.schedule_mission(mission, Some(proposal.to_owned()))
            .await
    }

    async fn schedule_mission(
        &self,
        mission: NewMission,
        settles: Option<String>,
    ) -> Result<MissionItem, EngineError> {
        let checked = self.check_mission(&mission)?;
        let created = self
            .store
            .create_mission(
                NewMissionRow {
                    id: fresh_id("mission", self.clock.now()),
                    persona: checked.persona,
                    title: checked.title,
                    goal: checked.goal,
                    interval_ms: checked.interval_ms,
                    first_due: checked.first_due_ms,
                    created_at: checked.now_ms,
                    display: None,
                },
                MAX_ACTIVE_MISSIONS,
                settles,
            )
            .await?;
        let Some(created) = created else {
            return Err(EngineError::Invalid(vec![invalid(
                "",
                &format!("{MAX_ACTIVE_MISSIONS} missions are already active: stop one first"),
            )]));
        };
        self.missions.notify_one();
        Ok(created)
    }

    /// Stops mission `id`'s future firings. A task already started for it goes on.
    pub async fn stop_mission(&self, id: &str) -> Result<StopMission, EngineError> {
        let (outcome, mission) = self.store.stop_mission(id.to_owned()).await?;
        self.missions.notify_one();
        Ok(match (outcome, mission) {
            (Stopped::Done, Some(mission)) => StopMission::Stopped(mission),
            (Stopped::Refused, Some(mission)) => StopMission::NotActive(mission),
            _ => StopMission::Missing,
        })
    }

    /// The rendez-vous of extension `id`: name, paused, next due in milliseconds.
    pub fn meetings_of(&self, id: &str) -> Result<Vec<(String, bool, Option<i64>)>, EngineError> {
        Ok(self.store.meetings_of(id.to_owned())?)
    }

    /// Pauses or resumes a rendez-vous; `false` when there is none of that name.
    pub async fn pause_meeting(
        &self,
        id: &str,
        name: &str,
        paused: bool,
    ) -> Result<bool, EngineError> {
        let now = millis(self.clock.now());
        let found = self
            .store
            .pause_meeting(id.to_owned(), name.to_owned(), paused, now)
            .await?;
        self.missions.notify_one();
        Ok(found)
    }

    /// Missions, newest first (at most 200): the active ones, or all.
    pub fn missions(&self, active_only: bool) -> Result<Vec<MissionItem>, EngineError> {
        Ok(self.store.missions(active_only)?)
    }

    /// Claims the earliest firing due now, if any: the mission advanced and its task created,
    /// running under the firing's own lock for `lease`, in one transaction, before any model
    /// is called. A due firing whose previous task still runs is skipped, and one whose persona
    /// is paused is put off ([`Engine::pause_persona`]). The caller runs the
    /// turn and closes the task with [`Engine::close_delegated_task`] (`lock` as the session);
    /// one it never closes is failed at the next start
    /// ([`Engine::fail_interrupted_delegations`]).
    pub async fn claim_due_mission(
        &self,
        lease: Duration,
    ) -> Result<Option<ClaimedMission>, EngineError> {
        let now = self.clock.now();
        let task_id = fresh_id("task", now);
        let lock = format!("{MISSION_LOCK}{task_id}");
        let lease_ms = i64::try_from(lease.as_millis()).unwrap_or(i64::MAX);
        self.store.put_off_paused_missions(millis(now)).await?;
        let claim = || {
            self.store
                .claim_due_mission(millis(now), task_id.clone(), lock.clone(), lease_ms)
        };
        let claimed = match claim().await {
            // A pause committed between the two writes makes the start of the claimed task fail
            // and the whole claim roll back: the mission is put off, then the others are claimed.
            Err(_) if self.store.put_off_paused_missions(millis(now)).await? > 0 => claim().await?,
            claimed => claimed?,
        };
        Ok(claimed.map(|row| ClaimedMission {
            meeting: row.meeting,
            mission: row.mission,
            task_id: row.task_id,
            lock,
            generation: row.generation,
        }))
    }

    /// Waits until the next mission is due, a mission is created or stopped, or a minute
    /// passed, whichever comes first.
    pub async fn wait_for_missions(&self) {
        let next = self.store.next_mission_due().unwrap_or_else(|error| {
            tracing::error!(%error, "reading the next mission failed");
            None
        });
        self.sleep_until_due(next, self.missions.notified()).await;
    }
}

#[cfg(test)]
mod tests;
