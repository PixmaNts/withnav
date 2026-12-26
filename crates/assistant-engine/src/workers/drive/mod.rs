//! Drive queued runs to their end. A run belongs to the source of the event that started it (a
//! demonstration invoice, an owner's note, a clock, a finished task, a webhook, a called workflow,
//! an HTTP source): [`drain`] claims the queued runs of the sources it is given, several at once
//! but one per workflow, and [`drive`] takes each from its stored position until it ends or waits.
//! The engine drains at startup and after an admission; each worker that wakes runs drains those of
//! its own source.
//!
//! Every step goes through the store under the run's claim. Its result, its declared outputs, its
//! task and the run's next position commit together (a tool call is recorded before it is sent,
//! and commits with its answer), so a resumed run reads what was committed and never runs a
//! committed step again. An `if` step commits the branch it takes, which a resumed run follows
//! without evaluating the condition again.
//!
//! A process that stops mid-run leaves its claim behind. Until the claim's lease expires, a later
//! drain leaves that run alone (another process may still be driving it); once expired, the run is
//! queued again and resumed. A tool call recorded without its answer is then sent again under the
//! same effect name when repeating it is harmless: a read changes nothing, and an extension keeps
//! a write once under that name. Any other call is never sent again: its run is stopped with an
//! incident, or held until the effect is verified.

mod agent;
mod compute;
mod course;
mod ending;
mod local;
mod reading;
mod step;
#[cfg(test)]
mod tests;
mod tool;
mod waits;

use crate::cards::CardRules;
use crate::engine::EngineError;
use crate::ports::agents::PersonaAgents;
use crate::ports::clock::Clock;
use crate::ports::tools::PersonaTools;
use crate::run::{ClaimToken, END_NODE, RunError};
use crate::store::Store;
use crate::store::claim::{ClaimedRun, Limits, ReclaimOutcome};
use crate::store::demo::DEMO_SOURCE;
use crate::store::runs::FinishOutcome;
use crate::workers::checkpoint::CompletedNode;
use assistant_core::definitions::blocks;
use course::{
    Commit, Script, allowance_spent_before_step, closed_before, commit, enter_iteration, loop_back,
    origin_of, position, read_script, refused, resume,
};
use ending::{Ending, end};
use futures_util::stream::{FuturesUnordered, StreamExt};
pub(super) use reading::{evaluate_value, value_to_json};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;
use step::{Step, StepEnd, Stop, take_step};
use tokio::sync::Notify;

/// Who claims the runs, and for how long a claim holds without renewal. An agent turn, a decision
/// and a tool call are given no longer than the claim still holds; an agent turn with tools,
/// several turns or a declared result, a decision and a step of a loop's body renew it first when
/// too little is left.
const OWNER: &str = "engine-driver";

pub(crate) const LEASE_MS: i64 = 60_000;

const LOOP_BODY_ESTIMATE_MS: i64 = 30_000;

pub(crate) const COORDINATOR: &str = "coordinator";

/// Expired claims looked at per drain and source; these runs are a handful.
const EXPIRED_BATCH: u32 = 64;

/// The sources whose runs this driver claims: their events' payloads are built by the server,
/// or carry none (the clock, the owner finishing a task, a webhook source's data-free wake).
pub(crate) const SOURCES: [&str; 7] = [
    DEMO_SOURCE,
    crate::notes::SOURCE,
    crate::store::calls::SOURCE,
    crate::clock::SOURCE,
    crate::cron::SOURCE,
    crate::owner_done::SOURCE,
    crate::webhook::SOURCE,
];

/// The sources an owner's note or a demonstration invoice is followed by a drain of: never the
/// clock's or the owner completions', whose runs their own workers drive.
pub(crate) const EVENT_SOURCES: [&str; 2] = [DEMO_SOURCE, crate::notes::SOURCE];

/// The persona calls' source alone: their runs are driven by the host's event-run loop, never by
/// the drain that follows a note or a demonstration invoice.
pub(crate) const CALL_SOURCES: [&str; 1] = [crate::store::calls::SOURCE];

