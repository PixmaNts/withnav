//! Store-owned run acquisition; all selection and fencing happen in one transaction.
#![allow(clippy::disallowed_macros)]

use super::effects::class_named;
use super::{Store, StoreError};
use crate::effects::recovery::{RecoveryDecision, on_doubt};
use crate::{
    ports::clock::Clock,
    run::{ClaimToken, RunError, clock_ms, next_generation},
};
use assistant_core::execution::EffectClass;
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

#[derive(Debug, Clone)]
pub(crate) enum ReclaimOutcome {
    Absent,
    Queued,
    Stopped,
    Verify {
        hold: RecoveryHold,
        request: crate::ports::verification::VerificationRequest,
    },
}

/// A verification hold cannot be used to dispatch or settle an ordinary effect.
#[derive(Debug, Clone)]
pub(crate) struct RecoveryHold(ClaimToken);

impl RecoveryHold {
    pub(super) fn token(&self) -> &ClaimToken {
        &self.0
    }

    /// The run under verification.
    pub(crate) fn run_id(&self) -> &str {
        self.0.run_id()
    }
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
    /// Bounded discovery for terminal runs whose effect audit was interrupted. Test-only: the
    /// journey fixture walks it; the product leaves a timed-out run terminal.
    #[cfg(any(test, all(feature = "test-support", assistant_test_support)))]
    pub(crate) async fn timed_out_with_dispatching_effects(
        &self,
        limit: u32,
    ) -> Result<Vec<String>, RunError> {
        self.write(move |tx| {
            let mut statement = tx.prepare("SELECT r.id FROM run r WHERE r.state='timed_out' AND EXISTS (SELECT 1 FROM effect e WHERE e.run_id=r.id AND e.state='dispatching') ORDER BY r.id LIMIT ?1")?;
            statement.query_map([limit], |row| row.get(0))?.collect::<rusqlite::Result<Vec<_>>>()
        }).await.map_err(map_store_error)
    }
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

    /// Pilot: timed-out runs remain terminal while unresolved effects are inspected.
    /// Test-only, with [`Self::timed_out_with_dispatching_effects`].
    #[cfg(any(test, all(feature = "test-support", assistant_test_support)))]
    pub(crate) async fn recover_timed_out_effect(
        &self,
        run_id: String,
        coordinator: String,
    ) -> Result<Option<crate::ports::verification::VerificationRequest>, RunError> {
        if coordinator.is_empty() {
            return Err(RunError::InvalidTransition);
        }
        self.write(move |tx| {
            let row: Option<(String,String,Option<String>,Option<String>)> = tx.query_row("SELECT e.id,e.effect_class,e.message_id,e.sending_account FROM effect e JOIN run r ON r.id=e.run_id WHERE r.id=?1 AND r.state='timed_out' AND e.state='dispatching'", [&run_id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
            let Some((id,class,message_id,sending_account)) = row else { return Ok(Ok(None)); };
            if class_named(&class) == Some(EffectClass::Verifiable) { return Ok(Ok(Some(crate::ports::verification::VerificationRequest { effect_id:id, message_id, sending_account }))); }
            super::effects::record_unknown(tx,&run_id,&id,&coordinator,"effect in doubt after timeout")?;
            Ok(Ok(None))
        }).await.map_err(map_store_error)?
    }
    /// Recover one expired run; effect transitions and queue/incident changes commit together.
    pub(crate) async fn reclaim_expired(
        &self,
        run_id: String,
        owner: String,
        lease_ms: i64,
        clock: Arc<dyn Clock>,
        coordinator: String,
    ) -> Result<ReclaimOutcome, RunError> {
        if lease_ms <= 0 || owner.is_empty() || coordinator.is_empty() {
            return Err(RunError::InvalidExpiry);
        }
        self.write(move |tx| {
            let now = match clock_ms(clock.as_ref()) { Ok(now) => now, Err(error) => return Ok(Err(error)) };
            let Some(expiry) = now.checked_add(lease_ms) else { return Ok(Err(RunError::InvalidExpiry)); };
            let generation: Option<i64> = tx.query_row("SELECT claim_generation FROM run WHERE id=?1 AND state='running' AND claim_expiry<=?2", params![run_id,now], |r| r.get(0)).optional()?;
            let Some(generation) = generation else { return Ok(Ok(ReclaimOutcome::Absent)); };
            let mut statement = tx.prepare("SELECT id,effect_class,message_id,sending_account FROM effect WHERE run_id=?1 AND state='dispatching' ORDER BY id")?;
            let effects = statement.query_map([&run_id], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,Option<String>>(2)?,r.get::<_,Option<String>>(3)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            drop(statement);
            // A word that names no class is taken for the one that is never sent again.
            let decision = |class: &str| on_doubt(class_named(class).unwrap_or(EffectClass::NonIdempotent));
            let uncertain = effects.iter().find(|(_,class,_,_)| decision(class) == RecoveryDecision::RecordUnknownAndIncident);
            if let Some((id,_,_,_)) = uncertain {
                super::effects::record_unknown(tx, &run_id, id, &coordinator, "non-idempotent effect in doubt")?;
                return Ok(Ok(ReclaimOutcome::Stopped));
            }
            if let Some((id,_,message_id,account)) = effects.iter().find(|(_,class,_,_)| decision(class) == RecoveryDecision::Verify) {
                if effects.len() != 1 { return Err(rusqlite::Error::InvalidQuery); }
                let next = match u64::try_from(generation).ok().and_then(|n| next_generation(n).ok()) { Some(next) => next, None => return Ok(Err(RunError::GenerationExhausted)) };
                let token = match ClaimToken::new(run_id.clone(), owner.clone(), next) { Ok(token) => token, Err(error) => return Ok(Err(error)) };
                if tx.execute("UPDATE run SET claim_owner=?1,claim_generation=?2,claim_expiry=?3 WHERE id=?4 AND state='running' AND claim_generation=?5 AND claim_expiry<=?6", params![owner,token.stored_generation().expect("validated"),expiry,run_id,generation,now])? != 1 { return Err(rusqlite::Error::QueryReturnedNoRows); }
                return Ok(Ok(ReclaimOutcome::Verify { hold: RecoveryHold(token), request: crate::ports::verification::VerificationRequest { effect_id: id.clone(), message_id: message_id.clone(), sending_account: account.clone() } }));
            }
            tx.execute(concat!("UPDATE effect SET state='intent' WHERE run_id=?1 AND state='dispatching' AND effect_class IN (", sql_repeatable_effect_classes!(), ")"), [&run_id])?;
            if tx.execute("UPDATE run SET state='queued',claim_owner=NULL,claim_expiry=NULL WHERE id=?1 AND state='running' AND claim_generation=?2 AND claim_expiry<=?3", params![run_id,generation,now])? != 1 { return Err(rusqlite::Error::QueryReturnedNoRows); }
            Ok(Ok(ReclaimOutcome::Queued))
        }).await.map_err(map_store_error)?
    }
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
