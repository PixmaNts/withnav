//! Store-owned effect transitions. Production permit issuance remains unavailable.
#![allow(clippy::disallowed_macros)]

use super::{Store, claim::map_store_error};
use crate::{
    Permit,
    ports::clock::Clock,
    run::{ClaimToken, RunError, clock_ms},
};
use assistant_core::execution::EffectClass;
use rusqlite::{OptionalExtension, Transaction, params};
use std::sync::Arc;

pub(crate) struct EffectCheckpoint {
    pub(crate) result: String,
    pub(crate) next_node: String,
    pub(crate) next_iteration: i64,
    pub(crate) remaining_ms: i64,
}

pub(crate) struct BeginEffect {
    pub(crate) token: ClaimToken,
    pub(crate) id: String,
    pub(crate) node_id: String,
    pub(crate) iteration: i64,
    pub(crate) attempt: i64,
    pub(crate) class: EffectClass,
    pub(crate) message_id: Option<String>,
    pub(crate) sending_account: Option<String>,
    pub(crate) checkpoint: EffectCheckpoint,
}

/// A call's class as `effect.effect_class` stores it: recovery decides by it whether the call may
/// be made again. The column's check admits these four words alone.
pub(super) fn class_name(class: EffectClass) -> &'static str {
    match class {
        EffectClass::Read => "read",
        EffectClass::Idempotent => "idempotent",
        EffectClass::Verifiable => "verifiable",
        EffectClass::NonIdempotent => "non_idempotent",
    }
}

/// The class a stored word names, if it names one.
pub(super) fn class_named(word: &str) -> Option<EffectClass> {
    Some(match word {
        "read" => EffectClass::Read,
        "idempotent" => EffectClass::Idempotent,
        "verifiable" => EffectClass::Verifiable,
        "non_idempotent" => EffectClass::NonIdempotent,
        _ => return None,
    })
}

type ExistingEffect = (
    String,
    String,
    String,
    i64,
    i64,
    String,
    Option<String>,
    Option<String>,
);

/// Records a call being sent as of unknown outcome, with its incident.
pub(super) fn mark_unknown(
    tx: &Transaction<'_>,
    run_id: &str,
    effect_id: &str,
    coordinator: &str,
    reason: &str,
) -> rusqlite::Result<()> {
    let incident = insert_unknown_incident(tx, run_id, effect_id, coordinator, reason)?;
    if tx.execute("UPDATE effect SET state='unknown',incident_task_id=?1 WHERE id=?2 AND run_id=?3 AND state='dispatching'", params![incident,effect_id,run_id])? != 1 { return Err(rusqlite::Error::QueryReturnedNoRows); }
    Ok(())
}

/// Must share the caller's transaction with stopping the run and changing the effect.
pub(super) fn record_unknown(
    tx: &Transaction<'_>,
    run_id: &str,
    effect_id: &str,
    coordinator: &str,
    reason: &str,
) -> rusqlite::Result<()> {
    mark_unknown(tx, run_id, effect_id, coordinator, reason)?;
    // Pilot timeout ruling: a timed-out run remains terminal while its effect is resolved.
    if tx.execute("UPDATE run SET state=CASE WHEN state='timed_out' THEN state ELSE 'stopped' END,claim_owner=NULL,claim_expiry=NULL WHERE id=?1 AND state IN ('running','timed_out')", [run_id])? != 1 { return Err(rusqlite::Error::QueryReturnedNoRows); }
    Ok(())
}

pub(super) fn insert_unknown_incident(
    tx: &Transaction<'_>,
    run_id: &str,
    effect_id: &str,
    coordinator: &str,
    reason: &str,
) -> rusqlite::Result<String> {
    let incident = crate::ids::effect_recovery(effect_id);
    super::kanban::insert_incident(
        tx,
        &incident,
        "effect_recovery",
        coordinator,
        "Effect outcome unknown",
        reason,
        &format!("run={run_id} effect={effect_id}"),
    )?;
    Ok(incident)
}

