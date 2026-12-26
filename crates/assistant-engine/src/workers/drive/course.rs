//! What surrounds a step: loading a run, the checks before a step, the loop it is in and the
//! commit of what it did.

use super::super::failure::FailureCode;
use super::ending::Ending;
use super::reading::{Origin, Reading, reading};
use super::step::Stop;
use super::{Driven, HostPorts, LEASE_MS, LOOP_BODY_ESTIMATE_MS, run_error};
use crate::engine::EngineError;
use crate::kanban::TaskUpdateRefusal;
use crate::ports::clock::Clock;
use crate::run::{ClaimToken, END_NODE, Run, RunError, RunPosition};
use crate::store::Store;
use crate::store::drive::{Pinned, StepContext};
use crate::store::runs::FinishOutcome;
use crate::workers::checkpoint;
use crate::workers::checkpoint::CompletedNode;
use assistant_core::definitions::{blocks, origin};
use serde_json::Value;
use std::sync::Arc;
use std::time::Instant;

/// The run's stored position, read under its claim; `None` when the claim is lost.
pub(super) async fn resume(
    store: &Store,
    token: &ClaimToken,
    expires_at: i64,
    clock: &Arc<dyn Clock>,
) -> Result<Option<Run>, EngineError> {
    match checkpoint::resume(store, token, expires_at, clock.clone()).await {
        Ok(run) => Ok(Some(run)),
        Err(RunError::StaleClaim) => Ok(None),
        Err(error) => Err(run_error(error)),
    }
}

pub(super) fn position(run: &Run) -> Result<RunPosition, EngineError> {
    run.position()
        .cloned()
        .ok_or_else(|| run_error(RunError::InvalidTransition))
}

/// What a run goes by: its event's context, its pinned definition and what its steps read.
pub(super) struct Script {
    pub(super) context: StepContext,
    pub(super) definition: Value,
    pub(super) reading: Reading,
}

/// `None` when this driver cannot run the run: its definition or its event does not read.
pub(super) fn read_script(
    store: &Store,
    token: &ClaimToken,
) -> Result<Option<Script>, EngineError> {
    let Some(context) = store.step_context(token.run_id().to_owned())? else {
        return Ok(None);
    };
    let Some(definition) = serde_json::from_str::<Value>(&context.definition).ok() else {
        return Ok(None);
    };
    let Some(mut reading) = reading(&context) else {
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
    definition: &'a Value,
) -> Origin<'a> {
    let label = context
        .kind
        .as_deref()
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .and_then(|kind| kind["label"].as_str().map(str::to_owned));
    Origin {
        run_id: token.run_id(),
        workflow_id: &context.workflow_id,
        persona: definition["persona"].as_str().unwrap_or_default(),
        label,
        outside: origin::outside_names(definition),
    }
}

/// Why the run takes no further step from `at`, if it does not.
pub(super) fn closed_before(
    store: &Store,
    token: &ClaimToken,
    clock: &Arc<dyn Clock>,
    ports: &HostPorts,
    steps: &Value,
    at: &RunPosition,
) -> Result<Option<Stop>, EngineError> {
    let ended = |outcome| Ok(Some(Stop::End(Ending::Outcome(outcome))));
    // Every step, and the end, waits on the owner's cancellation: a run cancelled once
    // admitted commits no further step, output or success, whatever its steps are.
    let now = crate::run::clock_ms(clock.as_ref()).map_err(run_error)?;
    let generation = token.stored_generation().map_err(run_error)?;
    match store.pinned_at(
        token.run_id().to_owned(),
        token.owner().to_owned(),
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
        return Ok(Some(Stop::End(Ending::Succeeded)));
    }
    // Before the first step: a run that could not end would spend its persona's turns first.
    if at.iteration == 0
        && steps[0]["id"] == at.next_node.as_str()
        && let Some(tools) = ports.tools.as_deref()
        && let Some(reason) = blocks::all(steps)
            .into_iter()
            .filter_map(|step| step.get("tool"))
            .find_map(|tool| tools.unfit(tool))
    {
        let started = clock.monotonic_now();
        return Ok(Some(Stop::End(Ending::unfit(reason, started))));
    }
    Ok(None)
}

/// Whether the time since `started` already takes the rest of the run's allowance. Only the test
/// hook runs between the two, so in production this reads no time: a step's own time is charged
/// when its work is committed.
pub(super) fn allowance_spent_before_step(
    clock: &Arc<dyn Clock>,
    started: Instant,
    at: &RunPosition,
) -> bool {
    let work_elapsed = clock
        .monotonic_now()
        .checked_duration_since(started)
        .unwrap_or_default();
    work_elapsed.as_millis() >= u128::try_from(at.remaining_ms).unwrap_or(0)
}

