//! Read-only verification of an effect whose outcome is uncertain.
use assistant_core::execution::Verification;
use std::{future::Future, pin::Pin};

/// Persisted identifiers needed by the connector to verify the original effect.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VerificationRequest {
    pub effect_id: String,
    pub message_id: Option<String>,
    pub sending_account: Option<String>,
}

pub type VerificationFuture<'a> = Pin<Box<dyn Future<Output = Verification> + Send + 'a>>;

/// Read-only observation; failure or timeout must return `Inconclusive`.
pub trait Verifier: Send + Sync {
    fn verify(&self, request: VerificationRequest) -> VerificationFuture<'_>;
}
