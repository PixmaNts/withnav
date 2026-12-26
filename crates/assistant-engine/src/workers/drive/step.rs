//! One step of a driven run: what running it reads, what it came to and which kind it is.

use super::super::failure::FailureCode;
use super::agent::agent_step;
use super::compute::{decide_step, transform_step};
use super::ending::Ending;
use super::local::local_step;
use super::reading::{Origin, Reading};
use super::tool::tool_step;
use super::waits::{ask_step, call_step, wait_until};
use super::{Driven, HostPorts, run_error};
use crate::cards::CardRules;
use crate::engine::EngineError;
use crate::kanban::TaskStepUpdate;
use crate::ports::clock::Clock;
use crate::run::{ClaimToken, RunPosition};
use crate::store::Store;
use crate::store::checkpoint::{NodeOutput, NodeTask};
use crate::store::definitions::{other_reader, other_reader_words};
use crate::store::drive::Pinned;
use crate::store::runs::FinishOutcome;
use crate::store::seen::SeenOperation;
use serde_json::Value;
use std::sync::Arc;
use std::time::Instant;

/// What a step came to. [`super::drive`] alone commits it, records it or ends the run with it.
pub(super) enum StepEnd<'a> {
    /// The step's work, to commit with the run's next position.
    Done {
        done: Box<StepDone>,
        next: Option<&'a str>,
        iteration: u64,
    },
    /// The step committed its result and the run's next position itself (a tool call).
    Recorded(Value),
    /// The run goes no further from here.
    Stop(Stop),
}

/// Why a driven run takes no further step.
pub(super) enum Stop {
    End(Ending),
    /// The workflow's persona is paused: the run goes back to the queue at this step.
    Held,
    /// A tool call of unknown outcome stopped the run, in the transaction that recorded it:
    /// nothing is left to write.
    EndedByCall,
    /// The driver leaves the run as it stands: parked, another's now, or held by a test.
    Left(Driven),
}

impl<'a> StepEnd<'a> {
    pub(super) fn result(result: Value, next: Option<&'a str>, iteration: u64) -> Self {
        Self::of(Some(StepDone::result(result)), next, iteration)
    }

    /// A step without work to commit could not run: the run fails there.
    pub(super) fn of(done: Option<StepDone>, next: Option<&'a str>, iteration: u64) -> Self {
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
        Self::Stop(Stop::End(Ending::Outcome(outcome)))
    }

    pub(super) fn coded(code: FailureCode, started: Instant) -> Self {
        Self::Stop(Stop::End(Ending::Coded { code, started }))
    }

    pub(super) fn unfit(reason: String, started: Instant) -> Self {
        Self::Stop(Stop::End(Ending::unfit(reason, started)))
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
    pub(super) value: &'d Value,
    /// Where the run goes after the step when nothing sends it elsewhere.
    pub(super) then: Option<&'d str>,
    pub(super) started: Instant,
}

impl<'d> Step<'_, 'd> {
    pub(super) fn iteration(&self) -> u64 {
        u64::try_from(self.at.iteration).unwrap_or_default()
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
            self.token.stored_generation().map_err(run_error)?,
            self.at.next_node.clone(),
            self.at.iteration,
            now,
        )?)
    }
}

/// What a step did, ready for its checkpoint.
pub(super) struct StepDone {
    pub(super) result: Value,
    pub(super) outputs: Vec<NodeOutput>,
    pub(super) task: Option<NodeTask>,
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
    rules: &CardRules,
    steps: &'d Value,
    loop_step: Option<&'d Value>,
    expires_at: &mut i64,
) -> Result<StepEnd<'d>, EngineError> {
    let value = step.value;
    if let Some(tool) = value.get("tool") {
        return tool_step(step, tool, steps, loop_step, *expires_at).await;
    }
    if let Some(reason) = other_model(step)? {
        return Ok(StepEnd::unfit(reason, step.started));
    }
    Ok(if let Some(agent) = value.get("agent") {
        agent_step(step, agent, expires_at).await?
    } else if let Some(ask) = value.get("ask") {
        ask_step(step, ask, rules).await?
    } else if let Some(schedule) = value.get("schedule") {
        wait_until(step, schedule).await?
    } else if let Some(call) = value.get("call") {
        call_step(step, call).await?
    } else if let Some(transform) = value.get("transform") {
        transform_step(step, transform).await
    } else if let Some(decide) = value.get("decide") {
        decide_step(step, decide, expires_at).await?
    } else {
        local_step(step)
    })
}

/// Why the step would hand the run's data to another model than the one a persona keeps to.
/// Whoever's data this run carries, its own persona's or a caller's, no step does: calls
/// admitted and versions approved before included.
fn other_model(step: &Step<'_, '_>) -> Result<Option<String>, EngineError> {
    let Some(agents) = step.ports.agents.as_deref().filter(|_| {
        ["agent", "decide", "call", "task"]
            .iter()
            .any(|kind| step.value.get(kind).is_some())
    }) else {
        return Ok(None);
    };
    let mut carried = step.store.callers_of(step.token.run_id().to_owned())?;
    carried.push(step.origin.persona.to_owned());
    let handed = serde_json::json!({"persona": step.origin.persona, "steps": [step.value]});
    let mut callees = std::collections::BTreeMap::new();
    for found in step.store.active_workflows()? {
        if let Some(id) = found["id"].as_str() {
            callees.insert(id.to_owned(), found.clone());
        }
    }
    Ok(carried.iter().find_map(|persona| {
        let only = agents.only_model(persona)?;
        let (_, model) = other_reader(&handed, persona, &only, &callees, &|persona| {
            agents.kept_to(persona)
        })?;
        Some(other_reader_words(persona, &only, &model))
    }))
}