impl Store {
    /// Pilot timeout ruling: audit a verifiable effect without resuming its timed-out run.
    pub(crate) async fn resolve_timed_out_verification(
        &self,
        run_id: String,
        effect_id: String,
        verification: assistant_core::execution::Verification,
        coordinator: String,
    ) -> Result<(), RunError> {
        if coordinator.is_empty() {
            return Err(RunError::InvalidTransition);
        }
        self.write(move |tx| {
            let valid: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM effect e JOIN run r ON r.id=e.run_id WHERE r.id=?1 AND r.state='timed_out' AND e.id=?2 AND e.state='dispatching' AND e.effect_class='verifiable')", params![run_id,effect_id], |r| r.get(0))?;
            if !valid { return Ok(Err(RunError::InvalidTransition)); }
            match verification {
                assistant_core::execution::Verification::ConfirmedSent => {
                    if tx.execute("UPDATE effect SET state='sent',outcome='verified sent after timeout' WHERE id=?1 AND state='dispatching'", [&effect_id])? != 1 { return Err(rusqlite::Error::QueryReturnedNoRows); }
                }
                assistant_core::execution::Verification::ConfirmedNotSent => {
                    super::effects::record_unknown(tx,&run_id,&effect_id,&coordinator,"verified not sent after timeout; retry withheld")?;
                }
                assistant_core::execution::Verification::Inconclusive => {
                    super::effects::record_unknown(tx,&run_id,&effect_id,&coordinator,"verification inconclusive after timeout")?;
                }
            }
            Ok(Ok(()))
        }).await.map_err(map_store_error)?
    }
    /// Consumes a caller's permit only after checking that it names this exact effect.
    /// No production issuer exists until the authoritative guard is wired.
    pub(crate) async fn begin_effect(
        &self,
        request: BeginEffect,
        permit: Permit,
        clock: Arc<dyn Clock>,
    ) -> Result<Permit, RunError> {
        if permit.effect_key() != request.id {
            return Err(RunError::InvalidTransition);
        }
        let generation = request.token.stored_generation()?;
        self.write(move |tx| {
            let now = match clock_ms(clock.as_ref()) { Ok(now) => now, Err(error) => return Ok(Err(error)) };
            let valid: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM run WHERE id=?1 AND state='running' AND claim_owner=?2 AND claim_generation=?3 AND claim_expiry>?4 AND next_node=?5 AND iteration=?6)", params![request.token.run_id(), request.token.owner(), generation, now, request.node_id, request.iteration], |r| r.get(0))?;
            if !valid { return Ok(Err(RunError::StaleClaim)); }
            let conflicting: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM effect WHERE run_id=?1 AND id<>?2 AND (state='dispatching' OR (node_id=?3 AND iteration=?4 AND state NOT IN ('failed','refused'))))", params![request.token.run_id(), request.id, request.node_id, request.iteration], |r| r.get(0))?;
            if conflicting { return Ok(Err(RunError::InvalidTransition)); }
            let existing: Option<ExistingEffect> = tx.query_row("SELECT state,run_id,node_id,iteration,attempt,effect_class,message_id,sending_account FROM effect WHERE id=?1", [&request.id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?))).optional()?;
            if let Some((state, run, node, iteration, attempt, class, message_id, sending_account)) = existing.as_ref() {
                if !matches!(state.as_str(), "intent" | "failed") || run != request.token.run_id() || node != &request.node_id || *iteration != request.iteration || *attempt != request.attempt || class != class_name(request.class) || message_id != &request.message_id || sending_account != &request.sending_account { return Ok(Err(RunError::InvalidTransition)); }
                tx.execute("UPDATE effect SET state='dispatching',outcome=NULL WHERE id=?1", [&request.id])?;
            } else {
                tx.execute("INSERT INTO effect(id,run_id,node_id,iteration,attempt,effect_class,state,message_id,sending_account) VALUES (?1,?2,?3,?4,?5,?6,'dispatching',?7,?8)", params![request.id, request.token.run_id(), request.node_id, request.iteration, request.attempt, class_name(request.class), request.message_id, request.sending_account])?;
            }
            tx.execute("INSERT INTO effect_checkpoint(effect_id,node_result,next_node,next_iteration,remaining_ms) VALUES (?1,?2,?3,?4,?5) ON CONFLICT(effect_id) DO UPDATE SET node_result=excluded.node_result,next_node=excluded.next_node,next_iteration=excluded.next_iteration,remaining_ms=excluded.remaining_ms", params![request.id, request.checkpoint.result, request.checkpoint.next_node, request.checkpoint.next_iteration, request.checkpoint.remaining_ms])?;
            Ok(Ok(permit))
        }).await.map_err(map_store_error)?
    }

    /// Record a successful effect and its saved node result and next position together.
    pub(crate) async fn settle_sent(
        &self,
        token: ClaimToken,
        effect_id: String,
        outcome: String,
        active_elapsed: std::time::Duration,
        clock: Arc<dyn Clock>,
    ) -> Result<(), RunError> {
        let generation = token.stored_generation()?;
        self.write(move |tx| {
            let now = match clock_ms(clock.as_ref()) { Ok(now) => now, Err(error) => return Ok(Err(error)) };
            let row: Option<(String,i64,String,String,i64,i64,i64)> = tx.query_row("SELECT e.node_id,e.iteration,c.node_result,c.next_node,c.next_iteration,c.remaining_ms,r.remaining_allowance_ms FROM effect e JOIN effect_checkpoint c ON c.effect_id=e.id JOIN run r ON r.id=e.run_id WHERE e.id=?1 AND e.run_id=?2 AND e.state='dispatching' AND r.state='running' AND r.claim_owner=?3 AND r.claim_generation=?4 AND r.claim_expiry>?5 AND r.next_node=e.node_id AND r.iteration=e.iteration", params![effect_id,token.run_id(),token.owner(),generation,now], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?))).optional()?;
            let Some((node, iteration, result, next, next_iteration, remaining, current)) = row else { return Ok(Err(RunError::StaleClaim)); };
            tx.execute("UPDATE effect SET state='sent',outcome=?1 WHERE id=?2 AND state='dispatching'", params![outcome,effect_id])?;
            // Pilot: charge measured active time, rounding up; crash reservations remain separate.
            let remaining = u128::try_from(remaining.min(current)).unwrap_or(0).saturating_sub(active_elapsed.as_nanos().div_ceil(1_000_000));
            let remaining = i64::try_from(remaining).unwrap_or(0);
            tx.execute("UPDATE run SET next_node=?1,iteration=?2,remaining_allowance_ms=MIN(remaining_allowance_ms,?3) WHERE id=?4", params![next,next_iteration,remaining,token.run_id()])?;
            tx.execute("INSERT INTO node_result(run_id,node_id,iteration,result) VALUES (?1,?2,?3,?4)", params![token.run_id(),node,iteration,result])?;
            tx.execute("DELETE FROM effect_checkpoint WHERE effect_id=?1", [&effect_id])?;
            Ok(Ok(()))
        }).await.map_err(map_store_error)?
    }

    /// A definite failure can be retried only after a new authorization decision.
    pub(crate) async fn settle_failed(
        &self,
        token: ClaimToken,
        effect_id: String,
        outcome: String,
        clock: Arc<dyn Clock>,
    ) -> Result<(), RunError> {
        let generation = token.stored_generation()?;
        self.write(move |tx| {
            let now = match clock_ms(clock.as_ref()) { Ok(now) => now, Err(error) => return Ok(Err(error)) };
            let changed = tx.execute("UPDATE effect SET state='failed',outcome=?1 WHERE id=?2 AND run_id=?3 AND state='dispatching' AND EXISTS(SELECT 1 FROM run WHERE id=?3 AND state='running' AND claim_owner=?4 AND claim_generation=?5 AND claim_expiry>?6)", params![outcome,effect_id,token.run_id(),token.owner(),generation,now])?;
            Ok(if changed == 1 { Ok(()) } else { Err(RunError::StaleClaim) })
        }).await.map_err(map_store_error)?
    }

    /// A negative verification remains in doubt until process ownership is fenced.
    pub(crate) async fn resolve_verified(
        &self,
        hold: super::claim::RecoveryHold,
        effect_id: String,
        verification: assistant_core::execution::Verification,
        coordinator: String,
        clock: Arc<dyn Clock>,
    ) -> Result<(), RunError> {
        let token = hold.token().clone();
        let generation = token.stored_generation()?;
        self.write(move |tx| {
            let now = match clock_ms(clock.as_ref()) { Ok(now) => now, Err(error) => return Ok(Err(error)) };
            let valid: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM run r JOIN effect e ON e.run_id=r.id WHERE r.id=?1 AND r.state='running' AND r.claim_owner=?2 AND r.claim_generation=?3 AND r.claim_expiry>?4 AND e.id=?5 AND e.state='dispatching' AND e.effect_class='verifiable')", params![token.run_id(),token.owner(),generation,now,effect_id], |r| r.get(0))?;
            if !valid { return Ok(Err(RunError::StaleClaim)); }
            if verification == assistant_core::execution::Verification::ConfirmedSent {
                let row: Option<(String,i64,String,String,i64,i64)> = tx.query_row("SELECT e.node_id,e.iteration,c.node_result,c.next_node,c.next_iteration,c.remaining_ms FROM effect e JOIN effect_checkpoint c ON c.effect_id=e.id JOIN run r ON r.id=e.run_id WHERE e.id=?1 AND r.next_node=e.node_id AND r.iteration=e.iteration", [&effect_id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).optional()?;
                let Some((node, iteration, result, next, next_iteration, remaining)) = row else { return Ok(Err(RunError::InvalidTransition)); };
                tx.execute("UPDATE effect SET state='sent',outcome='verified sent' WHERE id=?1 AND state='dispatching'", [&effect_id])?;
                tx.execute("UPDATE run SET state='queued',claim_owner=NULL,claim_expiry=NULL,next_node=?1,iteration=?2,remaining_allowance_ms=?3 WHERE id=?4", params![next,next_iteration,remaining,token.run_id()])?;
                tx.execute("INSERT INTO node_result(run_id,node_id,iteration,result) VALUES (?1,?2,?3,?4)", params![token.run_id(),node,iteration,result])?;
                tx.execute("DELETE FROM effect_checkpoint WHERE effect_id=?1", [&effect_id])?;
                return Ok(Ok(()));
            }
            record_unknown(tx, token.run_id(), &effect_id, &coordinator, "verification did not establish a safe outcome")?;
            Ok(Ok(()))
        }).await.map_err(map_store_error)?
    }
}

pub(crate) mod tool;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod retry_identity_tests;