/// The clock worker's source alone.
pub(crate) const CLOCK_SOURCES: [&str; 1] = [crate::clock::SOURCE];

/// The recurring clock worker's source alone.
pub(crate) const CRON_SOURCES: [&str; 1] = [crate::cron::SOURCE];

/// The owner-completion worker's source alone.
pub(crate) const OWNER_DONE_SOURCES: [&str; 1] = [crate::owner_done::SOURCE];

/// The webhook worker's source alone.
pub(crate) const WEBHOOK_SOURCES: [&str; 1] = [crate::webhook::SOURCE];

/// Called with a run id after its last checkpoint and before `finish_run`. Returning `false`
/// stops the drain there, leaving the run claimed, as a process that died at that point would
/// (crash tests).
pub(crate) type BeforeFinish = dyn Fn(&str) -> bool + Send + Sync;

/// Called with a run id and the id of the step about to run. Returning `false` stops the drain
/// there, leaving the run claimed at that step, as a process that died before it would (crash
/// tests).
pub(crate) type BeforeStep = dyn Fn(&str, &str) -> bool + Send + Sync;

/// The runs a drain claims: those an event from one of its sources started, one at a time per
/// workflow. Every other run stays queued for its own worker.
struct SourceWork(Vec<String>);

impl Limits for SourceWork {
    fn parallel_limit(&self, _: &str) -> Option<u32> {
        Some(1)
    }
    fn claims_source(&self, source: Option<&str>) -> bool {
        source.is_some_and(|source| self.0.iter().any(|allowed| allowed == source))
    }
}

fn store_error(reason: impl std::fmt::Display) -> EngineError {
    EngineError::Store(reason.to_string())
}

fn run_error(error: RunError) -> EngineError {
    store_error(format!("run: {error:?}"))
}

/// What the host gave the engine to run steps with: its MCP tools, its personas, its N1 worker
/// and the signal waking the automatic-task loop after a task step commits.
#[derive(Clone, Default)]
pub(crate) struct HostPorts {
    pub(crate) tools: Option<Arc<dyn PersonaTools>>,
    pub(crate) agents: Option<Arc<dyn PersonaAgents>>,
    pub(crate) models: Option<Arc<dyn crate::ports::models::Models>>,
    pub(crate) transforms: Option<Arc<dyn crate::ports::transform::TransformRunner>>,
    pub(crate) board_changed: Option<Arc<Notify>>,
    /// Canned `ask` answers and `call` outputs of a test-case run; none in production.
    pub(crate) canned: Option<Arc<CannedSteps>>,
}

/// What a test-case run answers in place of the owner and of a called workflow, by step id.
/// An `ask` step gets the option chosen (`None`: a refusal); a `call` step the outputs its
/// child produced. Neither reaches a card or a child run.
#[derive(Debug, Default)]
pub(crate) struct CannedSteps {
    pub(crate) asks: BTreeMap<String, Option<String>>,
    pub(crate) calls: BTreeMap<String, Value>,
    /// A replay stops at a list that has items: it has no answer to give. An empty one goes on.
    pub(crate) stops_at_lists: bool,
}

/// Requeue the expired claims of the runs `sources` started, expire the pending step cards past
/// their deadline, then drive every queued one of them to its end; returns how many runs it
/// finished. The hooks stop the drain at a chosen point (tests).
pub(crate) async fn drain(
    store: &Store,
    clock: Arc<dyn Clock>,
    ports: HostPorts,
    sources: &'static [&'static str],
    rules: &CardRules,
    before_finish: Option<&BeforeFinish>,
    before_step: Option<&BeforeStep>,
) -> Result<u64, EngineError> {
    let ids: Vec<String> = sources.iter().map(|source| (*source).to_owned()).collect();
    drain_ids(store, clock, ports, ids, rules, before_finish, before_step).await
}

/// Drive the queued runs of one installed source whose id is dynamic (an HTTP input source).
pub(crate) async fn drain_source(
    store: &Store,
    clock: Arc<dyn Clock>,
    ports: HostPorts,
    source_id: String,
    rules: &CardRules,
    before_finish: Option<&BeforeFinish>,
    before_step: Option<&BeforeStep>,
) -> Result<u64, EngineError> {
    drain_ids(
        store,
        clock,
        ports,
        vec![source_id],
        rules,
        before_finish,
        before_step,
    )
    .await
}

