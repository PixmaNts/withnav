//! The `agent` step: one bounded turn of the workflow's persona.

use super::super::answer;
use super::super::failure::FailureCode;
use super::reading::evaluate;
use super::step::{Step, StepEnd};
use super::{Driven, LEASE_MARGIN_MS, run_error};
use crate::engine::EngineError;
use crate::ports::agents::{AgentFailure, AgentRequest, BoundedAgentRequest};
use crate::run::RunError;
use crate::store::agent_calls::Journal;
use crate::store::drive::Pinned;
use crate::store::runs::FinishOutcome;
use serde_json::{Map, Value, json};
use std::sync::Arc;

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
/// cannot be reached, `Revoked` when the workflow no longer runs at this version or a pause
/// refused a call after one that may have acted, `Cancelled` when the owner cancelled the run,
/// `TimedOut` when the step's deadline passed, `Failed` otherwise. A lost claim or a turn cut
/// off leaves the run to its next claim, where the turn, which did nothing, runs again. A persona
/// paused before the turn, or a pause refusing a call of a turn that only read, holds the run:
/// the turn runs again at the resume.
pub(super) async fn agent_step<'d>(
    step: &Step<'_, 'd>,
    agent: &Value,
    expires_at: &mut i64,
) -> Result<StepEnd<'d>, EngineError> {
    let Step {
        store,
        token,
        at,
        reading,
        ..
    } = *step;
    let clock = step.clock.clone();
    let persona = step.origin.persona;
    let agents = step.ports.agents.as_deref();
    let tools: Vec<String> = agent["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let max_turns = agent["max_turns"]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(1);
    let result = agent.get("result");
    let bounded = !tools.is_empty() || max_turns > 1 || result.is_some();
    if bounded {
        let unknown = store.agent_calls(
            token.run_id().to_owned(),
            at.next_node.clone(),
            at.iteration,
            true,
        )?;
        if let Some(seq) = unknown {
            return Ok(StepEnd::ended(FinishOutcome::AgentEffectUnknown(seq)));
        }
    }
    let fail = |outcome: FinishOutcome, reason: &str| {
        tracing::warn!(
            run_id = token.run_id(),
            step = %at.next_node,
            reason,
            "the agent step gives no answer"
        );
        Ok(StepEnd::ended(outcome))
    };
    let Some(agents) = agents else {
        return fail(
            FinishOutcome::OutsideServiceUnavailable,
            "the host gave no personas",
        );
    };
    if !agents.serves(persona) {
        return fail(
            FinishOutcome::OutsideServiceUnavailable,
            "the workflow's persona is not served now",
        );
    }
    let env = reading.env();
    let arguments = agent["arguments"].as_object().and_then(|arguments| {
        arguments
            .iter()
            .map(|(name, expression)| Some((name.clone(), evaluate(expression, &env)?)))
            .collect::<Option<Map<String, Value>>>()
    });
    let Some(arguments) = arguments else {
        return fail(FinishOutcome::Failed, "an argument does not evaluate");
    };
    let data = Value::Object(arguments).to_string();
    if data.len() > MAX_AGENT_DATA_BYTES {
        return fail(FinishOutcome::Failed, "the projected data is too large");
    }
    let now = crate::run::clock_ms(clock.as_ref()).map_err(run_error)?;
    let step_ms = agent["timeout_s"]
        .as_i64()
        .unwrap_or(0)
        .saturating_mul(1_000);
    if bounded
        && step_ms.min(at.remaining_ms)
            > expires_at
                .saturating_sub(now)
                .saturating_sub(LEASE_MARGIN_MS)
    {
        match store
            .renew_claim(
                token.clone(),
                step_ms.min(at.remaining_ms).saturating_add(LEASE_MARGIN_MS),
                clock.clone(),
            )
            .await
        {
            Ok(expiry) => *expires_at = expiry,
            Err(RunError::StaleClaim) => return Ok(StepEnd::left(Driven::Lost)),
            Err(error) => return Err(run_error(error)),
        }
    }
    let budget = step_ms.min(at.remaining_ms).min(
        expires_at
            .saturating_sub(now)
            .saturating_sub(LEASE_MARGIN_MS),
    );
    let Some(budget) = u64::try_from(budget).ok().filter(|ms| *ms > 0) else {
        return fail(
            FinishOutcome::TimedOut,
            "no time is left in the run's allowance or the claim's lease",
        );
    };
    // One deadline for everything from here: the checks below, the host's preparation and the
    // model's answer. An answer after it is never taken.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(budget);
    let generation = token.stored_generation().map_err(run_error)?;
    match store.pinned_at(
        token.run_id().to_owned(),
        token.owner().to_owned(),
        generation,
        at.next_node.clone(),
        at.iteration,
        now,
    )? {
        Pinned::Stale => return Ok(StepEnd::left(Driven::Lost)),
        Pinned::CancelRequested => {
            return fail(FinishOutcome::Cancelled, "the owner cancelled the run");
        }
        Pinned::Withdrawn => {
            return fail(
                FinishOutcome::Revoked,
                "the workflow is no longer enabled at this run's version",
            );
        }
        Pinned::PersonaPaused => return Ok(StepEnd::held()),
        Pinned::Ready => {}
    }
    let timeout = deadline.saturating_duration_since(tokio::time::Instant::now());
    if timeout.is_zero() {
        return fail(FinishOutcome::TimedOut, "the step's deadline passed");
    }
    let request = AgentRequest {
        persona: persona.to_owned(),
        goal: format!(
            "{}{}",
            agent["goal"].as_str().unwrap_or_default(),
            result.map(answer::instruction).unwrap_or_default()
        ),
        data,
        max_output_tokens: agent["max_output_tokens"].as_u64().unwrap_or(1),
        max_answer_bytes: MAX_AGENT_ANSWER_BYTES,
        timeout,
    };
    // The host gives up at the same deadline; this bound holds a host that does not to it.
    let journal = bounded.then(|| {
        Arc::new(Journal {
            store: store.clone(),
            token: token.clone(),
            step: at.next_node.clone(),
            iteration: at.iteration,
            clock: clock.clone(),
            active: Default::default(),
            refusal: Default::default(),
            result: result.map(|schema| (schema.clone(), MAX_AGENT_ANSWER_BYTES)),
        })
    });
    let future = if let Some(journal) = &journal {
        agents.run_bounded(BoundedAgentRequest {
            turn: request,
            run_id: token.run_id().to_owned(),
            step_id: at.next_node.clone(),
            tools,
            max_turns,
            observer: journal.clone(),
        })
    } else {
        agents.run(request)
    };
    let answer = tokio::time::timeout_at(deadline, future)
        .await
        .unwrap_or(Err(AgentFailure::TimedOut));
    if let Some(reason) = journal.as_ref().and_then(|j| j.refusal.lock().ok()?.take()) {
        // The journal refuses a call for a pause as for a withdrawn version. The run being still
        // allowed at its version, it was a pause, lifted since or not: the turn may run again
        // unless one of its calls may have acted.
        if matches!(reason, Pinned::Withdrawn | Pinned::PersonaPaused)
            && matches!(
                store.pinned_at(
                    token.run_id().to_owned(),
                    token.owner().to_owned(),
                    generation,
                    at.next_node.clone(),
                    at.iteration,
                    crate::run::clock_ms(clock.as_ref()).map_err(run_error)?,
                )?,
                Pinned::PersonaPaused | Pinned::Ready
            )
            && store
                .agent_calls(
                    token.run_id().to_owned(),
                    at.next_node.clone(),
                    at.iteration,
                    true,
                )?
                .is_none()
        {
            return Ok(StepEnd::held());
        }
        return match reason {
            Pinned::CancelRequested => {
                fail(FinishOutcome::Cancelled, "the owner cancelled the run")
            }
            Pinned::Withdrawn | Pinned::PersonaPaused => {
                fail(FinishOutcome::Revoked, "the workflow grant was withdrawn")
            }
            _ => Ok(StepEnd::left(Driven::Lost)),
        };
    }
    if answer == Err(AgentFailure::Cancelled) {
        return Ok(StepEnd::left(Driven::Lost));
    }
    if bounded {
        let unknown = store.agent_calls(
            token.run_id().to_owned(),
            at.next_node.clone(),
            at.iteration,
            false,
        )?;
        if unknown.is_some() {
            return Ok(StepEnd::ended(FinishOutcome::Failed));
        }
    }
    match (answer, result) {
        (Ok(answer), Some(schema)) => Ok(
            match answer::read(&answer, schema, MAX_AGENT_ANSWER_BYTES) {
                Ok(result) => step.done(json!({"result":result})),
                Err(fault) => step.coded(FailureCode::AgentResultMismatch {
                    fault: Some(fault.words()),
                }),
            },
        ),
        (Ok(answer), None)
            if !answer.trim().is_empty() && answer.len() <= MAX_AGENT_ANSWER_BYTES =>
        {
            Ok(step.done(json!({"answer":answer})))
        }
        (Ok(_), None) => fail(FinishOutcome::Failed, "the answer is blank or too long"),
        (Err(AgentFailure::Unavailable), _) => fail(
            FinishOutcome::OutsideServiceUnavailable,
            "the persona cannot be reached",
        ),
        (Err(AgentFailure::Cancelled), _) => Ok(StepEnd::left(Driven::Lost)),
        (Err(AgentFailure::TimedOut), _) => {
            fail(FinishOutcome::TimedOut, "the step's deadline passed")
        }
        (Err(AgentFailure::TurnLimitReached), _) => Ok(step.coded(FailureCode::AgentTurnLimit)),
        (Err(AgentFailure::OutputLimit), _) => Ok(step.coded(FailureCode::AgentOutputLimit)),
        (Err(AgentFailure::AnswerOutOfBounds), Some(_)) => {
            Ok(step.coded(FailureCode::AgentResultMismatch { fault: None }))
        }
        (Err(AgentFailure::AnswerOutOfBounds), None) => {
            fail(FinishOutcome::Failed, "the answer is blank or too long")
        }
        (Err(AgentFailure::Rejected(reason)), _) => fail(FinishOutcome::Failed, reason),
    }
}
