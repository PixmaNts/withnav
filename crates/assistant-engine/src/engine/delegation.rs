//! A task tracking one turn a persona runs for another: the Coordinator delegates a goal, the
//! host runs the assigned persona's turn now and records how it ended. The task is created as
//! any persona's task, started under the turn's session as its lock, and closed with the
//! kanban's own transitions: the assigned persona finishes or blocks it, the system fails it,
//! its creator cancels it.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use assistant_api::web::{TaskDetail, TaskItem};
use assistant_core::kanban::{Actor, Creator, TaskState};
use serde_json::json;

use super::tasks::{ID_ATTEMPTS, task_id};
use super::{Engine, EngineError, NewTask};
use crate::kanban::UpdateResult;
use crate::store::kanban::{
    AGENT_LOCK, AgentRecord, AutoTaskBounds, AutoTaskClaim, DelegationClose, DelegationStart,
    OWNER_TASK_LOCK,
};

/// Work to give an outside agent, as a task of the persona that entrusts it.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentTask {
    pub title: String,
    pub goal: String,
    pub agent_id: String,
    pub agent_name: String,
    pub mode_wanted: String,
}

/// What entrusting work to an agent did.
#[derive(Clone, Debug, PartialEq)]
pub enum AgentStart {
    /// The task runs; `lock` and its generation are named again to renew and close it.
    Started {
        lock: String,
        task: Box<DelegatedTask>,
    },
    /// The agent already works on this task: nothing was written.
    Busy(String),
}

/// How an agent's work ended, as its task records it. `result` holds what the agent said.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentEnd {
    /// `Done`, `Failure` or `Cancelled`.
    pub state: TaskState,
    pub result: serde_json::Value,
    pub mode: Option<String>,
    pub version: Option<String>,
}

/// A delegated task, running under its turn's session.
#[derive(Clone, Debug, PartialEq)]
pub struct DelegatedTask {
    pub task: TaskDetail,
    /// The generation of the lock the task is running under; closing it names it again.
    pub generation: u64,
}

/// One persona's own automatic-start limits. Each unset field inherits the default passed
/// with the [`AutoTaskLimits`]; a set field overrides that bound for this persona alone.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PersonaAutoTaskLimits {
    /// Maximum automatic tasks this persona runs at once; `None` inherits the default.
    pub concurrent: Option<usize>,
    /// Maximum automatic starts this persona records in one UTC hour; `None` inherits the default.
    pub per_hour: Option<usize>,
}

/// The automatic-start bounds the board applies: shared defaults, the global ceiling across
/// personas, and optional per-persona overrides of the concurrent and UTC-hour bounds.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AutoTaskLimits {
    /// Concurrent automatic tasks per persona when it sets no override.
    pub per_persona: usize,
    /// Concurrent automatic tasks across every persona, overrides included.
    pub total: usize,
    /// Automatic starts per persona in one UTC hour when it sets no override.
    pub per_hour: usize,
    /// Per-persona overrides; an absent persona inherits both shared defaults.
    pub personas: BTreeMap<String, PersonaAutoTaskLimits>,
}

/// The automatic-start limits resolved for one persona: its overrides where set, the shared
/// defaults otherwise. Claims and status resolve through [`AutoTaskLimits::resolve`] so they
/// cannot disagree about a persona's bounds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ResolvedAutoTaskLimits {
    /// Maximum automatic tasks this persona runs at once.
    pub concurrent: usize,
    /// Maximum automatic starts this persona records in one UTC hour.
    pub per_hour: usize,
}

impl AutoTaskLimits {
    /// The bounds for `persona`: each field its override where set, the shared default otherwise.
    pub fn resolve(&self, persona: &str) -> ResolvedAutoTaskLimits {
        let overrides = self.personas.get(persona).copied().unwrap_or_default();
        ResolvedAutoTaskLimits {
            concurrent: overrides.concurrent.unwrap_or(self.per_persona),
            per_hour: overrides.per_hour.unwrap_or(self.per_hour),
        }
    }

    /// Resolved `(concurrent, per_hour)` bounds by persona id, one entry per distinct
    /// persona in `personas`, as the store claim takes them.
    fn resolved_personas(&self, personas: &[String]) -> BTreeMap<String, (usize, usize)> {
        personas
            .iter()
            .map(|persona| {
                let limits = self.resolve(persona);
                (persona.clone(), (limits.concurrent, limits.per_hour))
            })
            .collect()
    }
}

