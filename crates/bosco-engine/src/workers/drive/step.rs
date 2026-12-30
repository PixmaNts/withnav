//! One step of a driven run: what running it reads, what it came to and which kind it is.

use super::super::failure::FailureCode;
use super::agent::agent_step;
use super::compute::{decide_step, transform_step};
use super::ending::Stop;
use super::local;
use super::reading::{Origin, Reading};
use super::tool::tool_step;
use super::waits::{ask_step, call_step, wait_until};
use super::{Driven, HostPorts, LEASE_MARGIN_MS, run_error};
use crate::engine::EngineError;
use crate::kanban::{CreateTask, TaskStepUpdate};
use crate::ports::clock::Clock;
use crate::run::{ClaimToken, RunError, RunPosition};
use crate::store::Store;
use crate::store::checkpoint::NodeOutput;
use crate::store::definitions::{Handed, other_reader, other_reader_words};
use crate::store::drive::Pinned;
use crate::store::runs::FinishOutcome;
use crate::store::seen::SeenOperation;
use bosco_core::definitions::workflow::{self as definition, StepKind, Task, Workflow};
use serde_json::Value;
use std::sync::Arc;
use std::time::Instant;

/// What a step came to. The driver's turn alone commits it, records it or stops the run with it.
pub(super) enum StepEnd<'a> {
    /// The step's work, to commit with the run's next position.
    Done {
        done: Box<StepDone>,
        next: Option<&'a str>,
        iteration: i64,
    },
    /// The step committed its result and the run's next position itself (a tool call).
    Recorded(Value),
    /// The run goes no further from here.
    Stop(Stop),
}

impl<'a> StepEnd<'a> {
    pub(super) fn result(result: Value, next: Option<&'a str>, iteration: i64) -> Self {
        Self::of(Some(StepDone::result(result)), next, iteration)
    }

    /// A step without work to commit could not run: the run fails there.
    pub(super) fn of(done: Option<StepDone>, next: Option<&'a str>, iteration: i64) -> Self {
        match done {
            Some(done) => Self::Done {
                done: Box::new(done),
                next,
                iteration,
            },
            None => Self::ended(FinishOutcome::Failed),
        }
    }

    pub(super) fn ended(outcome: FinishOutcome) -> Self {
        Self::Stop(Stop::Finish(outcome))
    }

    pub(super) fn coded(code: FailureCode, started: Instant) -> Self {
        Self::Stop(Stop::Fail { code, started })
    }

    pub(super) fn unfit(reason: String, started: Instant) -> Self {
        Self::Stop(Stop::unfit(reason, started))
    }

    pub(super) const fn held() -> Self {
        Self::Stop(Stop::Held)
    }

    pub(super) const fn left(driven: Driven) -> Self {
        Self::Stop(Stop::Left(driven))
    }
}

/// The step a run is at, with what running it reads. `'d` is the run's definition, which the
/// step's end outlives.
pub(super) struct Step<'a, 'd> {
    pub(super) store: &'a Store,
    pub(super) token: &'a ClaimToken,
    pub(super) clock: &'a Arc<dyn Clock>,
    pub(super) ports: &'a HostPorts,
    pub(super) origin: &'a Origin<'a>,
    pub(super) reading: &'a Reading,
    pub(super) at: &'a RunPosition,
    /// The step as the run's version writes it.
    pub(super) node: &'d definition::Step,
    /// The run's version may send its questions to Telegram.
    pub(super) ask_on_telegram: bool,
    /// Where the run goes after the step when nothing sends it elsewhere.
    pub(super) then: Option<&'d str>,
    pub(super) started: Instant,
}

impl<'d> Step<'_, 'd> {
    pub(super) fn iteration(&self) -> i64 {
        self.at.iteration
    }

    pub(super) fn now(&self) -> Result<i64, EngineError> {
        crate::run::clock_ms(self.clock.as_ref()).map_err(run_error)
    }

    pub(super) fn done(&self, result: Value) -> StepEnd<'d> {
        self.goes(self.then, result)
    }

    pub(super) fn goes(&self, next: Option<&'d str>, result: Value) -> StepEnd<'d> {
        StepEnd::result(result, next, self.iteration())
    }

    pub(super) fn coded(&self, code: FailureCode) -> StepEnd<'d> {
        StepEnd::coded(code, self.started)
    }

    /// Whether the run may still go on at this step, asked again before and after it reaches
    /// outside.
    pub(super) fn pinned(&self, now: i64) -> Result<Pinned, EngineError> {
        Ok(self.store.pinned_at(
            self.token.run_id().to_owned(),
            self.token.owner().to_owned(),
            self.token.generation(),
            self.at.next_node.clone(),
            self.at.iteration,
            now,
        )?)
    }
}

