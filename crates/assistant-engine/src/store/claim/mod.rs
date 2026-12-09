//! Store-owned run acquisition; all selection and fencing happen in one transaction.
#![allow(clippy::disallowed_macros)]

use super::{Store, StoreError};
use crate::{
    ports::clock::Clock,
    run::{ClaimToken, RunError, clock_ms, next_generation},
};
use rusqlite::{OptionalExtension, params};
use std::sync::Arc;

pub(super) fn map_store_error(error: StoreError) -> RunError {
    let busy = matches!(&error, StoreError::Sqlite(rusqlite::Error::SqliteFailure(e, _)) if matches!(e.code, rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked));
    tracing::warn!(error = %error, "run store operation failed");
    if busy {
        RunError::StoreBusy
    } else {
        RunError::Store
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ClaimedRun {
    pub(crate) token: ClaimToken,
    pub(crate) expires_at: i64,
    pub(crate) remaining_ms: i64,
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
    pub(crate) async fn claim_next(
        &self,
        owner: String,
        lease_ms: i64,
        clock: Arc<dyn Clock>,
        limits: Arc<dyn Limits>,
    ) -> Result<Option<ClaimedRun>, RunError> {
        if lease_ms <= 0 {
            return Err(RunError::InvalidExpiry);
        }
        self.write(move |tx| {
            let now = match clock_ms(clock.as_ref()) { Ok(now) => now, Err(error) => return Ok(Err(error)) };
            let Some(expiry) = now.checked_add(lease_ms) else { return Ok(Err(RunError::InvalidExpiry)); };
            let mut statement = tx.prepare(CANDIDATES)?;
            let mut rows = statement.query([])?;
            let mut exhausted = false;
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
                let generation = match u64::try_from(current).ok().and_then(|g| next_generation(g).ok()) { Some(g) => g, None => { exhausted = true; continue; } };
                let token = match ClaimToken::new(id.clone(), owner.clone(), generation) { Ok(token) => token, Err(error) => return Ok(Err(error)) };
                drop(rows);
                drop(statement);
                let changed = tx.execute("UPDATE run SET state='running', claim_owner=?1, claim_generation=?2, claim_expiry=?3 WHERE id=?4 AND state='queued' AND claim_owner IS NULL", params![owner, token.stored_generation().expect("validated generation"), expiry, id])?;
                if changed != 1 { return Err(rusqlite::Error::QueryReturnedNoRows); }
                return Ok(Ok(Some(ClaimedRun { token, expires_at: expiry, remaining_ms: remaining })));
            }
            if exhausted { Ok(Err(RunError::GenerationExhausted)) } else { Ok(Ok(None)) }
        }).await.map_err(map_store_error)?
    }

    /// Renew a live claim only for its exact owner and generation. A shorter
    /// requested deadline never reduces the existing lease.
    pub(crate) async fn renew_claim(
        &self,
        token: ClaimToken,
        lease_ms: i64,
        clock: Arc<dyn Clock>,
    ) -> Result<i64, RunError> {
        let generation = token.stored_generation()?;
        if lease_ms <= 0 {
            return Err(RunError::InvalidExpiry);
        }
        self.write(move |tx| {
            let now = match clock_ms(clock.as_ref()) { Ok(now) => now, Err(error) => return Ok(Err(error)) };
            let Some(expiry) = now.checked_add(lease_ms) else { return Ok(Err(RunError::InvalidExpiry)); };
            let old: Option<i64> = tx.query_row("SELECT claim_expiry FROM run WHERE id=?1 AND state='running' AND claim_owner=?2 AND claim_generation=?3 AND claim_expiry>?4", params![token.run_id(), token.owner(), generation, now], |r| r.get(0)).optional()?;
            let Some(old) = old else { return Ok(Err(RunError::StaleClaim)); };
            let expiry = expiry.max(old);
            tx.execute("UPDATE run SET claim_expiry=?1 WHERE id=?2", params![expiry, token.run_id()])?;
            Ok(Ok(expiry))
        }).await.map_err(map_store_error)?
    }
}

#[cfg(test)]
mod tests;
