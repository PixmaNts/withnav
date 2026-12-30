//! The call of a `tool` step on its way to its answer: noted each time before it leaves, sent
//! within the time left, and sent again while no answer comes, as
//! [`EffectClass::may_leave_again`] allows.

use super::step::{Step, StepEnd, lease_left, renewed};
use super::tool::{Outcome, is_app, read_answer, refused, structured_answer, text_answer};
use super::{Driven, LEASE_MS, run_error};
use crate::Permit;
use crate::engine::EngineError;
use crate::ports::actuator::EffectOutcome;
use crate::ports::tools::{PersonaTools, ToolFailure, ToolRequest};
use crate::run::RunError;
use crate::store::effects::{
    Departure, DispatchRefusal, NO_ANSWER, ToolDispatch, ToolSettlement, ToolTarget,
};
use crate::store::runs::FinishOutcome;
use bosco_core::definitions::workflow::{Answer, Tool};
use bosco_core::execution::{Cut, EffectClass, PAUSE_BEFORE_AGAIN};
use std::time::{Duration, Instant};

fn is_silent(outcome: &Outcome) -> bool {
    matches!(
        outcome,
        EffectOutcome::InDoubt | EffectOutcome::Failed(ToolFailure::NoAnswer(_))
    )
}

/// A step's call on its way to its answer.
pub(super) struct Sending<'a> {
    pub(super) tools: &'a dyn PersonaTools,
    pub(super) tool: &'a Tool,
    /// Its timeout, and whether it only reads, are set each time it leaves.
    pub(super) request: ToolRequest,
    pub(super) started: Instant,
}

