//! Admission identity, isolated from source transport and later fan-out.
#![allow(clippy::disallowed_macros)]

use super::{Store, StoreError, checkpoint::Clock};
use crate::admission::ParsedEvent;
use rusqlite::{OptionalExtension, Transaction, params};
use std::sync::Arc;

/// Verified by the transport; the store must recheck it against current state.
pub(super) struct SourceProof {
    pub(super) source_id: String,
    pub(super) credential_id: String,
    pub(super) credential_version: i64,
    pub(super) signed_at_seconds: Option<i64>,
}

impl SourceProof {
    fn is_fresh(&self, now_ms: i64) -> bool {
        self.signed_at_seconds.is_none_or(|seconds| {
            (i128::from(now_ms) - i128::from(seconds) * 1_000).abs() <= 300_000
        })
    }
}

/// Implementations execute only store-owned, transaction-local reads; failed
/// checks must never be interpreted as permission. No production adapter exists yet.
trait Policy: Send + Sync {
    fn recheck(
        &self,
        tx: &Transaction<'_>,
        proof: &SourceProof,
        now_ms: i64,
    ) -> rusqlite::Result<bool>;
    fn accepts_new(
        &self,
        tx: &Transaction<'_>,
        source: &str,
        event: &ParsedEvent,
    ) -> rusqlite::Result<bool>;
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Unauthorized,
    InvalidNew,
    NewIdentity,
    Duplicate(i64),
    Conflict(i64),
}

fn resolve_identity(
    tx: &Transaction<'_>,
    proof: &SourceProof,
    event: &ParsedEvent,
    now: i64,
    policy: &dyn Policy,
) -> rusqlite::Result<Outcome> {
    if !proof.is_fresh(now) || !policy.recheck(tx, proof, now)? {
        return Ok(Outcome::Unauthorized);
    }
    let existing: Option<(i64, String)> = tx
        .query_row(
            "SELECT admission_id,content_hash FROM event WHERE source_id=?1 AND event_id=?2",
            params![proof.source_id, event.envelope().id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((id, hash)) = existing {
        if hash == event.digest() {
            return Ok(Outcome::Duplicate(id));
        }
        tx.execute(
            "INSERT INTO event_conflict (admission_id,original_hash,conflicting_hash,received)
             VALUES (?1,?2,?3,?4)",
            params![id, hash, event.digest(), now],
        )?;
        return Ok(Outcome::Conflict(id));
    }
    if !policy.accepts_new(tx, &proof.source_id, event)? {
        return Ok(Outcome::InvalidNew);
    }
    // Fan-out must insert the event and runs together in the same transaction.
    Ok(Outcome::NewIdentity)
}

impl Store {
    async fn admit_identity(
        &self,
        proof: SourceProof,
        event: ParsedEvent,
        clock: Arc<dyn Clock>,
        policy: Arc<dyn Policy>,
    ) -> Result<Outcome, StoreError> {
        self.write(move |tx| resolve_identity(tx, &proof, &event, clock.now_ms(), policy.as_ref()))
            .await
    }
}

#[cfg(test)]
mod tests;
