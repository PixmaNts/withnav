//! The `tool` step: one call of an outside tool, recorded before it is sent and settled once.
//! [`Sending`] carries it to its answer.

use super::super::failure::FailureCode;
use super::course::loop_back;
use super::ending::Stop;
use super::reading::evaluate_all;
use super::sending::{Sending, record};
use super::step::{Step, StepEnd};
use super::{BOSCO, Driven};
use crate::engine::EngineError;
use crate::ports::actuator::EffectOutcome;
use crate::ports::tools::{
    TextAnswer as TextReply, ToolAnswer, ToolFailure, ToolRequest, declared_result,
};
use crate::run::END_NODE;
use crate::store::effects::{NEEDS_RULE, TEXT_TRUNCATED, ToolSettlement};
use crate::store::runs::FinishOutcome;
use bosco_core::app::WORKFLOW_SERVER;
use bosco_core::definitions::rights;
use bosco_core::definitions::workflow::{self as definition, Answer, TextAnswer, Tool};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::time::Duration;

/// A tool call: its `tool` object and where the run goes after it.
struct ToolCall<'a> {
    tool: &'a Tool,
    next_node: String,
    next_iteration: i64,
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
pub(super) fn structured_answer(answer: ToolAnswer, declared: &Value) -> Result<Value, Unusable> {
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
pub(super) fn text_answer(answer: TextReply, declared: &TextAnswer) -> Result<Value, Unusable> {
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
pub(super) fn read_answer<T>(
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
    expires_at: &mut i64,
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
    };
    let sites = rights::fetched_sites(steps).into_iter().flatten().collect();
    call_tool(step, call, expires_at, sites).await
}

/// Run one tool step: evaluate its arguments, call the tool, then record what it came to, once.
///
/// A usable answer is committed with the run's next position. Without one the run fails at the
/// step: as `Revoked` when the call was withheld (the version's right, the persona's grant or a
/// permission rule), `OutsideServiceUnavailable` when the tool could not be reached or a read got
/// no answer (both leave the workflow's failure streak alone), and `Failed` otherwise (an
/// argument, an error answer, an answer without the declared result), under a code when the
/// answer's text is not one the step declared. When a call that may have acted got no answer the
/// run is stopped with an incident. `sites` are those the run's definition writes for its `fetch`
/// steps.
async fn call_tool<'d>(
    step: &Step<'_, 'd>,
    call: ToolCall<'_>,
    expires_at: &mut i64,
    sites: BTreeSet<String>,
) -> Result<StepEnd<'d>, EngineError> {
    let Some(tools) = step.ports.tools.as_deref() else {
        return Ok(refused(
            step,
            FinishOutcome::OutsideServiceUnavailable,
            "the host gave no tools",
        ));
    };
    let Some(arguments) = evaluate_all(&call.tool.arguments, &step.reading.env()) else {
        let why = "an argument does not evaluate";
        return Ok(refused(step, FinishOutcome::Failed, why));
    };
    if let Some(reason) = tools.unfit(&call.tool.declared) {
        return Ok(StepEnd::unfit(reason, step.started));
    }
    let sending = Sending {
        tools,
        tool: call.tool,
        request: ToolRequest {
            persona: step.origin.persona.to_owned(),
            requester: step.token.run_id().to_owned(),
            server: call.tool.server.clone(),
            name: call.tool.name.clone(),
            step: is_app(call.tool).then(|| call.tool.declared.clone()),
            arguments,
            only_reads: false,
            sites,
            timeout: Duration::ZERO,
        },
        started: step.clock.monotonic_now(),
    };
    let outcome = match sending.outcome(step, expires_at).await? {
        Ok(outcome) => outcome,
        Err(end) => return Ok(end),
    };
    let (settlement, end) = settle(step, call, outcome, sending.elapsed(step));
    if !record(step, settlement).await? {
        return Ok(StepEnd::left(Driven::Lost));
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

/// The end of a step whose call does not leave, saying why in the log.
pub(super) fn refused<'d>(
    step: &Step<'_, 'd>,
    outcome: FinishOutcome,
    reason: &str,
) -> StepEnd<'d> {
    tracing::warn!(
        run_id = step.token.run_id(),
        step = %step.at.next_node,
        reason,
        "the tool step fails before its call"
    );
    StepEnd::ended(outcome)
}

/// Whether the tool is one of an app, which runs on this machine.
pub(super) fn is_app(tool: &Tool) -> bool {
    tool.server.starts_with(WORKFLOW_SERVER)
}

/// What came of a call: its answer, usable or not, or why there is none.
pub(super) type Outcome = EffectOutcome<Result<Value, Unusable>, ToolFailure>;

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
        // The app runs here and keeps a write once: nothing to ask the owner about.
        EffectOutcome::InDoubt if is_app(call.tool) => (
            Settled::Failed("the app gave no answer in time".into()),
            Failed,
        ),
        EffectOutcome::InDoubt => {
            let settlement = Settled::Unknown {
                reason: "MCP tool call outcome unknown; it is never sent again".into(),
                bosco: BOSCO.into(),
            };
            return (settlement, StepEnd::Stop(Stop::EndedByCall));
        }
    };
    (settlement, StepEnd::ended(outcome))
}