/// Why the automatic-start bounds hold a persona's work. The codes match the board's wait
/// reasons; the host reports other reasons (`paused`, `switched_off`, task eligibility) first.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AutoTaskWaitReason {
    /// The global ceiling across personas is reached.
    TotalBound,
    /// The persona already runs its resolved concurrent automatic tasks.
    PersonaBusy,
    /// The persona recorded its resolved automatic starts in the current UTC hour.
    HourlyBound,
}

impl AutoTaskWaitReason {
    /// The wait reason code the board shows for a held task.
    pub const fn code(self) -> &'static str {
        match self {
            Self::TotalBound => "total_bound",
            Self::PersonaBusy => "persona_busy",
            Self::HourlyBound => "hourly_bound",
        }
    }
}

/// Automatic-task counts read in one transaction, for the host's status and hold reasons.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AutoTaskCounts {
    /// Tasks running under an automatic lock across every persona.
    pub total_running: usize,
    /// Counts by persona id; a persona with none is absent.
    pub personas: BTreeMap<String, PersonaAutoTaskCounts>,
}

impl AutoTaskCounts {
    /// Why the automatic-start bounds hold `persona` right now, or `None` when they allow
    /// another start. Checked in the claim's order: global ceiling, the persona's resolved
    /// concurrent bound, then its resolved UTC-hour bound.
    pub fn wait_reason(
        &self,
        persona: &str,
        limits: &AutoTaskLimits,
    ) -> Option<AutoTaskWaitReason> {
        if self.total_running >= limits.total {
            return Some(AutoTaskWaitReason::TotalBound);
        }
        let resolved = limits.resolve(persona);
        let counts = self.personas.get(persona);
        let running = counts.map_or(0, |counts| counts.running);
        if running >= resolved.concurrent {
            return Some(AutoTaskWaitReason::PersonaBusy);
        }
        let started_this_hour = counts.map_or(0, |counts| counts.started_this_hour);
        if started_this_hour >= resolved.per_hour {
            return Some(AutoTaskWaitReason::HourlyBound);
        }
        None
    }
}

/// One persona's automatic-task counts and engine pause state.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PersonaAutoTaskCounts {
    /// Automatic tasks running for this persona now.
    pub running: usize,
    /// Automatic starts recorded for this persona in the current UTC hour.
    pub started_this_hour: usize,
    /// The engine's persona row is paused.
    pub paused: bool,
}

/// How a delegated turn ended. `evidence` lists what the turn did (its conversation, the
/// tools it ran), stored on the task as written.
#[derive(Clone, Debug, PartialEq)]
pub enum DelegationEnd {
    /// The turn answered: the assigned persona finishes the task with `answer`.
    Done {
        answer: String,
        evidence: Vec<String>,
    },
    /// The turn needed the owner (a permission, a question): the assigned persona blocks the
    /// task with `reason`, which says what to do.
    Blocked {
        reason: String,
        evidence: Vec<String>,
    },
    /// The turn failed or ran out of time: the system fails the task.
    Failed {
        reason: String,
        evidence: Vec<String>,
    },
    /// The delegating call was cancelled: its creator cancels the task.
    Cancelled {
        reason: String,
        evidence: Vec<String>,
    },
}

/// What a task's turn is failed with when its lock expired past the margin without an
/// outcome recorded.
const TURN_ENDED_UNRECORDED: &str = "the task's turn ended without recording an outcome";

/// What a task a host stopped during its turn is failed with.
const INTERRUPTED: &str = "Bosco stopped before the delegated turn ended";

/// A tool result observed by the delegated turn's host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttemptCallOutcome {
    Ok,
    Error,
    Interrupted,
    NotStarted,
}

impl Engine {
    /// Record the call before allowing it to run. False means it must not run.
    pub async fn record_attempt_call_dispatched(
        &self,
        task: &str,
        generation: u64,
        call_id: &str,
        tool: &str,
        read_only: bool,
    ) -> Result<bool, EngineError> {
        self.store
            .record_attempt_call_dispatched(
                task.into(),
                generation,
                call_id.into(),
                tool.into(),
                read_only,
                self.clock_now_ms()?,
            )
            .await
            .map_err(Into::into)
    }

