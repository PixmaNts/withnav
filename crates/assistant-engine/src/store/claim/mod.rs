//! Store-owned run acquisition; all selection and fencing happen in one transaction.
#![allow(clippy::disallowed_macros)]

use super::{
    Store, StoreError,
    checkpoint::{Clock, next_generation},
};

// Temporary mount until the integration owner declares workers at the engine
// root. The worker must use domain operations, never Store::write or read.
#[path = "../../workers/claim.rs"]
mod worker;

use assistant_core::execution::Claim;
use rusqlite::{OptionalExtension, params};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ClaimedRun {
    pub(crate) run_id: String,
    pub(crate) claim: Claim,
    pub(crate) remaining_ms: i64,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ClaimError {
    #[error("claim duration must be positive and the expiry representable")]
    InvalidDuration,
    #[error("run generation is exhausted")]
    GenerationExhausted,
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// Limits come from validated configuration, never from the definition's provisional hash.
pub(crate) trait Limits: Send + Sync {
    fn parallel_limit(&self, workflow_id: &str) -> Option<u32>;
}

const CANDIDATES: &str = "SELECT r.id, r.workflow_id, r.claim_generation, r.remaining_allowance_ms, w.mode,
    (SELECT count(*) FROM run busy WHERE busy.workflow_id=r.workflow_id
     AND busy.id<>r.id AND busy.state='running'),
    EXISTS(SELECT 1 FROM run prior WHERE prior.workflow_id=r.workflow_id AND prior.id<>r.id
     AND prior.state IN ('queued','running','waiting')
     AND (prior.admission_sequence < r.admission_sequence OR
          (prior.admission_sequence = r.admission_sequence AND prior.id < r.id))),
    EXISTS(SELECT 1 FROM run waiting WHERE waiting.workflow_id=r.workflow_id AND waiting.state='waiting')
    FROM run r JOIN workflow w ON w.id=r.workflow_id
    WHERE w.state='enabled' AND r.state='queued' AND r.claim_owner IS NULL
    ORDER BY r.admission_sequence, r.id";

impl Store {
    /// Once admitted to the writer, cancellation cannot undo the claim. A caller
    /// that abandons its future must rely on the later expired-claim recovery.
    /// Recovery must settle in-flight effects atomically before requeue and
    /// preserve the generation so an old worker cannot regain its fence.
    pub(super) async fn claim_next(
        &self,
        owner: String,
        lease_ms: i64,
        clock: Arc<dyn Clock>,
        limits: Arc<dyn Limits>,
    ) -> Result<Option<ClaimedRun>, ClaimError> {
        if lease_ms <= 0 {
            return Err(ClaimError::InvalidDuration);
        }
        self.write(move |tx| {
            let now = clock.now_ms();
            let Some(expiry) = now.checked_add(lease_ms) else { return Ok(Err(ClaimError::InvalidDuration)); };
            let mut statement = tx.prepare(CANDIDATES)?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                let id: String = row.get(0)?;
                let workflow: String = row.get(1)?;
                let current: i64 = row.get(2)?;
                let remaining: i64 = row.get(3)?;
                let mode: String = row.get(4)?;
                let active: i64 = row.get(5)?;
                let prior: bool = row.get(6)?;
                let waiting: bool = row.get(7)?;
                let eligible = if mode == "queued" { active == 0 && !prior && !waiting } else {
                    let Some(limit) = limits.parallel_limit(&workflow) else { tracing::error!(workflow_id=%workflow, "parallel limit unavailable; skipping run"); continue; };
                    active < i64::from(limit)
                };
                if !eligible { continue; }
                let generation = match next_generation(current) { Ok(g) => g, Err(_) => { tracing::error!(run_id=%id, "claim generation exhausted; skipping run"); continue; } };
                drop(rows);
                drop(statement);
                let changed = tx.execute("UPDATE run SET state='running', claim_owner=?1, claim_generation=?2, claim_expiry=?3 WHERE id=?4 AND state='queued' AND claim_owner IS NULL", params![owner, generation, expiry, id])?;
                if changed != 1 { return Err(rusqlite::Error::QueryReturnedNoRows); }
                return Ok(Ok(Some(ClaimedRun {run_id: id, claim: Claim { owner, generation: u64::try_from(generation).expect("nonnegative generation"), expires_at: expiry }, remaining_ms: remaining})));
            }
            Ok(Ok(None))
        }).await?
    }

    /// Renew a live claim only for its exact owner and generation. A shorter
    /// requested deadline never reduces the existing lease.
    pub(super) async fn renew_claim(
        &self,
        run_id: String,
        claim: Claim,
        lease_ms: i64,
        clock: Arc<dyn Clock>,
    ) -> Result<bool, ClaimError> {
        let generation =
            i64::try_from(claim.generation).map_err(|_| ClaimError::GenerationExhausted)?;
        if lease_ms <= 0 {
            return Err(ClaimError::InvalidDuration);
        }
        self.write(move |tx| {
            let now = clock.now_ms();
            let Some(expiry) = now.checked_add(lease_ms) else { return Ok(Err(ClaimError::InvalidDuration)); };
            let old: Option<i64> = tx.query_row("SELECT claim_expiry FROM run WHERE id=?1 AND state='running' AND claim_owner=?2 AND claim_generation=?3 AND claim_expiry>?4", params![run_id, claim.owner, generation, now], |r| r.get(0)).optional()?;
            let Some(old) = old else { return Ok(Ok(false)); };
            tx.execute("UPDATE run SET claim_expiry=?1 WHERE id=?2", params![expiry.max(old), run_id])?;
            Ok(Ok(true))
        }).await?
    }
}

#[cfg(test)]
mod tests;
