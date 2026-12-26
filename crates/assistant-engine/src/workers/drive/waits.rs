//! The steps that may park a run: a question to the owner, an instant and a called workflow.

use super::super::choose;
use super::super::failure::FailureCode;
use super::reading::{Reading, evaluate, evaluate_value, value_to_json};
use super::step::{Step, StepEnd};
use super::{Driven, run_error};
use crate::cards::{CardRules, NewCard, Subject};
use crate::engine::EngineError;
use crate::ports::clock::Clock;
use crate::run::{ClaimToken, RunError, RunPosition};
use crate::store::Store;
use crate::store::runs::FinishOutcome;
use assistant_core::definitions::blocks;
use assistant_core::n0::eval;
use assistant_core::time::instant;
use serde_json::{Value, json};
use std::sync::Arc;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// How an `ask` step resolved on its card's state.
enum AskStep {
    /// A card was created (or is still pending): the run is now `waiting`, worker released.
    Waited,
    /// The owner chose this option: continue into `on_answer[option]`. With a list, the option is
    /// the number of the item and the item comes with it, as the card froze it.
    Answered(String, Option<Value>),
    /// The list to choose from was empty: continue into `on_refused` without a card.
    Nothing,
    /// The owner refused, or the card expired: continue into `on_refused`.
    Refused,
    /// The card was withdrawn: the run it asked for was cancelled.
    Cancelled,
    /// The context could not be shown: the run fails without a card.
    Failed(FinishOutcome),
    /// The list could not be offered: the run fails without a card, saying why.
    Code(FailureCode),
    /// The claim was lost under the driver.
    Lost,
}

/// A test case's canned answer to an `ask` step: the chosen option when the step offers it, a
/// refusal for `None`; an option the step does not offer fails the run as a card would refuse it.
fn canned_ask(ask: &Value, choice: Option<&str>, env: &eval::Env) -> AskStep {
    if ask.get("choose").is_some() {
        let items = match prepare(ask, env) {
            Ok((_, Some(listed))) => listed.items,
            Ok((_, None)) => return AskStep::Failed(FinishOutcome::Failed),
            Err(AskStep::Nothing) if choice.is_some() => {
                return AskStep::Code(FailureCode::ChooseFixtureUnlisted);
            }
            Err(step) => return step,
        };
        let item = choice
            .and_then(|number| number.parse::<usize>().ok())
            .and_then(|number| number.checked_sub(1))
            .and_then(|index| items.get(index));
        return match (choice, item) {
            (Some(number), Some(item)) => AskStep::Answered(number.to_owned(), Some(item.clone())),
            (Some(_), None) => AskStep::Code(FailureCode::ChooseFixtureUnlisted),
            (None, _) => AskStep::Refused,
        };
    }
    let Some(option) = choice else {
        return AskStep::Refused;
    };
    let offered = ask["options"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|offer| offer.as_str() == Some(option));
    if offered {
        AskStep::Answered(option.to_owned(), None)
    } else {
        AskStep::Failed(FinishOutcome::Failed)
    }
}

/// The most bytes an `ask` step's evaluated context may take, serialised: a card shows a short,
/// whole question, never an unbounded dump of event data.
const MAX_ASK_CONTEXT_BYTES: usize = 16 * 1024;

/// What a question needs before it can be put: its context and, to choose from, its list. The list
/// is settled first: an empty one asks nothing, so a context that could not be shown is never
/// read. A run, a test case and a replay all prepare a list here.
fn prepare(ask: &Value, env: &eval::Env) -> Result<(Value, Option<choose::Listed>), AskStep> {
    let listed = match ask.get("choose") {
        Some(choose) => match choose::listed(choose, env) {
            Ok(listed) if listed.items.is_empty() => return Err(AskStep::Nothing),
            Ok(listed) => Some(listed),
            Err(code) => return Err(AskStep::Code(code)),
        },
        None => None,
    };
    let context = evaluate_value(ask.get("context").unwrap_or(&Value::Null), env)
        .and_then(|value| value_to_json(&value))
        .filter(|context| context.to_string().len() <= MAX_ASK_CONTEXT_BYTES);
    match context {
        Some(context) => Ok((context, listed)),
        None => Err(AskStep::Failed(FinishOutcome::Failed)),
    }
}