    /// Keep the first observed result of an already recorded call.
    pub async fn settle_attempt_call(
        &self,
        task: &str,
        generation: u64,
        call_id: &str,
        outcome: AttemptCallOutcome,
    ) -> Result<(), EngineError> {
        let outcome = match outcome {
            AttemptCallOutcome::Ok => "ok",
            AttemptCallOutcome::Error => "error",
            AttemptCallOutcome::Interrupted => "interrupted",
            AttemptCallOutcome::NotStarted => "not_started",
        };
        self.store
            .settle_attempt_call(
                task.into(),
                generation,
                call_id.into(),
                outcome,
                self.clock_now_ms()?,
            )
            .await
            .map_err(Into::into)
    }

    /// Record the conversation before sending the delegated turn. Returns false if
    /// the task no longer holds the claim or the attempt was already opened.
    pub async fn open_delegation_attempt(
        &self,
        task: &str,
        generation: u64,
        lock: &str,
        conversation: &str,
    ) -> Result<bool, EngineError> {
        Ok(self
            .store
            .open_delegation_attempt(
                task.into(),
                generation,
                lock.into(),
                conversation.into(),
                self.clock_now_ms()?,
            )
            .await?)
    }
    /// Claims the existing ordinary `todo` task, whoever created it, under a turn fence. The
    /// serving host has authenticated the owner and checked the target service before calling
    /// this.
    pub async fn claim_owner_task(
        &self,
        id: &str,
        revision: u64,
        persona: &str,
        attempt: &str,
        lease: Duration,
    ) -> Result<Option<(String, DelegatedTask)>, EngineError> {
        let lock = format!("{OWNER_TASK_LOCK}{attempt}");
        let Some(generation) = self
            .store
            .claim_owner_task(
                id.into(),
                revision,
                persona.into(),
                lock.clone(),
                i64::try_from(lease.as_millis()).unwrap_or(i64::MAX),
                self.clock.clone(),
            )
            .await?
        else {
            return Ok(None);
        };
        let task = self
            .task(id)?
            .ok_or_else(|| EngineError::Store("a started task could not be read back".into()))?;
        Ok(Some((lock, DelegatedTask { task, generation })))
    }

    /// Claims the failed ordinary task `id` at `revision` for the owner's confirmed relaunch,
    /// under the same manual turn fence as [`Engine::claim_owner_task`], moving it directly from
    /// failure to running. The store verifies the task identity, failure state, revision, persona
    /// assignment, required rights, predecessors and pause state in the same transaction that
    /// takes the lock. A task that is not eligible, or changed since `revision`, returns `None`
    /// with nothing written; an automatic dispatcher never claims a failed task.
    pub async fn relaunch_owner_task(
        &self,
        id: &str,
        revision: u64,
        persona: &str,
        attempt: &str,
        lease: Duration,
    ) -> Result<Option<(String, DelegatedTask)>, EngineError> {
        let lock = format!("{OWNER_TASK_LOCK}{attempt}");
        let Some(generation) = self
            .store
            .claim_owner_relaunch(
                id.into(),
                revision,
                persona.into(),
                lock.clone(),
                i64::try_from(lease.as_millis()).unwrap_or(i64::MAX),
                self.clock.clone(),
            )
            .await?
        else {
            return Ok(None);
        };
        let task = self
            .task(id)?
            .ok_or_else(|| EngineError::Store("a relaunched task could not be read back".into()))?;
        Ok(Some((lock, DelegatedTask { task, generation })))
    }

    /// Reads the automatic-task counts and pause states the host shows: tasks running under an
    /// automatic lock in total and per persona, and per persona the automatic starts recorded
    /// in `dispatcher_usage` for the current UTC hour, all in one read transaction.
    pub fn auto_task_counts(&self) -> Result<AutoTaskCounts, EngineError> {
        let now = self.clock_now_ms()?;
        let bucket = crate::store::kanban::auto_task_usage_bucket(now);
        let read = self.store.auto_task_counts(bucket)?;
        let mut personas: BTreeMap<String, PersonaAutoTaskCounts> = BTreeMap::new();
        for (persona, running) in read.running {
            personas.entry(persona).or_default().running = running;
        }
        for (persona, started) in read.started_this_hour {
            personas.entry(persona).or_default().started_this_hour = started;
        }
        for persona in read.paused {
            personas.entry(persona).or_default().paused = true;
        }
        Ok(AutoTaskCounts {
            total_running: read.total_running,
            personas,
        })
    }

