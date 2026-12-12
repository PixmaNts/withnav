//! Action proposals and the existing permit-gated actuator boundary.
//!
//! Proposals do not execute or yield a node result. N1 limit failures have
//! distinct retry and branch semantics and must not be mapped to tool failures.

use crate::Permit;
use crate::ports::actuator::{Actuator, EffectOutcome};
use serde_json::Value;

/// Local proposals need authorization and a store-owned transaction that
/// applies the action and checkpoints its actual outcome together.
#[derive(Debug, PartialEq)]
pub enum LocalAction {
    Output {
        name: String,
        value: Value,
    },
    TaskCreate {
        data: Value,
    },
    TaskUpdate {
        task_id: String,
        expected_revision: u64,
        data: Value,
    },
}

/// The caller must bind the request to the permit and persist its effect class
/// at commit 1. The caller must supervise the call in its own task: a timeout
/// must not drop an in-flight effect. Every outcome needs a store-owned commit 2
/// together with the node result and checkpoint, including failed or doubtful
/// outcomes and successful effects whose result fails schema validation.
/// A guard refusal happens before this function and is a separate outcome.
pub async fn execute_tool<A: Actuator + ?Sized>(
    actuator: &A,
    permit: Permit,
    request: A::Request,
) -> EffectOutcome<A::Response, A::Error> {
    actuator.perform(permit, request).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guard::Dispatching;
    use crate::ports::actuator::{ActuatorFuture, EffectClass};
    use std::sync::Mutex;

    struct FakeActuator(Mutex<Vec<(String, String)>>);

    impl Actuator for FakeActuator {
        type Request = String;
        type Response = String;
        type Error = ();

        fn effect_class(&self, _: &String) -> EffectClass {
            EffectClass::NonIdempotent
        }

        fn perform(&self, permit: Permit, request: String) -> ActuatorFuture<'_, String, ()> {
            Box::pin(async move {
                self.0
                    .lock()
                    .unwrap()
                    .push((permit.effect_key().to_owned(), request.clone()));
                match request.as_str() {
                    "failed" => EffectOutcome::Failed(()),
                    "doubt" => EffectOutcome::InDoubt,
                    _ => EffectOutcome::Succeeded(request),
                }
            })
        }
    }

    #[tokio::test]
    async fn fake_permit_reaches_actuator_through_tool_seam() {
        let fake = FakeActuator(Mutex::new(Vec::new()));
        for (request, expected) in [
            ("request", EffectOutcome::Succeeded("request".to_owned())),
            ("failed", EffectOutcome::Failed(())),
            ("doubt", EffectOutcome::InDoubt),
        ] {
            let permit = Permit::issue(Dispatching::fake("effect-1"));
            assert_eq!(execute_tool(&fake, permit, request.into()).await, expected);
        }
        assert_eq!(
            *fake.0.lock().unwrap(),
            [
                ("effect-1".into(), "request".into()),
                ("effect-1".into(), "failed".into()),
                ("effect-1".into(), "doubt".into())
            ]
        );
    }
}
