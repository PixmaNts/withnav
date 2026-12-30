//! The `agent` step: one bounded turn of the workflow's persona.

use super::super::answer;
use super::super::failure::FailureCode;
use super::reading::evaluate_all;
use super::step::{Step, StepEnd, lease_left, renewed};
use super::{Driven, LEASE_MARGIN_MS};
use crate::engine::EngineError;
use crate::ports::agents::{AgentFailure, AgentRequest, BoundedAgentRequest, PersonaAgents};
use crate::store::agent_calls::Journal;
use crate::store::drive::Pinned;
use crate::store::effects::NO_ANSWER;
use crate::store::runs::FinishOutcome;
use bosco_core::definitions::workflow::Agent;
use bosco_core::execution::{Cut, EffectClass};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

/// The most bytes an agent step's projected data may take, serialised.
pub(super) const MAX_AGENT_DATA_BYTES: usize = 16 * 1024;

/// The most bytes an agent's answer may take.
const MAX_AGENT_ANSWER_BYTES: usize = 16 * 1024;

/// Run one agent step: project its arguments, check that the persona is served and that the
/// run still holds its claim at its pinned version, then ask the persona once, within the
/// step's timeout, the run's allowance and the claim's lease. Nothing is stored here: the
/// answer is committed by the run's ordinary checkpoint.
///
/// Without an answer the run ends at the step, as `OutsideServiceUnavailable` when the persona
/// cannot be reached or its turn was cut three times during a read, `Revoked` when the workflow no longer runs at this version or a pause
/// refused a call after one that may have acted, `Cancelled` when the owner cancelled the run,
/// `TimedOut` when the step's deadline passed, `Failed` otherwise. A lost claim or a turn cut
/// off leaves the run to its next claim, where the turn, which did nothing, runs again. A persona
/// paused before the turn, or a pause refusing a call of a turn that only read, holds the run:
/// the turn runs again at the resume.
pub(super) async fn agent_step<'d>(
    step: &Step<'_, 'd>,
    agent: &Agent,
    expires_at: &mut i64,
) -> Result<StepEnd<'d>, EngineError> {
    let fail = |outcome, reason| Ok(no_answer(step, outcome, reason));
    let bounded = is_bounded(agent);
    if bounded && let Some(seq) = first_acting_call(step, Calls::All)? {
        return Ok(StepEnd::ended(FinishOutcome::AgentEffectUnknown(seq)));
    }
    if bounded && !may_run_again(step)? {
        return fail(FinishOutcome::OutsideServiceUnavailable, NO_ANSWER);
    }
    let Some(agents) = step.ports.agents.as_deref() else {
        return fail(
            FinishOutcome::OutsideServiceUnavailable,
            "the host gave no personas",
        );
    };
    if !agents.serves(step.origin.persona) {
        return fail(
            FinishOutcome::OutsideServiceUnavailable,
            "the workflow's persona is not served now",
        );
    }
    let Some(arguments) = evaluate_all(&agent.arguments, &step.reading.env()) else {
        return fail(FinishOutcome::Failed, "an argument does not evaluate");
    };
    let data = Value::Object(arguments).to_string();
    if data.len() > MAX_AGENT_DATA_BYTES {
        return fail(FinishOutcome::Failed, "the projected data is too large");
    }

    let now = step.now()?;
    let allowed = agent
        .timeout_s
        .saturating_mul(1_000)
        .min(step.at.remaining_ms);
    if bounded && allowed > lease_left(*expires_at, now) {
        let lease = allowed.saturating_add(LEASE_MARGIN_MS);
        let Some(expiry) = renewed(step.store, step.token, step.clock, lease).await? else {
            return Ok(StepEnd::left(Driven::Lost));
        };
        *expires_at = expiry;
    }
    let budget = allowed.min(lease_left(*expires_at, now));
    let Some(budget) = u64::try_from(budget).ok().filter(|ms| *ms > 0) else {
        return fail(
            FinishOutcome::TimedOut,
            "no time is left in the run's allowance or the claim's lease",
        );
    };
    // One deadline for everything from here: the checks below, the host's preparation and the
    // model's answer. An answer after it is never taken.
    let deadline = Instant::now() + Duration::from_millis(budget);
    match step.pinned(now)? {
        Pinned::Ready => {}
        Pinned::PersonaPaused => return Ok(StepEnd::held()),
        Pinned::Stale => return Ok(StepEnd::left(Driven::Lost)),
        Pinned::CancelRequested => return Ok(cancelled(step)),
        Pinned::Withdrawn => {
            return fail(
                FinishOutcome::Revoked,
                "the workflow is no longer enabled at this run's version",
            );
        }
    }
    let timeout = deadline.saturating_duration_since(Instant::now());
    if timeout.is_zero() {
        return Ok(timed_out(step));
    }

    let instruction = agent.result.as_deref().map(answer::instruction);
    let turn = AgentRequest {
        persona: step.origin.persona.to_owned(),
        goal: format!("{}{}", agent.goal, instruction.unwrap_or_default()),
        data,
        max_output_tokens: u64::try_from(agent.max_output_tokens).unwrap_or(1),
        max_answer_bytes: MAX_AGENT_ANSWER_BYTES,
        timeout,
    };
    let (answer, refused) = ask(step, agent, agents, turn, deadline).await;
    if let Some(reason) = refused {
        return after_refused_call(step, reason);
    }
    if bounded
        && answer != Err(AgentFailure::Cancelled)
        && first_acting_call(step, Calls::Unanswered)?.is_some()
    {
        return Ok(StepEnd::ended(FinishOutcome::Failed));
    }
    Ok(end_of(step, agent, answer))
}