    /// The ended tasks whose creation asked for their result on Telegram: the `limit` newest
    /// created and the `limit` whose last attempt ended last, each with that attempt's lock
    /// generation.
    pub fn asked_results(&self, limit: u32) -> Result<Vec<(TaskItem, u64)>, EngineError> {
        Ok(self.store.asked_results(limit)?)
    }

    /// Starts at most one automatic task among `personas` within the bounds `per_persona`,
    /// `total` and `per_hour`, and returns its lock with the started task. The host passes the
    /// personas served now whose definition has automatic tasks on.
    ///
    /// # Errors
    /// [`EngineError::Store`] when the store cannot claim or read the task back.
    pub async fn claim_auto_task(
        &self,
        personas: &[String],
        per_persona: usize,
        total: usize,
        per_hour: usize,
        attempt: &str,
        lease: Duration,
    ) -> Result<Option<(String, DelegatedTask)>, EngineError> {
        let limits = AutoTaskLimits {
            per_persona,
            total,
            per_hour,
            personas: BTreeMap::new(),
        };
        self.claim_auto_task_with_limits(personas, &limits, attempt, lease)
            .await
    }

    /// [`Engine::claim_auto_task`] with shared defaults and optional per-persona overrides of
    /// the concurrent and UTC-hour bounds. The global `total` ceiling applies across personas
    /// regardless of overrides, and each persona's limits resolve through
    /// [`AutoTaskLimits::resolve`], the same bounds [`AutoTaskCounts::wait_reason`] reports.
    ///
    /// # Errors
    /// [`EngineError::Store`] when the store cannot claim or read the task back.
    pub async fn claim_auto_task_with_limits(
        &self,
        personas: &[String],
        limits: &AutoTaskLimits,
        attempt: &str,
        lease: Duration,
    ) -> Result<Option<(String, DelegatedTask)>, EngineError> {
        let lease_ms = i64::try_from(lease.as_millis()).unwrap_or(i64::MAX);
        let Some(AutoTaskClaim {
            task_id,
            lock,
            generation,
            persona,
        }) = self
            .store
            .claim_auto_task(
                AutoTaskBounds {
                    total: limits.total,
                    personas: limits.resolved_personas(personas),
                },
                attempt.to_owned(),
                lease_ms,
                self.clock.clone(),
            )
            .await?
        else {
            return Ok(None);
        };
        let task = self
            .task(&task_id)?
            .ok_or_else(|| EngineError::Store("a started task could not be read back".into()))?;
        if task.item.assignee.id.as_deref() != Some(persona.as_str()) {
            return Err(EngineError::Store(
                "a started task is not assigned to the claimed persona".into(),
            ));
        }
        Ok(Some((lock, DelegatedTask { task, generation })))
    }

    /// Creates `task` as persona `creator`'s, assigned to the persona that runs it, and starts
    /// it under `session_id`'s lock for `lease`, in one store transaction.
    ///
    /// # Errors
    /// [`EngineError::Invalid`] for a field [`Engine::create_task`] refuses, or an assignee the
    /// owner paused; nothing written.
    pub async fn start_delegated_task(
        &self,
        creator: &str,
        task: NewTask,
        session_id: &str,
        lease: Duration,
        now: SystemTime,
    ) -> Result<DelegatedTask, EngineError> {
        if !task.assignee.starts_with("persona:") {
            return Err(EngineError::Invalid(vec![super::tasks::invalid(
                "assignee",
                "a delegated task is assigned to a persona",
            )]));
        }
        Self::check_creator(creator)?;
        let creator = Creator::Persona(creator.to_owned());
        let fields = self.checked_new_task(task, Vec::new(), now)?;
        match self
            .create_started(&creator, &fields, session_id, lease, None, now)
            .await?
        {
            Ok(task) => Ok(task),
            Err(_) => Err(EngineError::Store("no agent was named".into())),
        }
    }

