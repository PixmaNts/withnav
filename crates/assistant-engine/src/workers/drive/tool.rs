//! The `tool` step: one call of an outside tool, recorded before it is sent and settled once.

use super::super::failure::FailureCode;
use super::course::loop_back;
use super::ending::Stop;
use super::reading::evaluate;
use super::step::{Step, StepEnd};
use super::{COORDINATOR, Driven, LEASE_MARGIN_MS, run_error};
use crate::engine::EngineError;
use crate::ports::actuator::EffectOutcome;
use crate::ports::tools::{TextAnswer, ToolAnswer, ToolFailure, ToolRequest, declared_result};
use crate::run::{END_NODE, RunError};
use crate::store::effects::{
    DispatchRefusal, NEEDS_RULE, TEXT_TRUNCATED, ToolDispatch, ToolSettlement, ToolTarget,
};
use crate::store::runs::FinishOutcome;
use assistant_core::definitions::rights::{self, NATIVE_SERVER};
use assistant_core::execution::EffectClass;
use assistant_core::extension::WORKFLOW_SERVER;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

/// What a tool call needs besides the step: its `tool` object, where the run goes after it
/// (node and iteration) and when the claim expires.
struct ToolCall<'a> {
    tool: &'a Value,
    next_node: String,
    next_iteration: i64,
    expires_at: i64,
    /// The sites the run's definition writes for its `fetch` steps.
    sites: BTreeSet<String>,
}

/// The most a step's stored result takes, serialised.
const MAX_TOOL_RESULT_BYTES: usize = 64 * 1024;

/// Why an answer that came back gives the step nothing: what is recorded on its call, and the
/// code shown in the run's path, when there is one.
pub(super) struct Unusable {
    pub(super) code: Option<FailureCode>,
    pub(super) reason: &'static str,
}

const fn unusable(reason: &'static str) -> Unusable {
    Unusable { code: None, reason }
}

/// The declared fields of a structured answer.
fn structured_answer(answer: ToolAnswer, declared: &Value) -> Result<Value, Unusable> {
    if answer.is_error {
        return Err(unusable("the tool answered with an error"));
    }
    let Some(structured) = answer.structured else {
        return Err(unusable("the answer holds no structured content"));
    };
    declared_result(&structured, declared, MAX_TOOL_RESULT_BYTES)
        .ok_or(unusable("the answer does not hold the declared result"))
}

/// The bounded text of an answer, as `declared` keeps it: whole, or cut at a character and
/// marked `truncated`. The text is outside data and is stored as a string whatever it holds.
fn text_answer(answer: TextAnswer, declared: &Value) -> Result<Value, Unusable> {
    if answer.is_error {
        return Err(unusable("the tool answered with an error"));
    }
    let Some(mut text) = answer.text else {
        return Err(Unusable {
            code: Some(FailureCode::ToolTextMissing),
            reason: "the answer holds no text",
        });
    };
    const TOO_LONG: Unusable = Unusable {
        code: Some(FailureCode::ToolTextTooLong),
        reason: "the answer's text is longer than declared",
    };
    let max = declared["max_bytes"]
        .as_u64()
        .and_then(|max| usize::try_from(max).ok())
        .unwrap_or(0);
    let truncated = answer.cut || text.len() > max;
    if truncated && declared["too_long"] != "truncate" {
        return Err(TOO_LONG);
    }
    text.truncate(text.floor_char_boundary(max));
    let kept = json!({"text": text, "truncated": truncated});
    if kept.to_string().len() > MAX_TOOL_RESULT_BYTES {
        return Err(TOO_LONG);
    }
    Ok(kept)
}

/// `outcome` with its answer read by `read`; a call that gave none stays as it is.
fn read_answer<T>(
    outcome: EffectOutcome<T, ToolFailure>,
    read: impl FnOnce(T) -> Result<Value, Unusable>,
) -> EffectOutcome<Result<Value, Unusable>, ToolFailure> {
    match outcome {
        EffectOutcome::Succeeded(answer) => EffectOutcome::Succeeded(read(answer)),
        EffectOutcome::Failed(failure) => EffectOutcome::Failed(failure),
        EffectOutcome::InDoubt => EffectOutcome::InDoubt,
    }
}

/// A `tool` step: the run's next position is settled first, as the call's answer is committed
/// with it.
pub(super) async fn tool_step<'d>(
    step: &Step<'_, 'd>,
    tool: &Value,
    steps: &'d Value,
    loop_step: Option<&'d Value>,
    expires_at: i64,
) -> Result<StepEnd<'d>, EngineError> {
    let Some((next, next_iteration)) = loop_back(
        steps,
        loop_step,
        step.at,
        step.reading,
        step.then,
        step.iteration(),
    ) else {
        return Ok(StepEnd::ended(FinishOutcome::Failed));
    };
    let call = ToolCall {
        tool,
        next_node: next.unwrap_or(END_NODE).to_owned(),
        next_iteration,
        expires_at,
        sites: rights::fetched_sites(steps).into_iter().flatten().collect(),
    };
    call_tool(step, call).await
}

