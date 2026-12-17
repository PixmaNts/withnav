//! Scripted model and actuator fakes. Never issues a dispatch permit.

use std::collections::{HashSet, VecDeque};
use std::sync::Mutex;

/// A process-restart fixture backed by a caller-owned directory, not a real service.
/// Calls for one receiver must be serialized externally; it is not a concurrency fake.
pub struct RestartReceiver {
    directory: std::path::PathBuf,
    class: EffectClass,
    mode: ActuatorMode,
}

impl RestartReceiver {
    pub fn new(directory: std::path::PathBuf, class: EffectClass, mode: ActuatorMode) -> Self {
        Self {
            directory,
            class,
            mode,
        }
    }

    pub fn counts(&self) -> std::io::Result<(usize, usize)> {
        let read = |name| match std::fs::read_to_string(self.directory.join(name)) {
            Ok(value) => Ok(value.lines().count()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(0),
            Err(error) => Err(error),
        };
        Ok((read("calls")?, read("deliveries")?))
    }

    pub fn delivered(&self, key: &str) -> std::io::Result<bool> {
        match std::fs::read_to_string(self.directory.join("deliveries")) {
            Ok(value) => Ok(value.lines().any(|entry| entry == key)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn append(&self, name: &str, key: &str) -> std::io::Result<()> {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.directory.join(name))?;
        writeln!(file, "{key}")?;
        file.sync_all()
    }
}

impl Actuator for RestartReceiver {
    type Request = String;
    type Response = ();
    type Error = std::io::Error;

    fn effect_class(&self, _: &String) -> EffectClass {
        self.class
    }

    fn perform(&self, permit: Permit, _: String) -> ActuatorFuture<'_, (), std::io::Error> {
        Box::pin(async move {
            let key = permit.effect_key();
            if key.is_empty() || key.contains(['\n', '\r']) {
                return EffectOutcome::Failed(std::io::Error::other("invalid fixture key"));
            }
            let result = (|| {
                self.append("calls", key)?;
                if matches!(
                    self.mode,
                    ActuatorMode::Success | ActuatorMode::AcceptedThenTimeout
                ) && self.class != EffectClass::Read
                {
                    let delivered = match std::fs::read_to_string(self.directory.join("deliveries"))
                    {
                        Ok(contents) => contents,
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
                        Err(error) => return Err(error),
                    };
                    if self.class != EffectClass::Idempotent
                        || !delivered.lines().any(|existing| existing == key)
                    {
                        self.append("deliveries", key)?;
                    }
                }
                Ok::<_, std::io::Error>(())
            })();
            if let Err(error) = result {
                return EffectOutcome::Failed(error);
            }
            match self.mode {
                ActuatorMode::Success => EffectOutcome::Succeeded(()),
                ActuatorMode::Failure => {
                    EffectOutcome::Failed(std::io::Error::other("fixture failure"))
                }
                ActuatorMode::Timeout | ActuatorMode::AcceptedThenTimeout => EffectOutcome::InDoubt,
            }
        })
    }
}

use serde_json::Value;

use crate::Permit;
use crate::ports::actuator::{Actuator, ActuatorFuture, EffectClass, EffectOutcome};
use crate::ports::models::{
    CompleteRequest, DecideRequest, Decision, ModelCall, ModelError, ModelFuture, Models, Usage,
};
use crate::ports::transform::{TransformReply, TransformRequest, TransformRunner};
use crate::ports::verification::{VerificationFuture, VerificationRequest, Verifier};
use assistant_core::execution::Verification;

/// A scripted read-only verification endpoint.
pub struct ScriptedVerifier {
    results: Mutex<VecDeque<Verification>>,
    calls: Mutex<Vec<VerificationRequest>>,
}

impl ScriptedVerifier {
    pub fn new(results: impl IntoIterator<Item = Verification>) -> Self {
        Self {
            results: Mutex::new(results.into_iter().collect()),
            calls: Mutex::new(Vec::new()),
        }
    }
    pub fn calls(&self) -> Vec<VerificationRequest> {
        self.calls.lock().unwrap().clone()
    }
}

impl Verifier for ScriptedVerifier {
    fn verify(&self, request: VerificationRequest) -> VerificationFuture<'_> {
        Box::pin(async move {
            self.calls.lock().unwrap().push(request);
            self.results
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Verification::Inconclusive)
        })
    }
}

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
        model == assistant_core::definitions::DEFAULT_DECISION_MODEL
            || self
                .supported
                .lock()
                .unwrap()
                .iter()
                .any(|known| known == model)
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ActuatorMode {
    Success,
    Failure,
    Timeout,
    AcceptedThenTimeout,
}