    /// Inserts and starts a checked task under `session_id`'s lock, in one store transaction,
    /// drawing another id when one is taken. The inner error is the task `agent` already runs.
    async fn create_started(
        &self,
        creator: &Creator,
        fields: &super::tasks::NewTaskFields,
        session_id: &str,
        lease: Duration,
        agent: Option<AgentRecord>,
        now: SystemTime,
    ) -> Result<Result<DelegatedTask, String>, EngineError> {
        let lease_ms = i64::try_from(lease.as_millis()).unwrap_or(i64::MAX);
        for _ in 0..ID_ATTEMPTS {
            let id = task_id(now);
            let input = Self::create_input(creator, fields, id.clone());
            match self
                .store
                .create_delegated_task(
                    input,
                    session_id.to_owned(),
                    lease_ms,
                    agent.clone(),
                    self.clock.clone(),
                )
                .await?
            {
                DelegationStart::Started(generation) => {
                    let task = self.task(&id)?.ok_or_else(|| {
                        EngineError::Store("a started task could not be read back".into())
                    })?;
                    return Ok(Ok(DelegatedTask { task, generation }));
                }
                DelegationStart::DuplicateId => continue,
                DelegationStart::AgentBusy(task) => return Ok(Err(task)),
                DelegationStart::Refused(result) => {
                    return Err(EngineError::Store(format!(
                        "the task store refused a checked task: {result:?}"
                    )));
                }
                DelegationStart::PersonaPaused => {
                    return Err(EngineError::Invalid(vec![super::tasks::invalid(
                        "assignee",
                        "this persona is paused by the owner: nothing starts for it until it is resumed",
                    )]));
                }
                DelegationStart::NotStarted => {
                    return Err(EngineError::Store(
                        "a created task could not be started".into(),
                    ));
                }
            }
        }
        Err(EngineError::Store("no free task id".into()))
    }

    /// Creates the task of work given to an outside agent, assigned to `persona` who gives it,
    /// and starts it under a lock of its own for `lease`, in one store transaction that also
    /// refuses a second running work of the same agent.
    ///
    /// # Errors
    /// [`EngineError::Invalid`] for a field [`Engine::create_task`] refuses, or a persona the
    /// owner paused; nothing written.
    pub async fn start_agent_task(
        &self,
        persona: &str,
        work: AgentTask,
        attempt: &str,
        lease: Duration,
        now: SystemTime,
    ) -> Result<AgentStart, EngineError> {
        Self::check_creator(persona)?;
        let creator = Creator::Persona(persona.to_owned());
        let fields = self.checked_new_task(
            NewTask {
                title: work.title,
                description: work.goal,
                category: "agent".into(),
                due_at: None,
                assignee: format!("persona:{persona}"),
                result_request: false,
            },
            Vec::new(),
            now,
        )?;
        let lock = format!("{AGENT_LOCK}{attempt}");
        let record = AgentRecord {
            id: work.agent_id,
            name: work.agent_name,
            mode_wanted: work.mode_wanted,
        };
        let started = self
            .create_started(&creator, &fields, &lock, lease, Some(record), now)
            .await?;
        Ok(match started {
            Ok(task) => {
                self.notify_board_changed();
                AgentStart::Started {
                    lock,
                    task: Box::new(task),
                }
            }
            Err(busy) => AgentStart::Busy(busy),
        })
    }

    /// Keeps a running task's lock for `lease` more, for work that outlives any fixed lease.
    /// False when `lock` no longer holds it: its worker must stop.
    pub async fn renew_task_lock(
        &self,
        task_id: &str,
        lock: &str,
        generation: u64,
        lease: Duration,
    ) -> Result<bool, EngineError> {
        Ok(self
            .store
            .renew_delegation_lock(
                task_id.into(),
                lock.into(),
                generation,
                i64::try_from(lease.as_millis()).unwrap_or(i64::MAX),
                self.clock.clone(),
            )
            .await?)
    }