/// Whether the agent's turn may do more than answer once, so that its calls are journaled.
fn is_bounded(agent: &Agent) -> bool {
    !agent.tools.is_empty() || agent.max_turns > 1 || agent.result.is_some()
}

/// Whether the turn may run, given how often a stop of Bosco cut it during a read.
fn may_run_again(step: &Step<'_, '_>) -> Result<bool, EngineError> {
    let cut = step.store.cut_reads(
        step.token.run_id().to_owned(),
        step.at.next_node.clone(),
        step.at.iteration,
    )?;
    Ok(EffectClass::Read.may_leave_again(Cut::Stop, cut))
}

/// Which calls that may have acted [`first_acting_call`] looks for.
#[derive(PartialEq)]
enum Calls {
    All,
    Unanswered,
}

/// The first call of this step's turns that may have acted.
fn first_acting_call(step: &Step<'_, '_>, calls: Calls) -> Result<Option<i64>, EngineError> {
    Ok(step.store.agent_calls(
        step.token.run_id().to_owned(),
        step.at.next_node.clone(),
        step.at.iteration,
        calls == Calls::All,
    )?)
}

/// Ask the persona once. With its answer comes why the journal refused one of its calls, when it
/// did.
async fn ask(
    step: &Step<'_, '_>,
    agent: &Agent,
    agents: &dyn PersonaAgents,
    turn: AgentRequest,
    deadline: Instant,
) -> (Result<String, AgentFailure>, Option<Pinned>) {
    let declared = agent.result.as_deref();
    let journal = is_bounded(agent).then(|| {
        Arc::new(Journal {
            store: step.store.clone(),
            token: step.token.clone(),
            step: step.at.next_node.clone(),
            iteration: step.at.iteration,
            clock: step.clock.clone(),
            active: Default::default(),
            refusal: Default::default(),
            result: declared.map(|schema| (schema.clone(), MAX_AGENT_ANSWER_BYTES)),
        })
    });
    let answering = match &journal {
        Some(journal) => agents.run_bounded(BoundedAgentRequest {
            turn,
            run_id: step.token.run_id().to_owned(),
            step_id: step.at.next_node.clone(),
            tools: agent.tools.clone(),
            max_turns: usize::try_from(agent.max_turns).unwrap_or(1),
            observer: journal.clone(),
        }),
        None => agents.run(turn),
    };
    // The host gives up at the same deadline; this bound holds a host that does not to it.
    let answer = tokio::time::timeout_at(deadline, answering)
        .await
        .unwrap_or(Err(AgentFailure::TimedOut));
    let refused = journal.and_then(|journal| journal.refusal.lock().ok()?.take());
    (answer, refused)
}

