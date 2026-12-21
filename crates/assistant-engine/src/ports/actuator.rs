//! Effect dispatch after the guard's transaction has committed.

use std::future::Future;
use std::pin::Pin;

use crate::Permit;
pub use assistant_core::execution::EffectClass;

/// The actuator's observation, before the engine records its outcome.
///
/// A timeout or connection reset may leave the effect in doubt. The engine
/// must recover it according to its class, never treat it as a definite failure.
#[derive(Debug, Eq, PartialEq)]
pub enum EffectOutcome<T, E> {
    Succeeded(T),
    /// The effect was definitively not applied.
    Failed(E),
    /// The effect may have been applied, even when no response was received.
    InDoubt,
}

/// An in-flight actuator call.
pub type ActuatorFuture<'a, T, E> = Pin<Box<dyn Future<Output = EffectOutcome<T, E>> + Send + 'a>>;

/// An implementation for one kind of external effect.
///
/// The engine must run the call on its own task and finish recording the
/// outcome even if a host session stops awaiting it. The future itself does
/// not provide that supervision. Requests must correspond to the effect key
/// bound to the permit; dispatch and binding are wired with the future guard.
///
/// ```compile_fail
/// use assistant_engine::{Permit, ports::actuator::Actuator};
/// fn dispatch_twice<A: Actuator>(actuator: &A, permit: Permit, first: A::Request, second: A::Request) {
///     let call = actuator.perform(permit, first);
///     let duplicate = actuator.perform(permit, second);
/// }
/// ```
pub trait Actuator: Send + Sync {
    type Request: Send;
    type Response: Send;
    type Error: Send;

    /// Classify this request, including account-specific verification support.
    fn effect_class(&self, request: &Self::Request) -> EffectClass;

    fn perform(
        &self,
        permit: Permit,
        request: Self::Request,
    ) -> ActuatorFuture<'_, Self::Response, Self::Error>;
}
