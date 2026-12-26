//! The steps that hand data to compute outside the engine: a transform worker and a decision
//! model.

use super::super::failure::FailureCode;
use super::agent::MAX_AGENT_DATA_BYTES;
use super::ending::Ending;
use super::reading::{evaluate, evaluate_value, value_to_json};
use super::step::{Step, StepEnd, Stop};
use super::{Driven, LEASE_MARGIN_MS, LEASE_MS, run_error};
use crate::engine::EngineError;
use crate::ports::tools::declared_result;
use crate::ports::transform::{TransformError, TransformReply, TransformRequest};
use crate::run::RunError;
use crate::store::drive::Pinned;
use crate::store::runs::FinishOutcome;
use assistant_core::definitions::blocks;
use assistant_core::definitions::validator::{
    DEFAULT_TRANSFORM_CPU_MS, DEFAULT_TRANSFORM_MEMORY_BYTES, DEFAULT_TRANSFORM_OUTPUT_BYTES,
};
use serde_json::{Map, Value, json};

/// A `transform` step computes its declared result in one supervised worker process: the runner
/// spawns it and blocks on its stdout, so it is called off the async runtime. An absent runner, a
/// failed worker, a breached limit or a result outside the declared shape ends the run here under
/// its stable code; never a retry, never an in-process fallback.
pub(super) async fn transform_step<'d>(step: &Step<'_, 'd>, transform: &Value) -> StepEnd<'d> {
    let Some(runner) = step.ports.transforms.clone() else {
        return step.coded(FailureCode::Transform(TransformError::Unavailable));
    };
    let env = step.reading.env();
    let arguments = transform["arguments"].as_object().and_then(|arguments| {
        arguments
            .iter()
            .map(|(name, expression)| {
                Some((
                    name.clone(),
                    value_to_json(&evaluate_value(expression, &env)?)?,
                ))
            })
            .collect::<Option<Map<String, Value>>>()
    });
    // An argument that does not evaluate fails the step as any other expression failure
    // would: plain failed, without a call and without a fallback.
    let Some(arguments) = arguments else {
        return StepEnd::ended(FinishOutcome::Failed);
    };
    let program = transform["program"].as_str().unwrap_or_default().to_owned();
    let cpu_ms = transform
        .pointer("/limits/cpu_ms")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_TRANSFORM_CPU_MS as u64);
    let memory_bytes = transform
        .pointer("/limits/memory_bytes")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_TRANSFORM_MEMORY_BYTES as u64);
    let output_bytes = transform
        .pointer("/limits/output_bytes")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_TRANSFORM_OUTPUT_BYTES as u64);
    let result_bound = usize::try_from(output_bytes).unwrap_or(usize::MAX);
    // A panicking runner is a crashed worker, never a panic in the engine.
    let request = TransformRequest {
        source: Value::Object(arguments),
        program,
        cpu_ms,
        memory_bytes,
        output_bytes,
    };
    let reply = match tokio::task::spawn_blocking(move || runner.run(request)).await {
        Ok(reply) => reply,
        Err(error) => {
            tracing::warn!(
                run_id = step.token.run_id(),
                step = %step.at.next_node,
                error = %error,
                "the transform runner panicked; the run fails as a crashed worker"
            );
            return step.coded(FailureCode::Transform(TransformError::WorkerCrashed));
        }
    };
    match reply {
        // Keep only the declared fields, each of its declared type, before any checkpoint:
        // a worker's result is outside data, checked here exactly like a tool's.
        TransformReply::Result(value) => {
            match declared_result(&value, &transform["result"], result_bound) {
                Some(result) => step.done(result),
                None => step.coded(FailureCode::TransformResultInvalid),
            }
        }
        TransformReply::Failed { code, message } => {
            tracing::warn!(
                run_id = step.token.run_id(),
                step = %step.at.next_node,
                code = crate::ports::transform::failure_code(code),
                %message,
                "the transform worker failed"
            );
            step.coded(FailureCode::Transform(code))
        }
    }
}