/// How long a call made at `now` may take before the claim expiring at `expires_at` is at risk.
pub(super) fn lease_left(expires_at: i64, now: i64) -> i64 {
    expires_at
        .saturating_sub(now)
        .saturating_sub(LEASE_MARGIN_MS)
}

/// Renew the run's claim for `lease_ms`: its new expiry, or `None` when the claim is lost.
pub(super) async fn renewed(
    store: &Store,
    token: &ClaimToken,
    clock: &Arc<dyn Clock>,
    lease_ms: i64,
) -> Result<Option<i64>, EngineError> {
    match store
        .renew_claim(token.clone(), lease_ms, clock.clone())
        .await
    {
        Ok(expiry) => Ok(Some(expiry)),
        Err(RunError::StaleClaim) => Ok(None),
        Err(error) => Err(run_error(error)),
    }
}

/// What a step did, ready for its checkpoint.
pub(super) struct StepDone {
    pub(super) result: Value,
    pub(super) outputs: Vec<NodeOutput>,
    pub(super) task: Option<CreateTask>,
    pub(super) task_update: Option<TaskStepUpdate>,
    pub(super) seen: Option<SeenOperation>,
}

impl StepDone {
    /// A step whose whole effect is its own result: an output, a branch, a decision, a loop.
    pub(super) fn result(result: Value) -> Self {
        Self {
            result,
            outputs: Vec::new(),
            task: None,
            task_update: None,
            seen: None,
        }
    }
}

/// Run the step the run is at and say what it came to.
pub(super) async fn take_step<'d>(
    step: &Step<'_, 'd>,
    steps: &'d [definition::Step],
    loop_step: Option<&'d definition::Step>,
    expires_at: &mut i64,
) -> Result<StepEnd<'d>, EngineError> {
    if let Some(reason) = other_model(step)? {
        return Ok(StepEnd::unfit(reason, step.started));
    }
    Ok(match &step.node.kind {
        StepKind::Tool(tool) => tool_step(step, tool, steps, loop_step, *expires_at).await?,
        StepKind::Agent(agent) => agent_step(step, agent, expires_at).await?,
        StepKind::Ask(ask) => ask_step(step, ask).await?,
        StepKind::Schedule(schedule) => wait_until(step, schedule).await?,
        StepKind::Call(call) => call_step(step, call).await?,
        StepKind::Transform(transform) => transform_step(step, transform).await,
        StepKind::Decide(decide) => decide_step(step, decide, expires_at).await?,
        // The rest read and write the home alone: nothing they do leaves it.
        StepKind::Loop(repeat) => local::start_loop(step, repeat),
        StepKind::FindTasks(find) => local::find_and_route(step, find),
        StepKind::Task(Task::Find(find)) => local::find_one_task(step, find),
        StepKind::Task(Task::Create(create)) => local::create_task(step, create),
        StepKind::Task(Task::Update(update)) => local::move_task(step, update),
        StepKind::Seen(seen) => local::remember_key(step, seen),
        StepKind::If(branch) => local::take_branch(step, branch),
        StepKind::Output(writes) => local::write_outputs(step, writes),
    })
}

/// Why the step would hand the run's data to another model than the one a persona keeps to.
/// Whoever's data this run carries, its own persona's or a caller's, no step does: calls
/// admitted and versions approved before included.
fn other_model(step: &Step<'_, '_>) -> Result<Option<String>, EngineError> {
    let Some(agents) = step.ports.agents.as_deref().filter(|_| {
        matches!(
            step.node.kind,
            StepKind::Agent(_) | StepKind::Decide(_) | StepKind::Call(_) | StepKind::Task(_)
        )
    }) else {
        return Ok(None);
    };
    let mut carried = step.store.callers_of(step.token.run_id().to_owned())?;
    carried.push(step.origin.persona.to_owned());
    let handed = Handed {
        workflow: step.origin.workflow_id,
        persona: step.origin.persona,
        steps: std::slice::from_ref(step.node),
    };
    let callees = step
        .store
        .active_workflows()?
        .iter()
        .filter_map(|found| Workflow::read(found).ok())
        .map(|found| (found.id.clone(), found))
        .collect();
    Ok(carried.iter().find_map(|persona| {
        let only = agents.only_model(persona)?;
        let (_, model) = other_reader(handed, persona, &only, &callees, &|persona| {
            agents.kept_to(persona)
        })?;
        Some(other_reader_words(persona, &only, &model))
    }))
}
