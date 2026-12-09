//! One worker's bounded claim loop. Execution and recovery are separate lanes.
#![forbid(clippy::disallowed_types, clippy::disallowed_macros)]
use crate::{
    ports::clock::Clock,
    run::RunError,
    store::{
        Store,
        claim::{ClaimedRun, Limits},
    },
};
use std::{future::Future, sync::Arc};

/// Runs until no eligible work remains; the caller owns scheduling and execution.
#[allow(dead_code)] // Execution scheduling is not wired yet.
pub(crate) async fn claim_loop<F, Fut>(
    store: &Store,
    owner: &str,
    lease_ms: i64,
    clock: Arc<dyn Clock>,
    limits: Arc<dyn Limits>,
    mut on_claim: F,
) -> Result<(), RunError>
where
    F: FnMut(ClaimedRun) -> Fut,
    Fut: Future<Output = ()>,
{
    while let Some(claim) = store
        .claim_next(
            owner.to_owned(),
            lease_ms,
            Arc::clone(&clock),
            Arc::clone(&limits),
        )
        .await?
    {
        on_claim(claim).await;
    }
    Ok(())
}