/// Park a run at its `ask` step behind a card, or read the card that already answers it. The
/// context is evaluated here: a value that does not evaluate, or whose JSON does not fit a card,
/// fails the run without a card, exactly as an invalid expression would.
async fn drive_ask(
    store: &Store,
    token: &ClaimToken,
    at: &RunPosition,
    ask: &Value,
    reading: &Reading,
    clock: Arc<dyn Clock>,
    rules: &CardRules,
) -> Result<AskStep, EngineError> {
    let (context, listed) = match prepare(ask, &reading.env()) {
        Ok(prepared) => prepared,
        Err(step) => return Ok(step),
    };
    let options: Vec<String> = match &listed {
        Some(listed) => (1..=listed.items.len()).map(|n| n.to_string()).collect(),
        None => ask["options"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
    };
    let urgent = ask.get("urgent").and_then(Value::as_bool).unwrap_or(false);
    let mut request = json!({"context": context, "options": options});
    if urgent {
        request["urgent"] = json!(true);
    }
    if let Some(listed) = listed {
        request["choose"] = json!({
            "items": listed.items, "shown": listed.shown, "unshown": listed.unshown
        });
    }
    let iteration = u64::try_from(at.iteration).unwrap_or_default();
    let card = NewCard {
        id: crate::engine::fresh_id("card", clock.now()),
        request_id: format!("ask:{}:{}:{iteration}", token.run_id(), at.next_node),
        subject: Subject::Step {
            run_id: token.run_id().to_owned(),
            node_id: at.next_node.clone(),
            iteration,
        },
        request,
        options,
        urgent,
    };
    match store.run_ask(clock, rules, token, card).await {
        Ok(crate::store::cards::AskResolved::Wait) => Ok(AskStep::Waited),
        Ok(crate::store::cards::AskResolved::Answered(option, request)) => {
            // The item is read from the card, never from the list as computed now.
            let item = option
                .parse::<usize>()
                .ok()
                .and_then(|number| number.checked_sub(1))
                .and_then(|index| request.pointer(&format!("/choose/items/{index}")))
                .cloned();
            Ok(AskStep::Answered(option, item))
        }
        Ok(crate::store::cards::AskResolved::Refused) => Ok(AskStep::Refused),
        Ok(crate::store::cards::AskResolved::Withdrawn) => Ok(AskStep::Cancelled),
        Err(RunError::StaleClaim) => Ok(AskStep::Lost),
        Err(error) => Err(run_error(error)),
    }
}

/// An `ask` step: put its question, or read what its card answers, and go down the matching arm.
pub(super) async fn ask_step<'d>(
    step: &Step<'_, 'd>,
    ask: &'d Value,
    rules: &CardRules,
) -> Result<StepEnd<'d>, EngineError> {
    let canned = step.ports.canned.as_deref();
    if ask.get("choose").is_some()
        && canned.is_some_and(|c| c.stops_at_lists)
        && prepare(ask, &step.reading.env()).is_ok()
    {
        return Ok(StepEnd::left(Driven::Stopped));
    }
    let asked = match canned.and_then(|c| c.asks.get(&step.at.next_node)) {
        Some(choice) => canned_ask(ask, choice.as_deref(), &step.reading.env()),
        None => {
            let clock = step.clock.clone();
            drive_ask(
                step.store,
                step.token,
                step.at,
                ask,
                step.reading,
                clock,
                rules,
            )
            .await?
        }
    };
    let refused = || {
        ask.pointer("/on_refused")
            .and_then(blocks::first)
            .or(step.then)
    };
    Ok(match asked {
        AskStep::Waited => StepEnd::left(Driven::Waited),
        AskStep::Answered(option, item) => {
            let arm = if item.is_some() { "chosen" } else { &option };
            let next = ask
                .pointer("/on_answer")
                .and_then(Value::as_object)
                .and_then(|answers| answers.get(arm))
                .and_then(blocks::first)
                .or(step.then);
            let mut result = json!({"answer": option});
            if let Some(item) = item {
                result["item"] = item;
            }
            step.goes(next, result)
        }
        AskStep::Nothing => step.goes(refused(), json!({"found": 0})),
        AskStep::Code(code) => step.coded(code),
        AskStep::Refused => step.goes(refused(), json!({})),
        AskStep::Cancelled => StepEnd::ended(FinishOutcome::Cancelled),
        AskStep::Lost => StepEnd::left(Driven::Lost),
        AskStep::Failed(outcome) => StepEnd::ended(outcome),
    })
}