/// Counts accepted fake remote mutations, not real external delivery. Calls
/// and delivery are recorded on first poll; dropping an unpolled future records none.
pub struct RecordingActuator {
    class: EffectClass,
    state: Mutex<ActuatorState>,
}

#[derive(Default)]
struct ActuatorState {
    modes: VecDeque<ActuatorMode>,
    calls: Vec<(String, String)>,
    deliveries: usize,
    delivered_keys: HashSet<String>,
}

impl RecordingActuator {
    pub fn new(class: EffectClass, modes: impl IntoIterator<Item = ActuatorMode>) -> Self {
        Self {
            class,
            state: Mutex::new(ActuatorState {
                modes: modes.into_iter().collect(),
                ..ActuatorState::default()
            }),
        }
    }
    pub fn calls(&self) -> Vec<(String, String)> {
        self.state.lock().unwrap().calls.clone()
    }
    pub fn deliveries(&self) -> usize {
        self.state.lock().unwrap().deliveries
    }
}

impl Actuator for RecordingActuator {
    type Request = String;
    type Response = ();
    type Error = &'static str;

    fn effect_class(&self, _: &String) -> EffectClass {
        self.class
    }

    fn perform(&self, permit: Permit, request: String) -> ActuatorFuture<'_, (), &'static str> {
        Box::pin(async move {
            let mut state = self.state.lock().unwrap();
            let key = permit.effect_key().to_owned();
            state.calls.push((key.clone(), request));
            let mode = state.modes.pop_front().expect("unscripted actuator call");
            if matches!(
                mode,
                ActuatorMode::Success | ActuatorMode::AcceptedThenTimeout
            ) && self.class != EffectClass::Read
                && (self.class != EffectClass::Idempotent || state.delivered_keys.insert(key))
            {
                state.deliveries += 1;
            }
            match mode {
                ActuatorMode::Success => EffectOutcome::Succeeded(()),
                ActuatorMode::Failure => EffectOutcome::Failed("rejected before application"),
                ActuatorMode::Timeout | ActuatorMode::AcceptedThenTimeout => EffectOutcome::InDoubt,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guard::Dispatching;

    #[tokio::test]
    async fn scripted_verifier_tracks_requests_and_defaults_to_inconclusive() {
        let verifier = ScriptedVerifier::new([Verification::ConfirmedSent]);
        let request = VerificationRequest {
            effect_id: "effect".into(),
            message_id: Some("message".into()),
            sending_account: None,
        };
        assert_eq!(
            verifier.verify(request.clone()).await,
            Verification::ConfirmedSent
        );
        assert_eq!(
            verifier.verify(request.clone()).await,
            Verification::Inconclusive
        );
        assert_eq!(verifier.calls(), vec![request.clone(), request]);
    }

    #[tokio::test]
    async fn recording_actuator_distinguishes_ambiguous_delivery() {
        let fake = RecordingActuator::new(
            EffectClass::NonIdempotent,
            [
                ActuatorMode::Success,
                ActuatorMode::Failure,
                ActuatorMode::Timeout,
                ActuatorMode::AcceptedThenTimeout,
            ],
        );
        for (expected, deliveries) in [
            (EffectOutcome::Succeeded(()), 1),
            (EffectOutcome::Failed("rejected before application"), 1),
            (EffectOutcome::InDoubt, 1),
            (EffectOutcome::InDoubt, 2),
        ] {
            let permit = Permit::issue(Dispatching::fake("effect"));
            assert_eq!(fake.perform(permit, "request".into()).await, expected);
            assert_eq!(fake.deliveries(), deliveries);
        }
        assert_eq!(fake.calls().len(), 4);
    }

    #[tokio::test]
    async fn idempotent_deliveries_are_deduplicated_per_effect_key() {
        let fake = RecordingActuator::new(EffectClass::Idempotent, [ActuatorMode::Success; 3]);
        for key in ["one", "one", "two"] {
            assert_eq!(
                fake.perform(Permit::issue(Dispatching::fake(key)), "request".into())
                    .await,
                EffectOutcome::Succeeded(())
            );
        }
        assert_eq!(fake.deliveries(), 2);
        assert_eq!(fake.calls().len(), 3);
    }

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
