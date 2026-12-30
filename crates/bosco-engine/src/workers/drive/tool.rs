//! The `tool` step: one call of an outside tool, recorded before it is sent and settled once.

use super::super::failure::FailureCode;
use super::course::loop_back;
use super::ending::Stop;
use super::reading::evaluate_all;
use super::step::{Step, StepEnd, lease_left};
use super::{BOSCO, Driven, run_error};
use crate::engine::EngineError;
use crate::guard::Permit;
use crate::ports::actuator::EffectOutcome;
use crate::ports::tools::{
    PersonaTools, TextAnswer as TextReply, ToolAnswer, ToolFailure, ToolRequest, declared_result,
};
use crate::run::{END_NODE, RunError};
use crate::store::effects::{
    DispatchRefusal, NEEDS_RULE, TEXT_TRUNCATED, ToolDispatch, ToolSettlement, ToolTarget,
};
use crate::store::runs::FinishOutcome;
use bosco_core::app::WORKFLOW_SERVER;
use bosco_core::definitions::rights::{self, NATIVE_SERVER};
use bosco_core::definitions::workflow::{self as definition, Answer, TextAnswer, Tool};
use bosco_core::execution::EffectClass;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::time::Duration;

/// What a tool call needs besides the step: its `tool` object, where the run goes after it
/// (node and iteration) and when the claim expires.
struct ToolCall<'a> {
    tool: &'a Tool,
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
fn text_answer(answer: TextReply, declared: &TextAnswer) -> Result<Value, Unusable> {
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
    let max = usize::try_from(declared.max_bytes).unwrap_or(0);
    let truncated = answer.cut || text.len() > max;
    if truncated && declared.too_long != "truncate" {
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
    tool: &Tool,
    steps: &'d [definition::Step],
    loop_step: Option<&'d definition::Step>,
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
    mut call: ToolCall<'_>,
) -> Result<StepEnd<'d>, EngineError> {
    let refuse = |outcome: FinishOutcome, reason: &str| {
        tracing::warn!(
            run_id = step.token.run_id(),
            step = %step.at.next_node,
            reason,
            "the tool step fails before any call"
        );
        Ok(StepEnd::ended(outcome))
    };
    let Some(tools) = step.ports.tools.as_deref() else {
        return refuse(
            FinishOutcome::OutsideServiceUnavailable,
            "the host gave no tools",
        );
    };
    let Some(arguments) = evaluate_all(&call.tool.arguments, &step.reading.env()) else {
        return refuse(FinishOutcome::Failed, "an argument does not evaluate");
    };
    if let Some(reason) = tools.unfit(&call.tool.declared) {
        return Ok(StepEnd::unfit(reason, step.started));
    }
    let budget = step
        .at
        .remaining_ms
        .min(lease_left(call.expires_at, step.now()?));
    let Some(budget) = u64::try_from(budget).ok().filter(|ms| *ms > 0) else {
        return refuse(
            FinishOutcome::Failed,
            "no time is left in the run's allowance or the claim's lease",
        );
    };

    let dispatch = dispatch(step, call.tool);
    let effect_id = dispatch.effect_id.clone();
    let permit = match step
        .store
        .begin_tool_effect(dispatch, step.clock.clone())
        .await
    {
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

    let started = step.clock.monotonic_now();
    let request = ToolRequest {
        persona: step.origin.persona.to_owned(),
        requester: step.token.run_id().to_owned(),
        server: call.tool.server.clone(),
        name: call.tool.name.clone(),
        step: (Destination::of(call.tool) == Destination::App).then(|| call.tool.declared.clone()),
        arguments,
        sites: std::mem::take(&mut call.sites),
        timeout: Duration::from_millis(budget),
    };
    let outcome = send(tools, permit, request, call.tool).await;
    let elapsed = step
        .clock
        .monotonic_now()
        .checked_duration_since(started)
        .unwrap_or_default();

    let (settlement, end) = settle(step, call, outcome, elapsed);
    match step
        .store
        .settle_tool(
            step.token.clone(),
            effect_id,
            settlement,
            step.clock.clone(),
        )
        .await
    {
        Ok(()) => {}
        Err(RunError::StaleClaim) => return Ok(StepEnd::left(Driven::Lost)),
        Err(error) => return Err(run_error(error)),
    }
    // An app that no longer fits its step is said in the run's path alone.
    let unusable = match &end {
        StepEnd::Stop(Stop::Finish(_)) => true,
        StepEnd::Stop(Stop::Fail { code, .. }) => !matches!(code, FailureCode::AppUnfit(_)),
        _ => false,
    };
    if unusable {
        tracing::warn!(
            run_id = step.token.run_id(),
            step = %step.at.next_node,
            "the tool call did not give a usable answer; the run fails at its step"
        );
    }
    Ok(end)
}

/// Where a call goes, which says what it may have done when no answer comes back.
#[derive(Clone, Copy, PartialEq)]
enum Destination {
    /// A tool of Bosco's own; those a step may call only read.
    Native,
    /// An app, which runs on this machine and keeps a write once under its effect's name.
    App,
    /// An MCP server, outside.
    Server,
}

impl Destination {
    fn of(tool: &Tool) -> Self {
        match tool.server.as_str() {
            NATIVE_SERVER => Self::Native,
            server if server.starts_with(WORKFLOW_SERVER) => Self::App,
            _ => Self::Server,
        }
    }
}

/// What is recorded of the call before it is sent.
fn dispatch(step: &Step<'_, '_>, tool: &Tool) -> ToolDispatch {
    let destination = Destination::of(tool);
    let at = step.at;
    ToolDispatch {
        class: match destination {
            Destination::Native => EffectClass::Read,
            Destination::App if tool.access.as_deref() == Some("read") => EffectClass::Read,
            Destination::App => EffectClass::Idempotent,
            Destination::Server => EffectClass::NonIdempotent,
        },
        token: step.token.clone(),
        effect_id: crate::ids::tool_effect(step.token.run_id(), &at.next_node, at.iteration),
        node_id: at.next_node.clone(),
        iteration: at.iteration,
        tool: match destination {
            Destination::Native => ToolTarget::Native(tool.name.clone()),
            Destination::App | Destination::Server => {
                ToolTarget::Mcp(format!("{}/{}", tool.server, tool.name))
            }
        },
    }
}

/// What came of a call: its answer, usable or not, or why there is none.
type Outcome = EffectOutcome<Result<Value, Unusable>, ToolFailure>;

/// Send the call once and read its answer as the step declares it.
async fn send(
    tools: &dyn PersonaTools,
    permit: Permit,
    request: ToolRequest,
    tool: &Tool,
) -> Outcome {
    // The host gives up at the request's timeout; this bound only covers a host that does not.
    let bound = request.timeout + Duration::from_secs(1);
    match &tool.answer {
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
            |answer| structured_answer(answer, &tool.declared["result"]),
        ),
    }
}

