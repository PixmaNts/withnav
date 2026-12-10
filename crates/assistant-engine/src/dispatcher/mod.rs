//! Dispatcher reservation values and the post-commit session boundary.

use std::future::Future;
use std::pin::Pin;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Reservation {
    pub task_id: String,
    pub persona_id: String,
    pub session_id: String,
    pub generation: u64,
}

/// The host starts only an already committed reservation.
pub trait Sessions: Send + Sync {
    type Error;
    fn start(
        &self,
        reservation: Reservation,
    ) -> Pin<Box<dyn Future<Output = Result<(), Self::Error>> + Send + '_>>;
}

#[derive(Clone, Debug)]
pub struct Request {
    pub task_id: String,
    pub expected_revision: u64,
    pub session_id: String,
    pub coordinator: String,
    pub usage_bucket: String,
    pub lease_ms: i64,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Decision {
    Reserved(Reservation),
    Reassigned,
    NotEligible,
}