/// Give the step the values of the loop iteration it is at, and keep the claim long enough for
/// a step of the loop's body. A workflow without a loop, or a loop not reached, changes nothing.
pub(super) async fn enter_iteration(
    store: &Store,
    token: &ClaimToken,
    clock: &Arc<dyn Clock>,
    loop_step: &Value,
    at: &RunPosition,
    reading: &mut Reading,
    expires_at: &mut i64,
) -> Result<Option<Stop>, EngineError> {
    if reading.loop_items.is_none() {
        return Ok(None);
    }
    let body = &loop_step["loop"]["do"];
    let in_body = blocks::all(body)
        .iter()
        .any(|step| step["id"] == at.next_node);
    if !reading.loop_scope(loop_step, at.iteration, in_body) {
        return Ok(Some(Stop::End(Ending::Outcome(FinishOutcome::Failed))));
    }
    if in_body
        && expires_at.saturating_sub(crate::run::clock_ms(clock.as_ref()).map_err(run_error)?)
            <= LOOP_BODY_ESTIMATE_MS
    {
        *expires_at = match store
            .renew_claim(token.clone(), LEASE_MS, clock.clone())
            .await
        {
            Ok(expiry) => expiry,
            Err(RunError::StaleClaim) => return Ok(Some(Stop::Left(Driven::Lost))),
            Err(error) => return Err(run_error(error)),
        };
    }
    Ok(None)
}

/// What the store made of a step's work.
pub(super) enum Commit {
    /// Committed with the next position: the result as stored.
    Stored(Value),
    /// Nothing is written and the run stays where it was.
    Refused(Refused),
    Lost,
}

/// Why the store refused a step's work.
pub(super) enum Refused {
    AllowanceExhausted,
    /// The task was already there, or against the task rules.
    Task,
    /// An update the task rules refuse: the task is left as it was.
    TaskUpdate(TaskUpdateRefusal),
}

/// Commit a step's work with the run's next position, and wake the automatic-task loop when it
/// wrote a task.
pub(super) async fn commit(
    store: &Store,
    run: &mut Run,
    token: &ClaimToken,
    completed: CompletedNode,
    started: Instant,
    clock: &Arc<dyn Clock>,
    ports: &HostPorts,
) -> Result<Commit, EngineError> {
    let writes_task = completed.task.is_some() || completed.task_update.is_some();
    let committed =
        checkpoint::checkpoint(store, run, token, completed, started, clock.clone()).await;
    Ok(match committed {
        Ok(result) => {
            if writes_task && let Some(changed) = &ports.board_changed {
                changed.notify_one();
            }
            Commit::Stored(serde_json::from_str::<Value>(&result).unwrap_or(Value::Null))
        }
        Err(RunError::StaleClaim) => Commit::Lost,
        Err(RunError::AllowanceExhausted) => Commit::Refused(Refused::AllowanceExhausted),
        Err(RunError::TaskRefused) => Commit::Refused(Refused::Task),
        Err(RunError::TaskUpdateRefused(refusal)) => Commit::Refused(Refused::TaskUpdate(refusal)),
        Err(error) => return Err(run_error(error)),
    })
}

/// How a run whose step the store refused ends. A refused update's name is the run's last node
/// result, so the owner reads which rule stopped the step, not only that one did.
pub(super) fn refused(
    token: &ClaimToken,
    at: &RunPosition,
    refusal: Refused,
    started: Instant,
) -> Ending {
    match refusal {
        Refused::AllowanceExhausted => Ending::Outcome(FinishOutcome::TimedOut),
        Refused::Task => Ending::Outcome(FinishOutcome::Failed),
        Refused::TaskUpdate(refusal) => {
            tracing::warn!(
                run_id = token.run_id(),
                step = %at.next_node,
                code = refusal.code(),
                "a task step's update was refused; the task is unchanged and the run fails there"
            );
            Ending::Coded {
                code: FailureCode::TaskUpdateRefused(refusal),
                started,
            }
        }
    }
}

/// Where a run goes after the step `at.next_node` committed with successor `next` and
/// `iteration`: a step inside a loop body whose successor is the loop step itself advances to
/// the next iteration (starting again at the body's first step), or leaves the loop after the
/// loop step with iteration 0. Anything else keeps `next` and the iteration. `None` when the
/// loop's checkpointed items are missing, which fails the run.
pub(super) fn loop_back<'a>(
    steps: &'a Value,
    loop_step: Option<&'a Value>,
    at: &RunPosition,
    reading: &Reading,
    next: Option<&'a str>,
    iteration: u64,
) -> Option<(Option<&'a str>, u64)> {
    let Some(loop_step) = loop_step else {
        return Some((next, iteration));
    };
    if next != loop_step["id"].as_str()
        || !blocks::all(&loop_step["loop"]["do"])
            .iter()
            .any(|step| step["id"] == at.next_node)
    {
        return Some((next, iteration));
    }
    let items = reading.loop_items.as_ref()?;
    let next_iteration = iteration.saturating_add(1);
    if usize::try_from(next_iteration)
        .ok()
        .is_some_and(|i| i < items.len())
    {
        Some((blocks::first(&loop_step["loop"]["do"]), next_iteration))
    } else {
        let after = blocks::locate(steps, loop_step["id"].as_str().unwrap_or_default())
            .and_then(|located| located.then);
        Some((after, 0))
    }
}