async fn drain_ids(
    store: &Store,
    clock: Arc<dyn Clock>,
    ports: HostPorts,
    sources: Vec<String>,
    rules: &CardRules,
    before_finish: Option<&BeforeFinish>,
    before_step: Option<&BeforeStep>,
) -> Result<u64, EngineError> {
    // An expired ask card counts as a refusal: mark it so and requeue its run, so a run that
    // waited for an owner who never answered resumes on its own route, without the owner.
    let now = crate::run::clock_ms(clock.as_ref()).map_err(run_error)?;
    if let Err(error) = store.expire_step_cards(now).await {
        tracing::error!(%error, "expiring overdue step cards failed; they are retried next drain");
    }
    let mut expired = Vec::new();
    for source in &sources {
        // Another source's expired claim belongs to its own recovery.
        expired.extend(
            store
                .expired_runs(EXPIRED_BATCH, Some(source.clone()), clock.clone())
                .await
                .map_err(run_error)?,
        );
    }
    for run_id in expired {
        let outcome = store
            .reclaim_expired(
                run_id.clone(),
                OWNER.into(),
                LEASE_MS,
                clock.clone(),
                COORDINATOR.into(),
            )
            .await;
        match outcome {
            // One run that cannot be requeued must not keep every other run from being driven:
            // it stays as it is, and the next drain tries it again.
            Err(error) => tracing::error!(
                run_id = %run_id,
                error = ?error,
                "requeuing an expired run failed; the drain goes on without it"
            ),
            // No step this driver runs starts a verifiable effect (a tool call is a read, an
            // idempotent write or a call never sent again), so this is a run another path wrote.
            // Its verification belongs to effect recovery; it must not stop every other run.
            Ok(ReclaimOutcome::Verify { hold, .. }) => tracing::warn!(
                run_id = hold.run_id(),
                "the run has an effect to verify; this driver does not verify effects, so the \
                 run stays held until effect recovery runs"
            ),
            Ok(_) => {}
        }
    }
    // Several runs at once, so one long step does not hold back every other workflow; `Limits`
    // still gives each workflow one run at a time, in order.
    let mut finished = 0;
    let work = Arc::new(SourceWork(sources));
    let mut going = FuturesUnordered::new();
    // A hook stands for a process that dies at that point, in the middle of one run.
    let at_once = if before_finish.is_some() || before_step.is_some() {
        1
    } else {
        DRIVEN_AT_ONCE
    };
    let (mut stopped, mut failed) = (false, None);
    loop {
        while !stopped && going.len() < at_once {
            match claim(store, &clock, &work).await {
                Ok(Some(claimed)) => going.push(drive(
                    store,
                    claimed,
                    clock.clone(),
                    &ports,
                    rules,
                    before_finish,
                    before_step,
                )),
                Ok(None) => break,
                Err(error) => {
                    stopped = true;
                    failed.get_or_insert(error);
                }
            }
        }
        if going.is_empty() {
            break;
        }
        // What is admitted or woken while the others go on is taken up without waiting for them.
        let driven = tokio::select! {
            driven = going.next() => driven,
            () = tokio::time::sleep(LOOK_AGAIN) => continue,
        };
        match driven {
            Some(Ok(Driven::Finished)) => finished += 1,
            Some(Ok(Driven::Lost | Driven::Waited)) | None => {}
            Some(Ok(Driven::Stopped)) => stopped = true,
            // The others go on; the drain answers with the first failure once they ended.
            Some(Err(error)) => {
                tracing::error!(%error, "driving a run failed; the drain goes on without it");
                failed.get_or_insert(error);
            }
        }
    }
    failed.map_or(Ok(finished), Err)
}

