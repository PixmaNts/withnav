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

    /// Whether this caller claims a run triggered by an event admitted from `source` (none for a
    /// run no event started); a caller scoped to one source leaves every other run queued.
    fn claims_source(&self, _source: Option<&str>) -> bool {
        true
    }
}

// A queued run of a workflow with a pause control row is not started while the workflow is
// paused, nor while its persona is paused or missing, whatever source started it: a paused
// workflow keeps its new events as queued pinned runs, so this barrier is what keeps them from
// starting. A paused persona keeps every queued run of its workflows the same way, row or not:
// it goes on from where it stands at the resume, its allowance untouched since only a step's own
// time is taken from it. A run asked to stop is claimed whatever holds its workflow, and ahead of
// its turn: the claim only ends it, and nothing else would. Claims already taken, their renewal
// and expired-claim recovery are not affected.
const CANDIDATES: &str = "SELECT r.id, r.workflow_id, r.claim_generation, r.remaining_allowance_ms, w.mode,
    (SELECT count(*) FROM run busy WHERE busy.workflow_id=r.workflow_id
     AND busy.id<>r.id AND busy.state='running'),
    EXISTS(SELECT 1 FROM run prior WHERE prior.workflow_id=r.workflow_id AND prior.id<>r.id
     AND prior.state IN ('queued','running','waiting')
     AND (prior.admission_sequence < r.admission_sequence OR
          (prior.admission_sequence = r.admission_sequence AND prior.id < r.id))),
    EXISTS(SELECT 1 FROM run waiting WHERE waiting.workflow_id=r.workflow_id AND waiting.state='waiting'),
    e.source_id, r.cancel_requested<>0
    FROM run r JOIN workflow w ON w.id=r.workflow_id LEFT JOIN event e ON e.admission_id=r.event_admission_id
    WHERE r.state='queued' AND r.claim_owner IS NULL
    AND (r.cancel_requested<>0 OR (w.state<>'invalid'
    AND NOT EXISTS(SELECT 1 FROM persona p WHERE p.id=w.persona_id AND p.state='paused')
    AND NOT EXISTS(SELECT 1 FROM workflow_pause_control c
      WHERE c.workflow_id=r.workflow_id AND (c.paused=1 OR (w.persona_id IS NOT NULL AND
         NOT EXISTS(SELECT 1 FROM persona p WHERE p.id=w.persona_id AND p.state='enabled'))))))
    ORDER BY r.admission_sequence, r.id";

impl Store {
    /// Discover expired claims in bounded batches; reclaim rechecks under the writer lock.
    /// With `source`, only runs started by an event admitted from it, so other runs never fill
    /// the batch.
    pub(crate) async fn expired_runs(
        &self,
        limit: u32,
        source: Option<String>,
        clock: Arc<dyn Clock>,
    ) -> Result<Vec<String>, RunError> {
        self.write(move |tx| {
            let now = match clock_ms(clock.as_ref()) {
                Ok(now) => now,
                Err(error) => return Ok(Err(error)),
            };
            let mut statement = tx.prepare(
                "SELECT r.id FROM run r LEFT JOIN event e ON e.admission_id=r.event_admission_id
                WHERE r.state='running' AND r.claim_expiry<=?1 AND (?3 IS NULL OR e.source_id=?3)
                ORDER BY r.claim_expiry,r.id LIMIT ?2",
            )?;
            let ids = statement
                .query_map(params![now, limit, source], |row| row.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(Ok(ids))
        })
        .await
        .map_err(map_store_error)?
    }

    /// Takes back a run whose claim expired: the process that drove it stopped. A call it had
    /// noted and not settled goes back to `intent`, to be sent again, when repeating it is
    /// harmless; any other is of unknown outcome and stops the run with an incident.
    pub(crate) async fn reclaim_expired(
        &self,
        run_id: String,
        clock: Arc<dyn Clock>,
        coordinator: String,
    ) -> Result<(), RunError> {
        self.write(move |tx| {
            let now = match clock_ms(clock.as_ref()) {
                Ok(now) => now,
                Err(error) => return Ok(Err(error)),
            };
            let expired: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM run WHERE id=?1 AND state='running' AND claim_expiry<=?2)",
                params![run_id, now],
                |r| r.get(0),
            )?;
            if !expired {
                return Ok(Ok(()));
            }
            let in_doubt: Option<String> = tx
                .query_row(
                    "SELECT id FROM effect WHERE run_id=?1 AND state='dispatching' AND effect_class='non_idempotent'",
                    [&run_id],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(effect) = in_doubt {
                let reason = "non-idempotent effect in doubt";
                super::effects::record_unknown(tx, &run_id, &effect, &coordinator, reason)?;
            } else {
                tx.execute(
                    "UPDATE effect SET state='intent' WHERE run_id=?1 AND state='dispatching'",
                    [&run_id],
                )?;
                tx.execute(
                    "UPDATE run SET state='queued',claim_owner=NULL,claim_expiry=NULL WHERE id=?1",
                    [&run_id],
                )?;
            }
            Ok(Ok(()))
        })
        .await
        .map_err(map_store_error)?
    }