/// A `schedule` step parks the run until its instant, frozen the first time the run reaches it.
pub(super) async fn wait_until<'d>(
    step: &Step<'_, 'd>,
    schedule: &Value,
) -> Result<StepEnd<'d>, EngineError> {
    use crate::store::drive::{ScheduleDeadline, Scheduled};
    let schedule = schedule.clone();
    let env = step.reading.env();
    let result = step
        .store
        .schedule_step(
            step.token.clone(),
            (step.at.next_node.clone(), step.at.iteration),
            step.clock.clone(),
            move || {
                if let Some(minutes) = schedule["in_minutes"]
                    .as_i64()
                    .filter(|n| (1..=43_200).contains(n))
                {
                    return ScheduleDeadline::Relative(minutes * 60_000);
                }
                let value = evaluate(&schedule["at"], &env);
                value
                    .as_ref()
                    .and_then(Value::as_str)
                    .and_then(|text| OffsetDateTime::parse(text, &Rfc3339).ok())
                    .and_then(instant::to_ms_up)
                    .map_or(ScheduleDeadline::Invalid, ScheduleDeadline::Absolute)
            },
        )
        .await
        .map_err(run_error)?;
    Ok(match result {
        Scheduled::Ready => step.done(json!({})),
        Scheduled::Parked => StepEnd::left(Driven::Waited),
        Scheduled::Lost => StepEnd::left(Driven::Lost),
        Scheduled::Cancelled => StepEnd::ended(FinishOutcome::Cancelled),
        Scheduled::TooFar => step.coded(FailureCode::ScheduleTooFar),
        Scheduled::Invalid => step.coded(FailureCode::ScheduleAtInvalid),
    })
}

/// A `call` step runs another workflow and waits for it: the run is parked until the called run
/// ends, and reads its outputs when it succeeded.
pub(super) async fn call_step<'d>(
    step: &Step<'_, 'd>,
    call: &Value,
) -> Result<StepEnd<'d>, EngineError> {
    use crate::store::calls::CallOutcome;
    let canned = step.ports.canned.as_deref();
    if let Some(outputs) = canned.and_then(|c| c.calls.get(&step.at.next_node)) {
        return Ok(step.done(json!({"outputs": outputs})));
    }
    let workflow = call["workflow"].as_str().unwrap_or_default();
    let env = step.reading.env();
    let arguments = call["arguments"].as_object().and_then(|fields| {
        fields
            .iter()
            .map(|(name, expr)| Some((name.clone(), value_to_json(&evaluate_value(expr, &env)?)?)))
            .collect::<Option<serde_json::Map<_, _>>>()
    });
    let Some(arguments) = arguments else {
        return Ok(step.coded(FailureCode::CallArgumentsInvalid));
    };
    let outcome = step
        .store
        .call_from_run(
            step.token.clone(),
            step.at.next_node.clone(),
            step.origin.persona.into(),
            workflow.into(),
            Value::Object(arguments),
            step.clock.clone(),
        )
        .await?;
    Ok(match outcome {
        CallOutcome::Parked => StepEnd::left(Driven::Waited),
        CallOutcome::CancelRequested => StepEnd::ended(FinishOutcome::Cancelled),
        CallOutcome::WaitExpired { run_id } => step.coded(FailureCode::CallWaitExpired { run_id }),
        CallOutcome::Duplicate { .. } | CallOutcome::Admitted { .. } => {
            called_run_ended(step, workflow)?
        }
        CallOutcome::Refused(reason) if reason == "stale_parent_claim" => {
            StepEnd::left(Driven::Lost)
        }
        CallOutcome::Refused(reason) => step.coded(FailureCode::CallRefused(reason)),
        CallOutcome::Conflict => step.coded(FailureCode::CallConflict),
    })
}

/// What a `call` step reads of the run it called, once that run has ended.
fn called_run_ended<'d>(step: &Step<'_, 'd>, workflow: &str) -> Result<StepEnd<'d>, EngineError> {
    let request = crate::ids::call_request(step.token.run_id(), &step.at.next_node);
    let Some(child) =
        step.store
            .workflow_call_state(step.origin.persona.into(), request, workflow.into())?
    else {
        return Ok(step.coded(FailureCode::CallMissing));
    };
    if child.state != "succeeded" {
        return Ok(step.coded(FailureCode::CallChildFailed {
            run_id: child.run_id,
            state: child.state,
            cause: child.failure_cause,
        }));
    }
    if !step
        .store
        .nested_outputs_match(step.token.run_id(), &step.at.next_node, &child)?
    {
        return Ok(step.coded(FailureCode::CallOutputMismatch {
            run_id: child.run_id,
        }));
    }
    Ok(step.done(json!({"outputs": child.outputs})))
}
