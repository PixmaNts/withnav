//! Scripted model and transform fakes.

use std::collections::VecDeque;
use std::sync::Mutex;

use serde_json::Value;

use crate::ports::models::{
    CompleteRequest, DecideRequest, Decision, ModelCall, ModelError, ModelFuture, Models, Usage,
};
use crate::ports::transform::{TransformReply, TransformRequest, TransformRunner};
/// A scripted transform runner: caller-set availability, queued replies popped per call, and a
/// record of every request. An exhausted queue replies `Unavailable`, never a silent success.
pub struct ScriptedTransforms {
    state: Mutex<TransformState>,
}

#[derive(Default)]
struct TransformState {
    unavailable: Option<String>,
    replies: VecDeque<TransformReply>,
    calls: usize,
    requests: Vec<TransformRequest>,
}

impl Default for ScriptedTransforms {
    fn default() -> Self {
        Self {
            state: Mutex::new(TransformState::default()),
        }
    }
}

impl ScriptedTransforms {
    /// Mark the runner unavailable (`Some(reason)`) or available again (`None`).
    pub fn set_unavailable(&self, reason: Option<String>) {
        self.state.lock().unwrap().unavailable = reason;
    }
    pub fn push_reply(&self, reply: TransformReply) {
        self.state.lock().unwrap().replies.push_back(reply);
    }
    pub fn calls(&self) -> usize {
        self.state.lock().unwrap().calls
    }
    pub fn requests(&self) -> Vec<TransformRequest> {
        self.state.lock().unwrap().requests.clone()
    }
}

impl TransformRunner for ScriptedTransforms {
    fn available(&self) -> Result<(), String> {
        match self.state.lock().unwrap().unavailable.clone() {
            None => Ok(()),
            Some(reason) => Err(reason),
        }
    }
    fn run(&self, request: TransformRequest) -> TransformReply {
        let mut state = self.state.lock().unwrap();
        state.calls += 1;
        state.requests.push(request);
        state.replies.pop_front().unwrap_or(TransformReply::Failed {
            code: crate::ports::transform::TransformError::Unavailable,
            message: "unscripted transform call".into(),
        })
    }
}

#[derive(Default)]
pub struct ScriptedModels {
    state: Mutex<ModelState>,
    /// Decision models supported besides the built-in default.
    supported: Mutex<Vec<String>>,
    /// The owner's decision model for new workflows.
    chosen: Mutex<Option<String>>,
}

#[derive(Default)]
struct ModelState {
    decisions: VecDeque<ModelCall<Decision>>,
    completions: VecDeque<ModelCall<Value>>,
    decision_calls: usize,
    decision_requests: Vec<DecideRequest>,
    completion_calls: usize,
}

impl ScriptedModels {
    pub fn push_decision(&self, call: ModelCall<Decision>) {
        self.state.lock().unwrap().decisions.push_back(call);
    }
    pub fn push_completion(&self, call: ModelCall<Value>) {
        self.state.lock().unwrap().completions.push_back(call);
    }
    pub fn counts(&self) -> (usize, usize) {
        let state = self.state.lock().unwrap();
        (state.decision_calls, state.completion_calls)
    }
    /// Also support `model` as a decision model.
    pub fn supporting(&self, model: &str) {
        self.supported.lock().unwrap().push(model.to_owned());
    }
    /// Choose `model` as the decision model of new workflows, or none.
    pub fn choose(&self, model: Option<&str>) {
        *self.chosen.lock().unwrap() = model.map(str::to_owned);
    }
    pub fn decision_requests(&self) -> Vec<DecideRequest> {
        self.state.lock().unwrap().decision_requests.clone()
    }
}

fn unscripted<T>() -> ModelCall<T> {
    ModelCall {
        result: Err(ModelError::Unavailable),
        usage: Usage::default(),
        elapsed: std::time::Duration::ZERO,
    }
}

impl Models for ScriptedModels {
    fn supports(&self, model: &str) -> bool {
        model == bosco_core::definitions::DEFAULT_DECISION_MODEL
            || self
                .supported
                .lock()
                .unwrap()
                .iter()
                .any(|known| known == model)
    }
    fn decision_model(&self) -> Option<String> {
        self.chosen.lock().unwrap().clone()
    }
    fn decide(&self, request: DecideRequest) -> ModelFuture<'_, Decision> {
        Box::pin(async move {
            let mut state = self.state.lock().unwrap();
            state.decision_calls += 1;
            state.decision_requests.push(request);
            state.decisions.pop_front().unwrap_or_else(unscripted)
        })
    }

    fn complete(&self, _: CompleteRequest) -> ModelFuture<'_, Value> {
        Box::pin(async move {
            let mut state = self.state.lock().unwrap();
            state.completion_calls += 1;
            state.completions.pop_front().unwrap_or_else(unscripted)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn scripted_model_calls_are_counted_and_exhaustion_is_explicit() {
        use crate::ports::models::OutputBounds;
        use std::num::{NonZeroU32, NonZeroUsize};
        use std::time::Duration;
        let models = ScriptedModels::default();
        let bounds = OutputBounds {
            max_tokens: NonZeroU32::new(1).unwrap(),
            max_bytes: NonZeroUsize::new(1).unwrap(),
        };
        let decide = DecideRequest {
            model: "m".into(),
            question: "q".into(),
            state: "{}".into(),
            answers: vec![],
            bounds,
            timeout: Duration::from_secs(1),
        };
        let complete = CompleteRequest {
            model: "m".into(),
            prompt: "p".into(),
            output_schema: Value::Null,
            bounds,
            timeout: Duration::from_secs(1),
        };
        models.push_decision(ModelCall {
            result: Ok(Decision::Unsure),
            usage: Usage::default(),
            elapsed: Duration::from_millis(3),
        });
        models.push_completion(ModelCall {
            result: Ok(Value::Bool(true)),
            usage: Usage::default(),
            elapsed: Duration::from_millis(4),
        });
        assert_eq!(
            models.decide(decide.clone()).await.result,
            Ok(Decision::Unsure)
        );
        assert_eq!(
            models.complete(complete).await.result,
            Ok(Value::Bool(true))
        );
        assert_eq!(
            models.decide(decide).await.result,
            Err(ModelError::Unavailable)
        );
        assert_eq!(models.counts(), (2, 1));
    }
}
