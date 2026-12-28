//! The run a driver holds between two turns of its loop: loading it, the checks before a step,
//! the loop it is in and the commit of what a step did.

use super::super::failure::FailureCode;
use super::ending::Stop;
use super::reading::{Origin, Reading, reading};
use super::step::StepDone;
use super::{BeforeStep, Driven, HostPorts, LEASE_MS, LOOP_BODY_ESTIMATE_MS, run_error};
use crate::engine::EngineError;
use crate::ports::clock::Clock;
use crate::ports::tools::first_unfit;
use crate::run::{ClaimToken, END_NODE, RunError, RunPosition};
use crate::store::Store;
use crate::store::checkpoint::{Checkpoint, CheckpointOutcome};
use crate::store::drive::{Pinned, StepContext};
use crate::store::runs::FinishOutcome;
use bosco_core::definitions::workflow::{Step, StepKind, Workflow};
use bosco_core::definitions::{blocks, origin, validator};
use bosco_core::time::zone::Zone;
use serde_json::Value;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::time::Instant;

/// The run's stored position, read under its claim; `None` when the claim is lost.
pub(super) async fn stored_position(
    store: &Store,
    token: &ClaimToken,
    clock: &Arc<dyn Clock>,
) -> Result<Option<RunPosition>, EngineError> {
    match store
        .checkpoint_position(token.clone(), clock.clone())
        .await
    {
        Ok(at) => Ok(Some(at)),
        Err(RunError::StaleClaim) => Ok(None),
        Err(error) => Err(run_error(error)),
    }
}

/// What a run goes by: its event's context, its pinned definition and what its steps read.
pub(super) struct Script {
    pub(super) context: StepContext,
    pub(super) definition: Workflow,
    pub(super) reading: Reading,
}

/// `None` when this driver cannot run the run: its definition or its event does not read.
pub(super) fn read_script(
    store: &Store,
    token: &ClaimToken,
    zone: &'static dyn Zone,
) -> Result<Option<Script>, EngineError> {
    let Some(context) = store.step_context(token.run_id().to_owned())? else {
        return Ok(None);
    };
    let Ok(document) = serde_json::from_str::<Value>(&context.definition) else {
        return Ok(None);
    };
    let zone = validator::cron_schedule(&document).map_or(zone, |schedule| schedule.zone);
    let Ok(definition) = Workflow::read(&document) else {
        return Ok(None);
    };
    let Some(mut reading) = reading(&context, &definition, zone) else {
        return Ok(None);
    };
    // A resumed run reads what its earlier steps committed, never a recomputation: a task step
    // before the stop is not run again to learn its task's id.
    for (node, iteration, result) in store.node_results(token.run_id().to_owned())? {
        if let Ok(result) = serde_json::from_str::<Value>(&result) {
            reading.record(&definition, &node, iteration, &result);
        }
    }
    Ok(Some(Script {
        context,
        definition,
        reading,
    }))
}

pub(super) fn origin_of<'a>(
    token: &'a ClaimToken,
    context: &'a StepContext,
    definition: &'a Workflow,
) -> Origin<'a> {
    let label = context
        .kind
        .as_deref()
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .and_then(|kind| kind["label"].as_str().map(str::to_owned));
    Origin {
        run_id: token.run_id(),
        workflow_id: &context.workflow_id,
        persona: &definition.persona,
        label,
        outside: origin::outside_names(definition),
    }
}

/// What one turn of the driver's loop came to: go on, or take no further step from a position.
pub(super) type Turn = ControlFlow<(RunPosition, Stop)>;

/// A run being driven: what stays for all of it, then what its turns move on.
pub(super) struct Course<'a> {
    pub(super) store: &'a Store,
    pub(super) token: &'a ClaimToken,
    pub(super) clock: &'a Arc<dyn Clock>,
    pub(super) ports: &'a HostPorts,
    pub(super) before_step: Option<&'a BeforeStep>,
    pub(super) origin: Origin<'a>,
    pub(super) definition: &'a Workflow,
    pub(super) steps: &'a [Step],
    /// The definition's loop, if it has one.
    pub(super) loop_step: Option<&'a Step>,
    /// The stored position, as last read or committed.
    pub(super) at: RunPosition,
    pub(super) reading: Reading,
    /// When the claim expires.
    pub(super) expires_at: i64,
}