/// Wakes what may go on and claims the next run of these sources.
async fn claim(
    store: &Store,
    clock: &Arc<dyn Clock>,
    work: &Arc<SourceWork>,
) -> Result<Option<ClaimedRun>, EngineError> {
    let now = || crate::run::clock_ms(clock.as_ref()).map_err(run_error);
    store.wake_schedules(now()?, Some(&work.0)).await?;
    store.wake_workflow_call_parents(now()?).await?;
    store
        .claim_next(OWNER.into(), LEASE_MS, clock.clone(), work.clone())
        .await
        .map_err(run_error)
}

/// How driving one run ended.
enum Driven {
    /// The run ended: the driver ended it, or a call of unknown outcome stopped it.
    Finished,
    /// The claim was superseded or expired under the driver: the run is another's now.
    Lost,
    /// The run released its worker: into `waiting` for an answer, an instant or a called
    /// workflow, or back into the queue until its paused persona is resumed.
    Waited,
    /// A test hook or a replay stopped the driver, leaving the run claimed.
    Stopped,
}

/// Leave the run at its position for the resume of its paused persona.
async fn hold(
    store: &Store,
    token: &ClaimToken,
    clock: Arc<dyn Clock>,
) -> Result<Driven, EngineError> {
    match store.release_claim(token.clone(), clock).await {
        Ok(true) => Ok(Driven::Waited),
        Ok(false) => Ok(Driven::Lost),
        Err(error) => Err(run_error(error)),
    }
}

/// Run a claimed run's remaining steps from its stored position, then finish it. A step that
/// cannot run ends its run as failed; the caller goes on with the next run.
///
/// Each turn of the loop asks whether the run may go on, runs the step it is at, commits what the
/// step came to, or else stops: with an ending that [`end`] writes, or leaving the run as it is.
async fn drive(
    store: &Store,
    claimed: ClaimedRun,
    clock: Arc<dyn Clock>,
    ports: &HostPorts,
    rules: &CardRules,
    before_finish: Option<&BeforeFinish>,
    before_step: Option<&BeforeStep>,
) -> Result<Driven, EngineError> {
    let token = claimed.token;
    let mut expires_at = claimed.expires_at;
    let Some(mut run) = resume(store, &token, expires_at, &clock).await? else {
        return Ok(Driven::Lost);
    };
    let (at, ending) = 'run: {
        let Some(Script {
            context,
            definition,
            mut reading,
        }) = read_script(store, &token)?
        else {
            break 'run (position(&run)?, Ending::Outcome(FinishOutcome::Failed));
        };
        let origin = origin_of(&token, &context, &definition);
        let steps = &definition["steps"];
        let loop_step = blocks::all(steps)
            .into_iter()
            .find(|step| step.get("loop").is_some());
        'steps: loop {
            let at = position(&run)?;
            let stop = 'step: {
                if let Some(stop) = closed_before(store, &token, &clock, ports, steps, &at)? {
                    break 'step stop;
                }
                let Some(located) = blocks::locate(steps, &at.next_node) else {
                    break 'step Stop::End(Ending::Outcome(FinishOutcome::Failed));
                };
                let started = clock.monotonic_now();
                if let Some(hook) = before_step
                    && !hook(token.run_id(), &at.next_node)
                {
                    break 'step Stop::Left(Driven::Stopped);
                }
                if allowance_spent_before_step(&clock, started, &at) {
                    break 'step Stop::End(Ending::Outcome(FinishOutcome::TimedOut));
                }
                if let Some(loop_step) = loop_step
                    && let Some(stop) = enter_iteration(
                        store,
                        &token,
                        &clock,
                        loop_step,
                        &at,
                        &mut reading,
                        &mut expires_at,
                    )
                    .await?
                {
                    break 'step stop;
                }
                let here = Step {
                    store,
                    token: &token,
                    clock: &clock,
                    ports,
                    origin: &origin,
                    reading: &reading,
                    at: &at,
                    value: located.step,
                    then: located.then,
                    started,
                };
                match take_step(&here, rules, steps, loop_step, &mut expires_at).await? {
                    StepEnd::Stop(stop) => stop,
                    // The step committed the position itself: read it back.
                    StepEnd::Recorded(result) => {
                        reading.record(&definition, &at.next_node, at.iteration, &result);
                        let Some(read) = resume(store, &token, expires_at, &clock).await? else {
                            break 'step Stop::Left(Driven::Lost);
                        };
                        run = read;
                        continue 'steps;
                    }
                    StepEnd::Done {
                        done,
                        next,
                        iteration,
                    } => {
                        let Some((next, iteration)) =
                            loop_back(steps, loop_step, &at, &reading, next, iteration)
                        else {
                            break 'step Stop::End(Ending::Outcome(FinishOutcome::Failed));
                        };
                        let completed = CompletedNode {
                            node_id: at.next_node.clone(),
                            result: done.result.to_string(),
                            next_node: next.unwrap_or(END_NODE).to_owned(),
                            next_iteration: iteration,
                            outputs: done.outputs,
                            task: done.task,
                            task_update: done.task_update,
                            seen: done.seen,
                        };
                        match commit(store, &mut run, &token, completed, started, &clock, ports)
                            .await?
                        {
                            Commit::Stored(result) => {
                                reading.record(&definition, &at.next_node, at.iteration, &result);
                                continue 'steps;
                            }
                            Commit::Lost => Stop::Left(Driven::Lost),
                            // The run kept its position, which is read again under the fence
                            // before the run ends there.
                            Commit::Refused(refusal) => {
                                let Some(read) = resume(store, &token, expires_at, &clock).await?
                                else {
                                    break 'step Stop::Left(Driven::Lost);
                                };
                                let at = position(&read)?;
                                let ending = refused(&token, &at, refusal, started);
                                break 'run (at, ending);
                            }
                        }
                    }
                }
            };
            match stop {
                Stop::End(ending) => break 'run (at, ending),
                Stop::Held => return hold(store, &token, clock).await,
                Stop::EndedByCall => return Ok(Driven::Finished),
                Stop::Left(driven) => return Ok(driven),
            }
        }
    };
    end(store, &token, &at, clock, ending, before_finish).await
}

