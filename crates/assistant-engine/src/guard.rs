/// Proof that the guard committed an effect's dispatch record.
///
/// The guard transaction is not implemented yet. There is deliberately no
/// constructor, including in test-support, until it can issue this proof only
/// after checking live rights and the claim or lock fence in the transaction.
/// The permit is bound to one effect key and is consumed by an actuator call.
///
/// It cannot be constructed by a caller:
///
/// ```compile_fail
/// use assistant_engine::Permit;
/// let permit = Permit { effect_key: "effect".into() };
/// ```
///
/// Nor can it be cloned or copied:
///
/// ```compile_fail
/// use assistant_engine::Permit;
/// fn clone_permit(permit: &Permit) -> Permit { permit.clone() }
/// ```
///
/// ```compile_fail
/// use assistant_engine::Permit;
/// fn reuse(permit: Permit) {
///     let spent = permit;
///     let spent_again = permit;
/// }
/// ```
#[derive(Debug)]
pub struct Permit {
    effect_key: String,
}

impl Permit {
    /// The effect key written by the guard as dispatching.
    pub fn effect_key(&self) -> &str {
        &self.effect_key
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::pin::pin;
    use std::sync::Mutex;
    use std::task::{Context, Poll, Waker};

    use super::Permit;
    use crate::ports::actuator::{Actuator, ActuatorFuture, EffectClass, EffectOutcome};

    struct RecordingActuator(Mutex<Vec<(String, String)>>);

    impl Actuator for RecordingActuator {
        type Request = String;
        type Response = ();
        type Error = &'static str;

        fn effect_class(&self, request: &String) -> EffectClass {
            if request == "verified-account" {
                EffectClass::Verifiable
            } else {
                EffectClass::NonIdempotent
            }
        }

        fn perform(&self, permit: Permit, request: String) -> ActuatorFuture<'_, (), &'static str> {
            Box::pin(async move {
                let outcome = match request.as_str() {
                    "reset" | "timeout" => EffectOutcome::InDoubt,
                    "rejected" => EffectOutcome::Failed("rejected before application"),
                    _ => EffectOutcome::Succeeded(()),
                };
                self.0
                    .lock()
                    .unwrap()
                    .push((permit.effect_key().to_owned(), request));
                outcome
            })
        }
    }

    #[test]
    fn headless_actuator_uses_owned_permit() {
        let actuator = RecordingActuator(Mutex::new(Vec::new()));
        // Only this unit test can construct a permit; there is no test issuer.
        let permit = Permit {
            effect_key: "effect-1".into(),
        };
        let mut call = pin!(actuator.perform(permit, "send".into()));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(matches!(
            call.as_mut().poll(&mut cx),
            Poll::Ready(EffectOutcome::Succeeded(()))
        ));
        assert_eq!(
            *actuator.0.lock().unwrap(),
            vec![("effect-1".into(), "send".into())]
        );
    }

    #[test]
    fn actuator_distinguishes_uncertainty_and_request_class() {
        let actuator = RecordingActuator(Mutex::new(Vec::new()));
        assert_eq!(
            actuator.effect_class(&"verified-account".into()),
            EffectClass::Verifiable
        );
        assert_eq!(
            actuator.effect_class(&"other-account".into()),
            EffectClass::NonIdempotent
        );
        let mut cx = Context::from_waker(Waker::noop());
        for (request, expected) in [
            ("reset", EffectOutcome::InDoubt),
            ("timeout", EffectOutcome::InDoubt),
            (
                "rejected",
                EffectOutcome::Failed("rejected before application"),
            ),
        ] {
            let permit = Permit {
                effect_key: request.into(),
            };
            let mut call = actuator.perform(permit, request.into());
            assert_eq!(call.as_mut().poll(&mut cx), Poll::Ready(expected));
        }
    }
}