impl Sending<'_> {
    /// What the call comes to, sent again while it gets no answer and may leave again; or the end
    /// of a step whose call is withheld. A read that got no answer is `NoAnswer`, never in doubt.
    pub(super) async fn outcome<'d>(
        &self,
        step: &Step<'_, 'd>,
        expires_at: &mut i64,
    ) -> Result<Result<Outcome, StepEnd<'d>>, EngineError> {
        let no_answer = || EffectOutcome::Failed(ToolFailure::NoAnswer(NO_ANSWER.into()));
        let mut left_before = false;
        loop {
            let (persona, tool) = (step.origin.persona, self.tool);
            self.tools.ready(persona, &tool.server, &tool.name).await;
            let Some(timeout) = self.time_left(step, *expires_at)? else {
                let why = "no time is left in the run's allowance or the claim's lease";
                return Ok(if left_before {
                    Ok(no_answer())
                } else {
                    Err(refused(step, FinishOutcome::Failed, why))
                });
            };
            let class = self.class(step);
            let Departure { permit, sent } = match self.leave(step, class).await? {
                Ok(departure) => departure,
                Err(end) => return Ok(Err(end)),
            };
            let outcome = self.send(permit, class, timeout).await;
            if !is_silent(&outcome) {
                return Ok(Ok(outcome));
            }
            if !class.may_leave_again(Cut::Silence, sent) {
                let read = class == EffectClass::Read;
                return Ok(Ok(if read { no_answer() } else { outcome }));
            }
            left_before = true;
            if !record(step, ToolSettlement::AskAgain).await? {
                return Ok(Err(StepEnd::left(Driven::Lost)));
            }
            tokio::time::sleep(PAUSE_BEFORE_AGAIN).await;
            let Some(expiry) = renewed(step.store, step.token, step.clock, LEASE_MS).await? else {
                return Ok(Err(StepEnd::left(Driven::Lost)));
            };
            *expires_at = expiry;
        }
    }

    /// What the call does, as its tool says now: an app in the step the owner approved, any other
    /// through the host.
    fn class(&self, step: &Step<'_, '_>) -> EffectClass {
        let tool = self.tool;
        if is_app(tool) {
            match tool.access.as_deref() {
                Some("read") => EffectClass::Read,
                _ => EffectClass::Idempotent,
            }
        } else {
            let persona = step.origin.persona;
            EffectClass::of_tool(self.tools.only_reads(persona, &tool.server, &tool.name))
        }
    }

    pub(super) fn elapsed(&self, step: &Step<'_, '_>) -> Duration {
        step.clock
            .monotonic_now()
            .checked_duration_since(self.started)
            .unwrap_or_default()
    }

    /// How long the call may take now, within the run's allowance and the claim's lease.
    fn time_left(
        &self,
        step: &Step<'_, '_>,
        expires_at: i64,
    ) -> Result<Option<Duration>, EngineError> {
        let spent = i64::try_from(self.elapsed(step).as_millis()).unwrap_or(i64::MAX);
        let allowed = step.at.remaining_ms.saturating_sub(spent);
        let left = allowed.min(lease_left(expires_at, step.now()?));
        Ok(u64::try_from(left)
            .ok()
            .filter(|ms| *ms > 0)
            .map(Duration::from_millis))
    }

    /// Record the call as leaving, under the run's claim and the version's right.
    async fn leave<'d>(
        &self,
        step: &Step<'_, 'd>,
        class: EffectClass,
    ) -> Result<Result<Departure, StepEnd<'d>>, EngineError> {
        let dispatch = ToolDispatch {
            token: step.token.clone(),
            effect_id: effect_id(step),
            node_id: step.at.next_node.clone(),
            iteration: step.at.iteration,
            tool: ToolTarget::called(self.tool),
            class,
        };
        let refusal = match step
            .store
            .begin_tool_effect(dispatch, step.clock.clone())
            .await
        {
            Ok(Ok(departure)) => return Ok(Ok(departure)),
            Ok(Err(refusal)) => refusal,
            Err(RunError::StaleClaim) => return Ok(Err(StepEnd::left(Driven::Lost))),
            Err(error) => return Err(run_error(error)),
        };
        use FinishOutcome::{Cancelled, Failed, OutsideServiceUnavailable, Revoked};
        let (outcome, reason) = match refusal {
            DispatchRefusal::Cancelled => (Cancelled, "the owner cancelled the run"),
            // Said by the transaction that would have recorded the call, after every other refusal.
            DispatchRefusal::PersonaPaused => return Ok(Err(StepEnd::held())),
            DispatchRefusal::Withdrawn(reason) => (Revoked, reason),
            DispatchRefusal::Attempted => (Failed, "this step's call was already attempted"),
            DispatchRefusal::Unanswered => (OutsideServiceUnavailable, NO_ANSWER),
        };
        Ok(Err(refused(step, outcome, reason)))
    }

    /// Send the call once and read its answer as the step declares it.
    async fn send(&self, permit: Permit, class: EffectClass, timeout: Duration) -> Outcome {
        // The host gives up at the request's timeout; this bound only covers a host that does not.
        let bound = timeout + Duration::from_secs(1);
        let request = ToolRequest {
            only_reads: class == EffectClass::Read,
            timeout,
            ..self.request.clone()
        };
        let tools = self.tools;
        match &self.tool.answer {
            Answer::Text(declared) => read_answer(
                tokio::time::timeout(bound, tools.perform_text(permit, request))
                    .await
                    .unwrap_or(EffectOutcome::InDoubt),
                |answer| text_answer(answer, declared),
            ),
            Answer::Fields(_) => read_answer(
                tokio::time::timeout(
                    bound,
                    crate::steps::actions::execute_tool(tools, permit, request),
                )
                .await
                .unwrap_or(EffectOutcome::InDoubt),
                |answer| structured_answer(answer, &self.tool.declared["result"]),
            ),
        }
    }
}

fn effect_id(step: &Step<'_, '_>) -> String {
    crate::ids::tool_effect(step.token.run_id(), &step.at.next_node, step.at.iteration)
}

/// Record what the step's call came to; false when the run's claim is lost.
pub(super) async fn record(
    step: &Step<'_, '_>,
    settlement: ToolSettlement,
) -> Result<bool, EngineError> {
    match step
        .store
        .settle_tool(
            step.token.clone(),
            effect_id(step),
            settlement,
            step.clock.clone(),
        )
        .await
    {
        Ok(()) => Ok(true),
        Err(RunError::StaleClaim) => Ok(false),
        Err(error) => Err(run_error(error)),
    }
}