/// Run one tool step: evaluate its arguments, record the call as dispatching under the run's
/// claim and the version's right (the permit), call the host outside any transaction within
/// the run's allowance and the claim's lease, then record what it came to, once.
///
/// A usable answer is committed with the run's next position. Without one the run fails at the
/// step: as `Revoked` when the call was withheld (the version's right, the persona's grant or a
/// permission rule), `OutsideServiceUnavailable` when the tool could not be reached (both leave
/// the workflow's failure streak alone), and `Failed` otherwise (an argument, an error answer, an
/// answer without the declared result), under a code when the answer's text is not one the step
/// declared. When the outcome is unknown the run is stopped with an incident and the call is
/// never resent.
async fn call_tool<'d>(
    step: &Step<'_, 'd>,
    call: ToolCall<'_>,
) -> Result<StepEnd<'d>, EngineError> {
    let Step {
        store,
        token,
        at,
        reading,
        ..
    } = *step;
    let clock = step.clock.clone();
    let tools = step.ports.tools.as_deref();
    let refuse = |outcome: FinishOutcome, reason: &str| {
        tracing::warn!(
            run_id = token.run_id(),
            step = %at.next_node,
            reason,
            "the tool step fails before any call"
        );
        Ok(StepEnd::ended(outcome))
    };
    let Some(tools) = tools else {
        return refuse(
            FinishOutcome::OutsideServiceUnavailable,
            "the host gave no tools",
        );
    };
    let env = reading.env();
    let arguments = call.tool["arguments"].as_object().and_then(|arguments| {
        arguments
            .iter()
            .map(|(name, expression)| Some((name.clone(), evaluate(expression, &env)?)))
            .collect::<Option<Map<String, Value>>>()
    });
    let Some(arguments) = arguments else {
        return refuse(FinishOutcome::Failed, "an argument does not evaluate");
    };
    if let Some(reason) = tools.unfit(call.tool) {
        return Ok(StepEnd::unfit(reason, step.started));
    }
    let now = crate::run::clock_ms(clock.as_ref()).map_err(run_error)?;
    let budget = at.remaining_ms.min(
        call.expires_at
            .saturating_sub(now)
            .saturating_sub(LEASE_MARGIN_MS),
    );
    let Some(budget) = u64::try_from(budget).ok().filter(|ms| *ms > 0) else {
        return refuse(
            FinishOutcome::Failed,
            "no time is left in the run's allowance or the claim's lease",
        );
    };
    let native = call.tool.get("native").and_then(Value::as_str);
    let (server, name) = match native {
        Some(name) => (NATIVE_SERVER, name),
        None => (
            call.tool["server"].as_str().unwrap_or_default(),
            call.tool["name"].as_str().unwrap_or_default(),
        ),
    };
    let effect_id = crate::ids::tool_effect(token.run_id(), &at.next_node, at.iteration);
    let extension = server.starts_with(WORKFLOW_SERVER);
    let class = match (native, extension) {
        (Some(_), _) => EffectClass::Read,
        (None, false) => EffectClass::NonIdempotent,
        (None, true) if call.tool["access"] == "read" => EffectClass::Read,
        (None, true) => EffectClass::Idempotent,
    };
    let dispatch = ToolDispatch {
        class,
        token: token.clone(),
        effect_id: effect_id.clone(),
        node_id: at.next_node.clone(),
        iteration: at.iteration,
        tool: match native {
            Some(name) => ToolTarget::Native(name.to_owned()),
            None => ToolTarget::Mcp(format!("{server}/{name}")),
        },
    };
    let permit = match store.begin_tool_effect(dispatch, clock.clone()).await {
        Ok(Ok(permit)) => permit,
        Ok(Err(DispatchRefusal::Cancelled)) => {
            return refuse(FinishOutcome::Cancelled, "the owner cancelled the run");
        }
        // Said by the transaction that would have recorded the call, after every other refusal.
        Ok(Err(DispatchRefusal::PersonaPaused)) => {
            return Ok(StepEnd::held());
        }
        Ok(Err(DispatchRefusal::Withdrawn(reason))) => {
            return refuse(FinishOutcome::Revoked, reason);
        }
        Ok(Err(DispatchRefusal::Attempted)) => {
            return refuse(
                FinishOutcome::Failed,
                "this step's call was already attempted",
            );
        }
        Err(RunError::StaleClaim) => return Ok(StepEnd::left(Driven::Lost)),
        Err(error) => return Err(run_error(error)),
    };
    let timeout = std::time::Duration::from_millis(budget);
    let request = ToolRequest {
        persona: step.origin.persona.to_owned(),
        requester: token.run_id().to_owned(),
        server: server.to_owned(),
        name: name.to_owned(),
        step: extension.then(|| call.tool.clone()),
        arguments,
        sites: call.sites,
        timeout,
    };
    let started = clock.monotonic_now();
    // The host gives up at `timeout`; this bound only covers a host that does not.
    let bound = timeout + std::time::Duration::from_millis(1_000);
    let outcome = match call.tool.get("text") {
        Some(declared) => read_answer(
            tokio::time::timeout(bound, tools.perform_text(permit, request))
                .await
                .unwrap_or(EffectOutcome::InDoubt),
            |answer| text_answer(answer, declared),
        ),
        None => read_answer(
            tokio::time::timeout(
                bound,
                crate::steps::actions::execute_tool(tools, permit, request),
            )
            .await
            .unwrap_or(EffectOutcome::InDoubt),
            |answer| structured_answer(answer, &call.tool["result"]),
        ),
    };
    let elapsed = clock
        .monotonic_now()
        .checked_duration_since(started)
        .unwrap_or_default();
    let mut committed = None;
    let mut failed = FinishOutcome::Failed;
    let mut code = None;
    let mut unfit = None;
    let settlement = match outcome {
        EffectOutcome::Succeeded(Ok(result)) => {
            let settlement = ToolSettlement::Sent {
                outcome: if call.tool.get("text").is_some() && result["truncated"] == true {
                    TEXT_TRUNCATED
                } else {
                    "answered"
                },
                result: result.to_string(),
                next_node: call.next_node,
                next_iteration: call.next_iteration,
                elapsed,
            };
            committed = Some(result);
            settlement
        }
        EffectOutcome::Succeeded(Err(unusable)) => {
            code = unusable.code;
            ToolSettlement::Unusable(unusable.reason.into())
        }
        EffectOutcome::Failed(ToolFailure::Refused(reason)) => {
            failed = FinishOutcome::Revoked;
            ToolSettlement::Refused(reason)
        }
        EffectOutcome::Failed(ToolFailure::NeedsRule(rule)) => {
            failed = FinishOutcome::Revoked;
            ToolSettlement::Refused(format!("{NEEDS_RULE}{rule}"))
        }
        EffectOutcome::Failed(ToolFailure::Unavailable(reason)) => {
            failed = FinishOutcome::OutsideServiceUnavailable;
            ToolSettlement::Refused(reason)
        }
        EffectOutcome::Failed(ToolFailure::NoAnswer(reason)) => {
            failed = FinishOutcome::OutsideServiceUnavailable;
            ToolSettlement::Failed(reason)
        }
        EffectOutcome::Failed(ToolFailure::Invalid(reason)) => ToolSettlement::Refused(reason),
        EffectOutcome::Failed(ToolFailure::Unfit(reason)) => {
            unfit = Some(reason.clone());
            ToolSettlement::Refused(reason)
        }
        EffectOutcome::Failed(ToolFailure::Rejected(code)) => {
            ToolSettlement::Failed(format!("the server rejected the call (JSON-RPC {code})"))
        }
        // A native tool a step may call only reads: without an answer nothing is in doubt.
        EffectOutcome::InDoubt if native.is_some() => {
            failed = FinishOutcome::OutsideServiceUnavailable;
            ToolSettlement::Failed("the native tool gave no answer in time".into())
        }
        // Nothing left Bosco, and the step is never resent: nothing to ask the owner about.
        EffectOutcome::InDoubt if extension => {
            ToolSettlement::Failed("the extension gave no answer in time".into())
        }
        EffectOutcome::InDoubt => ToolSettlement::Unknown {
            reason: "MCP tool call outcome unknown; it is never sent again".into(),
            coordinator: COORDINATOR.into(),
        },
    };
    let stopped = matches!(settlement, ToolSettlement::Unknown { .. });
    match store
        .settle_tool(token.clone(), effect_id, settlement, clock)
        .await
    {
        Ok(()) => {}
        Err(RunError::StaleClaim) => return Ok(StepEnd::left(Driven::Lost)),
        Err(error) => return Err(run_error(error)),
    }
    if let Some(reason) = unfit {
        return Ok(StepEnd::unfit(reason, step.started));
    }
    Ok(match committed {
        Some(result) => StepEnd::Recorded(result),
        None if stopped => StepEnd::Stop(Stop::EndedByCall),
        None => {
            tracing::warn!(
                run_id = token.run_id(),
                step = %at.next_node,
                "the tool call did not give a usable answer; the run fails at its step"
            );
            match code {
                Some(code) => step.coded(code),
                None => StepEnd::ended(failed),
            }
        }
    })
}