    /// Once admitted to the writer, cancellation cannot undo the claim: a caller that abandons
    /// its future leaves it to [`Self::reclaim_expired`].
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
                let source: Option<String> = row.get(8)?;
                if !limits.claims_source(source.as_deref()) { continue; }
                let stopping: bool = row.get(9)?;
                let eligible = if stopping { true } else if mode == "queued" { active == 0 && !prior && !waiting } else {
                    let Some(limit) = limits.parallel_limit(&workflow) else { tracing::error!(workflow_id=%workflow, "parallel limit unavailable; skipping run"); continue; };
                    active < i64::from(limit)
                };
                if !eligible { continue; }
                let generation = match u64::try_from(current).ok().and_then(|g| next_generation(g).ok()) { Some(g) => g, None => { exhausted = true; continue; } };
                let token = match ClaimToken::new(id.clone(), owner.clone(), generation) { Ok(token) => token, Err(error) => return Ok(Err(error)) };
                drop(rows);
                drop(statement);
                // A run admitted without a position starts at its pinned definition's first step, bound
                // here under the claim so no worker ever reads a run without one.
                let changed = tx.execute("UPDATE run SET state='running', claim_owner=?1, claim_generation=?2, claim_expiry=?3, wait_reason=CASE WHEN wait_reason='schedule' THEN NULL ELSE wait_reason END,
                    next_node=COALESCE(next_node,(SELECT json_extract(v.definition,'$.steps[0].id') FROM definition_version v
                      WHERE v.target_kind='workflow' AND v.target_id=run.workflow_id AND v.version=run.definition_version))
                    WHERE id=?4 AND state='queued' AND claim_owner IS NULL", params![owner, token.stored_generation().expect("validated generation"), expiry, id])?;
                if changed != 1 { return Err(rusqlite::Error::QueryReturnedNoRows); }
                return Ok(Ok(Some(ClaimedRun { token, expires_at: expiry, remaining_ms: remaining })));
            }
            if exhausted { Ok(Err(RunError::GenerationExhausted)) } else { Ok(Ok(None)) }
        }).await.map_err(map_store_error)?
    }

    /// Put a claimed run back in the queue between two steps, its position and allowance kept,
    /// because its persona was paused. False when the claim no longer holds.
    pub(crate) async fn release_claim(
        &self,
        token: ClaimToken,
        clock: Arc<dyn Clock>,
    ) -> Result<bool, RunError> {
        let generation = token.stored_generation()?;
        self.write(move |tx| {
            let now = match clock_ms(clock.as_ref()) { Ok(now) => now, Err(error) => return Ok(Err(error)) };
            Ok(Ok(tx.execute(
                "UPDATE run SET state='queued', claim_owner=NULL, claim_expiry=NULL
                 WHERE id=?1 AND state='running' AND claim_owner=?2 AND claim_generation=?3 AND claim_expiry>?4
                   AND NOT EXISTS(SELECT 1 FROM effect e WHERE e.run_id=run.id AND e.state='dispatching')",
                params![token.run_id(), token.owner(), generation, now],
            )? == 1))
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