/// The end of a step whose turn had a call refused. The journal refuses a call for a pause as for
/// a withdrawn version. The run being still allowed at its version, it was a pause, lifted since
/// or not: the turn may run again unless one of its calls may have acted.
fn after_refused_call<'d>(step: &Step<'_, 'd>, reason: Pinned) -> Result<StepEnd<'d>, EngineError> {
    match reason {
        Pinned::CancelRequested => Ok(cancelled(step)),
        Pinned::Withdrawn | Pinned::PersonaPaused => {
            let still_allowed = matches!(
                step.pinned(step.now()?)?,
                Pinned::PersonaPaused | Pinned::Ready
            );
            if still_allowed && first_acting_call(step, Calls::All)?.is_none() {
                return Ok(StepEnd::held());
            }
            Ok(no_answer(
                step,
                FinishOutcome::Revoked,
                "the workflow grant was withdrawn",
            ))
        }
        Pinned::Stale | Pinned::Ready => Ok(StepEnd::left(Driven::Lost)),
    }
}

/// What the persona's answer, or its absence, makes of the step.
fn end_of<'d>(
    step: &Step<'_, 'd>,
    agent: &Agent,
    answer: Result<String, AgentFailure>,
) -> StepEnd<'d> {
    match (answer, &agent.result) {
        (Ok(answer), Some(schema)) => match answer::read(&answer, schema, MAX_AGENT_ANSWER_BYTES) {
            Ok(result) => step.done(json!({"result":result})),
            Err(fault) => step.coded(FailureCode::AgentResultMismatch {
                fault: Some(fault.words()),
            }),
        },
        (Ok(answer), None)
            if !answer.trim().is_empty() && answer.len() <= MAX_AGENT_ANSWER_BYTES =>
        {
            step.done(json!({"answer":answer}))
        }
        (Ok(_), None) | (Err(AgentFailure::AnswerOutOfBounds), None) => no_answer(
            step,
            FinishOutcome::Failed,
            "the answer is blank or too long",
        ),
        (Err(AgentFailure::AnswerOutOfBounds), Some(_)) => {
            step.coded(FailureCode::AgentResultMismatch { fault: None })
        }
        (Err(AgentFailure::Unavailable), _) => no_answer(
            step,
            FinishOutcome::OutsideServiceUnavailable,
            "the persona cannot be reached",
        ),
        (Err(AgentFailure::Cancelled), _) => StepEnd::left(Driven::Lost),
        (Err(AgentFailure::TimedOut), _) => timed_out(step),
        (Err(AgentFailure::TurnLimitReached), _) => step.coded(FailureCode::AgentTurnLimit),
        (Err(AgentFailure::OutputLimit), _) => step.coded(FailureCode::AgentOutputLimit),
        (Err(AgentFailure::Rejected(reason)), _) => no_answer(step, FinishOutcome::Failed, reason),
    }
}

fn cancelled<'d>(step: &Step<'_, 'd>) -> StepEnd<'d> {
    no_answer(
        step,
        FinishOutcome::Cancelled,
        "the owner cancelled the run",
    )
}

fn timed_out<'d>(step: &Step<'_, 'd>) -> StepEnd<'d> {
    no_answer(step, FinishOutcome::TimedOut, "the step's deadline passed")
}

/// End the run at the step, saying why in the log.
fn no_answer<'d>(step: &Step<'_, 'd>, outcome: FinishOutcome, reason: &str) -> StepEnd<'d> {
    tracing::warn!(
        run_id = step.token.run_id(),
        step = %step.at.next_node,
        reason,
        "the agent step gives no answer"
    );
    StepEnd::ended(outcome)
}