impl Course<'_> {
    /// Why the run takes no further step from `at`, if it does not.
    pub(super) fn closed_before(&self, at: &RunPosition) -> Result<Option<Stop>, EngineError> {
        let ended = |outcome| Ok(Some(Stop::Finish(outcome)));
        // Every step, and the end, waits on the owner's cancellation: a run cancelled once
        // admitted commits no further step, output or success, whatever its steps are.
        let now = crate::run::clock_ms(self.clock.as_ref()).map_err(run_error)?;
        let generation = self.token.generation();
        match self.store.pinned_at(
            self.token.run_id().to_owned(),
            self.token.owner().to_owned(),
            generation,
            at.next_node.clone(),
            at.iteration,
            now,
        )? {
            Pinned::Stale => return Ok(Some(Stop::Left(Driven::Lost))),
            Pinned::CancelRequested => return ended(FinishOutcome::Cancelled),
            // No step starts for a paused persona; a run with none left only has to be ended.
            Pinned::PersonaPaused if at.next_node != END_NODE => return Ok(Some(Stop::Held)),
            // A withdrawn version is each step kind's own check: an agent turn and a tool call
            // refuse then.
            Pinned::PersonaPaused | Pinned::Withdrawn | Pinned::Ready => {}
        }
        if at.remaining_ms <= 0 {
            return ended(FinishOutcome::TimedOut);
        }
        if at.next_node == END_NODE {
            return ended(FinishOutcome::Succeeded);
        }
        // Before the first step: a run that could not end would spend its persona's turns first.
        if at.iteration == 0
            && blocks::first(self.steps) == Some(&at.next_node)
            && let Some(tools) = self.ports.tools.as_deref()
            && let Some(reason) = first_unfit(tools, self.steps)
        {
            let started = self.clock.monotonic_now();
            return Ok(Some(Stop::unfit(reason, started)));
        }
        Ok(None)
    }

    /// Give the step the values of the loop iteration it is at, and keep the claim long enough
    /// for a step of the loop's body. A workflow without a loop, or a loop not reached, changes
    /// nothing.
    pub(super) async fn enter_iteration(
        &mut self,
        at: &RunPosition,
    ) -> Result<Option<Stop>, EngineError> {
        let Some(loop_step) = self.loop_step else {
            return Ok(None);
        };
        if self.reading.loop_items.is_none() {
            return Ok(None);
        }
        let StepKind::Loop(repeat) = &loop_step.kind else {
            return Ok(None);
        };
        let in_body = blocks::all(&repeat.body)
            .iter()
            .any(|step| step.id == at.next_node);
        if !self.reading.loop_scope(repeat, at.iteration, in_body) {
            return Ok(Some(Stop::Finish(FinishOutcome::Failed)));
        }
        if in_body
            && self
                .expires_at
                .saturating_sub(crate::run::clock_ms(self.clock.as_ref()).map_err(run_error)?)
                <= LOOP_BODY_ESTIMATE_MS
        {
            self.expires_at = match self
                .store
                .renew_claim(self.token.clone(), LEASE_MS, self.clock.clone())
                .await
            {
                Ok(expiry) => expiry,
                Err(RunError::StaleClaim) => return Ok(Some(Stop::Left(Driven::Lost))),
                Err(error) => return Err(run_error(error)),
            };
        }
        Ok(None)
    }

    /// Go on after a step that committed its own result and the next position: read them back.
    pub(super) async fn read_back(
        &mut self,
        at: RunPosition,
        result: Value,
    ) -> Result<Turn, EngineError> {
        self.reading
            .record(self.definition, &at.next_node, at.iteration, &result);
        let Some(next) = stored_position(self.store, self.token, self.clock).await? else {
            return Ok(Turn::Break((at, Stop::Left(Driven::Lost))));
        };
        self.at = next;
        Ok(Turn::Continue(()))
    }

    /// Commit a step's work with the run's next position, and wake the automatic-task loop when
    /// it wrote a task. Work the store refuses ends the run where it stands.
    pub(super) async fn commit(
        &mut self,
        at: RunPosition,
        done: StepDone,
        next: Option<&str>,
        iteration: i64,
        started: Instant,
    ) -> Result<Turn, EngineError> {
        let elapsed = self
            .clock
            .monotonic_now()
            .saturating_duration_since(started);
        let duration_ms = i64::try_from(elapsed.as_nanos().div_ceil(1_000_000)).unwrap_or(i64::MAX);
        let after = RunPosition {
            next_node: next.unwrap_or(END_NODE).to_owned(),
            iteration,
            remaining_ms: at.remaining_ms.saturating_sub(duration_ms).max(0),
        };
        let writes_task = done.task.is_some() || done.task_update.is_some();
        let request = Checkpoint {
            token: self.token.clone(),
            node_id: at.next_node.clone(),
            iteration: at.iteration,
            next_iteration: after.iteration,
            result: done.result.to_string(),
            next_node: after.next_node.clone(),
            remaining_ms: after.remaining_ms,
            duration_ms: Some(duration_ms),
            outputs: done.outputs,
            task: done.task,
            task_update: done.task_update,
            seen: done.seen,
        };
        let committed = self
            .store
            .checkpoint(request, self.clock.clone())
            .await
            .map_err(run_error)?;
        let refused = match committed {
            CheckpointOutcome::Committed(result) => {
                if writes_task && let Some(changed) = &self.ports.board_changed {
                    changed.notify_one();
                }
                let result = serde_json::from_str::<Value>(&result).unwrap_or(Value::Null);
                self.reading
                    .record(self.definition, &at.next_node, at.iteration, &result);
                self.at = after;
                return Ok(Turn::Continue(()));
            }
            CheckpointOutcome::Moved => Stop::Left(Driven::Lost),
            CheckpointOutcome::TaskRefused(_) => Stop::Finish(FinishOutcome::Failed),
            // The update's name is the run's last node result, so the owner reads which rule
            // stopped the step, not only that one did.
            CheckpointOutcome::TaskUpdateRefused(refusal) => {
                let code = FailureCode::TaskUpdateRefused(refusal);
                tracing::warn!(
                    run_id = self.token.run_id(),
                    step = %at.next_node,
                    code = code.name(),
                    "a task step's update was refused; the task is unchanged and the run fails there"
                );
                Stop::Fail { code, started }
            }
        };
        Ok(Turn::Break((at, refused)))
    }
}