/// What is recorded of `outcome`, and what the step comes to once it is.
fn settle<'d>(
    step: &Step<'_, 'd>,
    call: ToolCall<'_>,
    outcome: Outcome,
    elapsed: Duration,
) -> (ToolSettlement, StepEnd<'d>) {
    use FinishOutcome::{Failed, OutsideServiceUnavailable, Revoked};
    use ToolSettlement as Settled;
    let (settlement, outcome) = match outcome {
        EffectOutcome::Succeeded(Ok(result)) => {
            let settlement = Settled::Sent {
                outcome: if matches!(call.tool.answer, Answer::Text(_))
                    && result["truncated"] == true
                {
                    TEXT_TRUNCATED
                } else {
                    "answered"
                },
                result: result.to_string(),
                next_node: call.next_node,
                next_iteration: call.next_iteration,
                elapsed,
            };
            return (settlement, StepEnd::Recorded(result));
        }
        EffectOutcome::Succeeded(Err(Unusable { code, reason })) => {
            let settlement = Settled::Unusable(reason.into());
            match code {
                Some(code) => return (settlement, step.coded(code)),
                None => (settlement, Failed),
            }
        }
        EffectOutcome::Failed(ToolFailure::Unfit(reason)) => {
            let end = StepEnd::unfit(reason.clone(), step.started);
            return (Settled::Refused(reason), end);
        }
        EffectOutcome::Failed(ToolFailure::Refused(reason)) => (Settled::Refused(reason), Revoked),
        EffectOutcome::Failed(ToolFailure::NeedsRule(rule)) => {
            (Settled::Refused(format!("{NEEDS_RULE}{rule}")), Revoked)
        }
        EffectOutcome::Failed(ToolFailure::Unavailable(reason)) => {
            (Settled::Refused(reason), OutsideServiceUnavailable)
        }
        EffectOutcome::Failed(ToolFailure::NoAnswer(reason)) => {
            (Settled::Failed(reason), OutsideServiceUnavailable)
        }
        EffectOutcome::Failed(ToolFailure::Invalid(reason)) => (Settled::Refused(reason), Failed),
        EffectOutcome::Failed(ToolFailure::Rejected(code)) => (
            Settled::Failed(format!("the server rejected the call (JSON-RPC {code})")),
            Failed,
        ),
        EffectOutcome::InDoubt => match Destination::of(call.tool) {
            // It only reads: without an answer nothing is in doubt.
            Destination::Native => (
                Settled::Failed("the native tool gave no answer in time".into()),
                OutsideServiceUnavailable,
            ),
            // Nothing left Bosco, and the step is never resent: nothing to ask the owner about.
            Destination::App => (
                Settled::Failed("the app gave no answer in time".into()),
                Failed,
            ),
            Destination::Server => {
                let settlement = Settled::Unknown {
                    reason: "MCP tool call outcome unknown; it is never sent again".into(),
                    bosco: BOSCO.into(),
                };
                return (settlement, StepEnd::Stop(Stop::EndedByCall));
            }
        },
    };
    (settlement, StepEnd::ended(outcome))
}