/// How one private replay run ended under the production driver.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReplayDriven {
    /// The driver finished the run (its final state is read from the store).
    Finished,
    /// The driver stopped before the step the hook declined, leaving the run claimed.
    Stopped,
    /// The claim was lost under the driver.
    Lost,
    /// The run parked on a card (the replay hook blocks ask steps before this).
    Waited,
}

/// Run one private replay run through the production driver with no host ports: the hook can
/// stop before steps the replay will not execute, and no tool, persona, model or transform is
/// ever called.
pub(crate) async fn replay_drive(
    store: &Store,
    claimed: ClaimedRun,
    clock: Arc<dyn Clock>,
    rules: &CardRules,
    before_step: &BeforeStep,
) -> Result<ReplayDriven, EngineError> {
    simulated_drive(
        store,
        claimed,
        clock,
        HostPorts {
            canned: Some(Arc::new(CannedSteps {
                stops_at_lists: true,
                ..CannedSteps::default()
            })),
            ..HostPorts::default()
        },
        rules,
        before_step,
    )
    .await
}

/// Run one private run through the production driver with the given ports: a test-case run
/// passes canned ports, so every external step is answered from its fixture.
pub(crate) async fn simulated_drive(
    store: &Store,
    claimed: ClaimedRun,
    clock: Arc<dyn Clock>,
    ports: HostPorts,
    rules: &CardRules,
    before_step: &BeforeStep,
) -> Result<ReplayDriven, EngineError> {
    match drive(
        store,
        claimed,
        clock,
        &ports,
        rules,
        None,
        Some(before_step),
    )
    .await?
    {
        Driven::Finished => Ok(ReplayDriven::Finished),
        Driven::Stopped => Ok(ReplayDriven::Stopped),
        Driven::Lost => Ok(ReplayDriven::Lost),
        Driven::Waited => Ok(ReplayDriven::Waited),
    }
}

/// Time kept between a call's deadline and the claim's expiry, so the second commit lands
/// while the claim still holds.
const LEASE_MARGIN_MS: i64 = 5_000;

/// The most runs one drain drives at once.
const DRIVEN_AT_ONCE: usize = 4;

/// How often a drain waiting on its runs looks for another to take.
const LOOK_AGAIN: std::time::Duration = std::time::Duration::from_millis(250);
