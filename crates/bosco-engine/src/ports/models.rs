//! Tool-free model calls; the host supplies the transport.

use std::future::Future;
use std::num::{NonZeroU32, NonZeroUsize};
use std::pin::Pin;
use std::time::Duration;

use serde_json::Value;

/// Each count is independently unknown when the provider did not report it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
}

/// Call metadata is retained even when the answer is an error. Missing
/// counts must not be interpreted as zero for billing or budget enforcement.
#[derive(Debug, PartialEq)]
pub struct ModelCall<T> {
    pub result: Result<T, ModelError>,
    pub usage: Usage,
    pub elapsed: Duration,
}

/// Closed, bounded diagnostics: never retain response bodies, prompts,
/// provider error strings or credentials in errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelError {
    Unavailable,
    Timeout,
    InvalidResponse,
    OutputTooLarge,
}

/// Hard bounds passed to the adapter, not a promise to truncate output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputBounds {
    pub max_tokens: NonZeroU32,
    pub max_bytes: NonZeroUsize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecideRequest {
    pub model: String,
    pub question: String,
    /// JSON object of approved projected data, separate from the question.
    pub state: String,
    /// Ordered choices, excluding the separate `unsure` outcome.
    pub answers: Vec<String>,
    pub bounds: OutputBounds,
    /// Maximum wall time for the call, enforced by the engine caller.
    pub timeout: Duration,
}

/// An answer references an offered choice, rather than returning arbitrary text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Answer(usize),
    Unsure,
}

impl DecideRequest {
    /// Reject an out-of-range answer, preserving the call's usage and timing.
    pub fn validate_decision(&self, mut call: ModelCall<Decision>) -> ModelCall<Decision> {
        call.result = call.result.and_then(|decision| match decision {
            Decision::Answer(index) if index >= self.answers.len() => {
                Err(ModelError::InvalidResponse)
            }
            _ => Ok(decision),
        });
        call
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CompleteRequest {
    pub model: String,
    pub prompt: String,
    /// The declared JSON Schema; the engine validates the returned value.
    pub output_schema: Value,
    pub bounds: OutputBounds,
    /// Maximum wall time for the call, enforced by the engine caller.
    pub timeout: Duration,
}

pub type ModelFuture<'a, T> = Pin<Box<dyn Future<Output = ModelCall<T>> + Send + 'a>>;

/// The adapter makes no tool calls. It must reject oversized or malformed
/// responses, retain reported usage on errors, and never guess missing counts.
/// The engine caller enforces the request timeout and may drop the future;
/// on a dropped call unreported usage is unknown, never zero. An adapter may
/// also report `Timeout` with any usage it actually received. The engine must
/// validate decision indices and completion values against the declared choices
/// and schema before committing a result; an invalid index is an error, never
/// `Unsure`. Schema validation and retry are not yet implemented here.
pub trait Models: Send + Sync {
    /// Whether the host has this decision model available in its catalogue.
    fn supports(&self, _model: &str) -> bool {
        false
    }
    /// The decision model the owner chose for new workflow versions; `None` for the built-in one.
    fn decision_model(&self) -> Option<String> {
        None
    }
    fn decide(&self, request: DecideRequest) -> ModelFuture<'_, Decision>;
    fn complete(&self, request: CompleteRequest) -> ModelFuture<'_, Value>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::task::{Context, Poll, Waker};

    use crate::test_support::ports::ScriptedModels;

    fn bounds() -> OutputBounds {
        OutputBounds {
            max_tokens: NonZeroU32::new(16).unwrap(),
            max_bytes: NonZeroUsize::new(128).unwrap(),
        }
    }

    fn ready<T>(mut future: ModelFuture<'_, T>) -> ModelCall<T> {
        match future
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        {
            Poll::Ready(call) => call,
            Poll::Pending => panic!("scripted call must be ready"),
        }
    }

    #[test]
    fn headless_model_port_returns_reported_usage() {
        let models = ScriptedModels::default();
        models.push_decision(ModelCall {
            result: Ok(Decision::Unsure),
            usage: Usage {
                input_tokens: Some(12),
                output_tokens: Some(3),
            },
            elapsed: Duration::from_millis(4),
        });
        models.push_completion(ModelCall {
            result: Ok(serde_json::json!({"matched": true})),
            usage: Usage {
                input_tokens: Some(0),
                output_tokens: None,
            },
            elapsed: Duration::from_millis(7),
        });
        let request = DecideRequest {
            model: "decision".into(),
            question: "Receipt?".into(),
            state: "{}".into(),
            answers: vec!["yes".into(), "no".into()],
            bounds: bounds(),
            timeout: Duration::from_secs(10),
        };
        let decision = ready(models.decide(request.clone()));
        assert_eq!(decision.result, Ok(Decision::Unsure));
        assert_eq!(
            decision.usage,
            Usage {
                input_tokens: Some(12),
                output_tokens: Some(3)
            }
        );
        let call = |answer| ModelCall {
            result: Ok(answer),
            usage: Usage {
                input_tokens: Some(12),
                output_tokens: None,
            },
            elapsed: Duration::from_millis(4),
        };
        assert_eq!(
            request.validate_decision(call(Decision::Answer(1))).result,
            Ok(Decision::Answer(1))
        );
        assert_eq!(
            request.validate_decision(call(Decision::Unsure)).result,
            Ok(Decision::Unsure)
        );
        let invalid = request.validate_decision(call(Decision::Answer(2)));
        assert_eq!(invalid.result, Err(ModelError::InvalidResponse));
        assert_eq!(invalid.usage.input_tokens, Some(12));
        assert_eq!(invalid.usage.output_tokens, None);
        let complete = ready(models.complete(CompleteRequest {
            model: "chat".into(),
            prompt: "Extract".into(),
            output_schema: serde_json::json!({"type":"object"}),
            bounds: bounds(),
            timeout: Duration::from_secs(10),
        }));
        assert_eq!(complete.result, Ok(serde_json::json!({"matched": true})));
        assert_eq!(
            complete.usage,
            Usage {
                input_tokens: Some(0),
                output_tokens: None
            }
        );
    }

    #[test]
    fn failed_call_can_preserve_partial_or_unknown_usage() {
        let call: ModelCall<Value> = ModelCall {
            result: Err(ModelError::InvalidResponse),
            usage: Usage {
                input_tokens: Some(42),
                output_tokens: None,
            },
            elapsed: Duration::from_millis(1),
        };
        assert!(call.result.is_err());
        assert_eq!(call.usage.input_tokens, Some(42));
        assert_eq!(call.usage.output_tokens, None);
        assert_eq!(
            Usage::default(),
            Usage {
                input_tokens: None,
                output_tokens: None
            }
        );
    }
}