/// A `decide` step asks its decision model to pick one of the declared answers, within a minute,
/// the run's allowance and the claim's lease, which it renews first when it must.
pub(super) async fn decide_step<'d>(
    step: &Step<'_, 'd>,
    decide: &'d Value,
    expires_at: &mut i64,
) -> Result<StepEnd<'d>, EngineError> {
    use crate::ports::models::{DecideRequest, Decision, ModelError, OutputBounds};
    let clock = step.clock;
    let Some(models) = step.ports.models.as_deref() else {
        return Ok(StepEnd::ended(FinishOutcome::OutsideServiceUnavailable));
    };
    let model = step.value["model"].as_str().unwrap_or_default();
    let arguments = match decide.get("arguments") {
        Some(value) => value.as_object().and_then(|arguments| {
            arguments
                .iter()
                .map(|(name, expression)| {
                    Some((name.clone(), evaluate(expression, &step.reading.env())?))
                })
                .collect::<Option<Map<String, Value>>>()
        }),
        None => Some(Map::new()),
    };
    let Some(state) = arguments
        .map(|args| Value::Object(args).to_string())
        .filter(|data| data.len() <= MAX_AGENT_DATA_BYTES)
    else {
        return Ok(StepEnd::ended(FinishOutcome::Failed));
    };
    let now = crate::run::clock_ms(clock.as_ref()).map_err(run_error)?;
    if expires_at.saturating_sub(now) <= LEASE_MARGIN_MS + 60_000 {
        *expires_at = match step
            .store
            .renew_claim(step.token.clone(), LEASE_MS, clock.clone())
            .await
        {
            Ok(expiry) => expiry,
            Err(RunError::StaleClaim) => return Ok(StepEnd::left(Driven::Lost)),
            Err(error) => return Err(run_error(error)),
        };
    }
    let now = crate::run::clock_ms(clock.as_ref()).map_err(run_error)?;
    let elapsed = clock
        .monotonic_now()
        .checked_duration_since(step.started)
        .unwrap_or_default();
    let left = step
        .at
        .remaining_ms
        .saturating_sub(i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX));
    let budget = 60_000_i64.min(left).min(
        expires_at
            .saturating_sub(now)
            .saturating_sub(LEASE_MARGIN_MS),
    );
    if budget <= 0 {
        return Ok(StepEnd::ended(FinishOutcome::TimedOut));
    }
    let answers = &decide["answers"];
    let Some(branches) = answers.as_object() else {
        return Ok(StepEnd::ended(FinishOutcome::Failed));
    };
    if !models.supports(model) {
        return Ok(StepEnd::ended(FinishOutcome::OutsideServiceUnavailable));
    }
    match step.pinned(now)? {
        Pinned::Stale => return Ok(StepEnd::left(Driven::Lost)),
        Pinned::CancelRequested => return Ok(StepEnd::ended(FinishOutcome::Cancelled)),
        Pinned::PersonaPaused => return Ok(StepEnd::held()),
        Pinned::Withdrawn => return Ok(StepEnd::ended(FinishOutcome::Revoked)),
        Pinned::Ready => {}
    }
    let names: Vec<String> = branches
        .keys()
        .filter(|name| name.as_str() != "unsure")
        .cloned()
        .collect();
    let request = DecideRequest {
        model: model.to_owned(),
        question: decide["question"].as_str().unwrap_or_default().to_owned(),
        state,
        answers: names.clone(),
        bounds: OutputBounds {
            max_tokens: std::num::NonZeroU32::new(64).unwrap(),
            max_bytes: std::num::NonZeroUsize::new(16 * 1024).unwrap(),
        },
        timeout: std::time::Duration::from_millis(budget as u64),
    };
    let call = tokio::time::timeout(request.timeout, models.decide(request.clone())).await;
    let call = match call {
        Ok(call) => request.validate_decision(call),
        Err(_) => return Ok(StepEnd::ended(FinishOutcome::TimedOut)),
    };
    let now = crate::run::clock_ms(clock.as_ref()).map_err(run_error)?;
    match step.pinned(now)? {
        Pinned::Stale => return Ok(StepEnd::left(Driven::Lost)),
        Pinned::CancelRequested => return Ok(StepEnd::ended(FinishOutcome::Cancelled)),
        Pinned::Withdrawn => return Ok(StepEnd::ended(FinishOutcome::Revoked)),
        // A pause cuts no step being executed: the decision is kept.
        Pinned::PersonaPaused | Pinned::Ready => {}
    }
    let elapsed_ms = call.elapsed.as_millis().min(u128::from(u64::MAX)) as u64;
    let usage =
        json!({"input_tokens":call.usage.input_tokens,"output_tokens":call.usage.output_tokens});
    let name = match call.result {
        Ok(Decision::Answer(index)) => &names[index],
        Ok(Decision::Unsure) => "unsure",
        Err(error) => {
            tracing::warn!(run_id = step.token.run_id(), step = %step.at.next_node, ?error, "decision model failed");
            let outcome = match error {
                ModelError::Timeout => FinishOutcome::TimedOut,
                ModelError::Unavailable => FinishOutcome::OutsideServiceUnavailable,
                ModelError::InvalidResponse | ModelError::OutputTooLarge => {
                    FinishOutcome::InvalidModelResponse
                }
            };
            let record = json!({"model":model,"usage":usage,"elapsed_ms":elapsed_ms,"error":format!("{error:?}")}).to_string();
            return Ok(StepEnd::Stop(Stop::End(Ending::NoDecision {
                outcome,
                record,
                started: step.started,
            })));
        }
    };
    let next = blocks::first(&answers[name]).or(step.then);
    Ok(step.goes(
        next,
        json!({"decision":name,"model":model,"usage":usage,"elapsed_ms":elapsed_ms}),
    ))
}