/// Where a run goes after the step `at.next_node` committed with successor `next` and
/// `iteration`: a step inside a loop body whose successor is the loop step itself advances to
/// the next iteration (starting again at the body's first step), or leaves the loop after the
/// loop step with iteration 0. Anything else keeps `next` and the iteration. `None` when the
/// loop's checkpointed items are missing, which fails the run.
pub(super) fn loop_back<'a>(
    steps: &'a [Step],
    loop_step: Option<&'a Step>,
    at: &RunPosition,
    reading: &Reading,
    next: Option<&'a str>,
    iteration: i64,
) -> Option<(Option<&'a str>, i64)> {
    let Some(loop_step) = loop_step else {
        return Some((next, iteration));
    };
    let StepKind::Loop(repeat) = &loop_step.kind else {
        return Some((next, iteration));
    };
    if next != Some(loop_step.id.as_str())
        || !blocks::all(&repeat.body)
            .iter()
            .any(|step| step.id == at.next_node)
    {
        return Some((next, iteration));
    }
    let items = reading.loop_items.as_ref()?;
    let next_iteration = iteration + 1;
    if usize::try_from(next_iteration)
        .ok()
        .is_some_and(|i| i < items.len())
    {
        Some((blocks::first(&repeat.body), next_iteration))
    } else {
        let after = blocks::locate(steps, &loop_step.id).and_then(|located| located.then);
        Some((after, 0))
    }
}