    /// Records how an agent's work ended, if `lock` still holds the task at `generation`.
    /// False when it no longer does: nothing is written then.
    pub async fn close_agent_task(
        &self,
        task_id: &str,
        lock: &str,
        generation: u64,
        end: AgentEnd,
    ) -> Result<bool, EngineError> {
        let target = end.state;
        let actor = match target {
            TaskState::Done => Actor::AssignedPersona,
            TaskState::Cancelled => Actor::Creator,
            _ => Actor::System,
        };
        let closed = self
            .store
            .close_delegation(DelegationClose {
                task_id: task_id.to_owned(),
                session_id: lock.to_owned(),
                generation,
                target,
                actor,
                result: Some(end.result),
                evidence: Vec::new(),
                block_reason: None,
                agent_seen: Some((end.mode, end.version)),
                now: self.clock_now_ms()?,
            })
            .await?;
        let applied = matches!(closed, UpdateResult::Applied { .. });
        if applied {
            self.notify_board_changed();
        }
        Ok(applied)
    }

    /// Fails every delegated task left running by a host that stopped during its turn, with a
    /// reason saying so, and returns how many. A delegation lives only inside its host's tool
    /// call and the engine is opened by one process at a time, so the host calls this once
    /// it opened the engine and before it serves: no delegation of its own runs yet, and none
    /// of a previous process can still finish. Nothing is run again.
    pub async fn fail_interrupted_delegations(&self) -> Result<usize, EngineError> {
        let failed = self
            .store
            .fail_interrupted_delegations(INTERRUPTED.into(), self.clock_now_ms()?)
            .await?;
        if failed > 0 {
            self.notify_board_changed();
        }
        Ok(failed)
    }

    /// Fails every running ordinary task under a delegation lock whose lock expired more than
    /// `margin` ago, with the result saying its turn ended without recording an outcome, and
    /// returns how many. A turn cannot outlive its lock plus `margin`, so such a task has lost
    /// its worker; nothing is run again.
    pub async fn fail_expired_delegations(&self, margin: Duration) -> Result<usize, EngineError> {
        self.fail_expired_delegations_except(margin, Vec::new())
            .await
    }

    /// [`Engine::fail_expired_delegations`], leaving the tasks `alive`: their worker runs in
    /// this process, so an expired lock only means the machine slept past it.
    pub async fn fail_expired_delegations_except(
        &self,
        margin: Duration,
        alive: Vec<String>,
    ) -> Result<usize, EngineError> {
        let margin_ms = i64::try_from(margin.as_millis()).unwrap_or(i64::MAX);
        let failed = self
            .store
            .fail_expired_delegations(
                TURN_ENDED_UNRECORDED.into(),
                margin_ms,
                alive,
                self.clock.clone(),
            )
            .await?;
        if failed > 0 {
            self.notify_board_changed();
        }
        Ok(failed)
    }

    /// Records `end` on the delegated task `task_id`, if `session_id` still holds its lock at
    /// `generation`. `None` when it no longer does (its lock expired and it was failed since):
    /// nothing is written then.
    pub async fn close_delegated_task(
        &self,
        task_id: &str,
        session_id: &str,
        generation: u64,
        end: DelegationEnd,
    ) -> Result<Option<TaskDetail>, EngineError> {
        let (target, actor, result, block_reason, evidence) = match end {
            DelegationEnd::Done { answer, evidence } => (
                TaskState::Done,
                Actor::AssignedPersona,
                Some(json!({"answer": answer})),
                None,
                evidence,
            ),
            DelegationEnd::Blocked { reason, evidence } => (
                TaskState::Blocked,
                Actor::AssignedPersona,
                None,
                Some(reason),
                evidence,
            ),
            DelegationEnd::Failed { reason, evidence } => (
                TaskState::Failure,
                Actor::System,
                Some(json!({"error": reason})),
                None,
                evidence,
            ),
            DelegationEnd::Cancelled { reason, evidence } => (
                TaskState::Cancelled,
                Actor::Creator,
                Some(json!({"error": reason})),
                None,
                evidence,
            ),
        };
        let closed = self
            .store
            .close_delegation(DelegationClose {
                task_id: task_id.to_owned(),
                session_id: session_id.to_owned(),
                generation,
                target,
                actor,
                result,
                evidence,
                block_reason,
                agent_seen: None,
                now: self.clock_now_ms()?,
            })
            .await?;
        match closed {
            UpdateResult::Applied { .. } => {
                self.notify_board_changed();
                Ok(self.task(task_id)?)
            }
            _ => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests;
