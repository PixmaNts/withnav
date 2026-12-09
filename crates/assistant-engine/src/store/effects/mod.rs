//! Store-owned effect transitions. Production permit issuance remains unavailable.
#![allow(clippy::disallowed_macros)]

use super::{Store, claim::map_store_error};
use crate::{
    Permit,
    ports::clock::Clock,
    run::{ClaimToken, RunError, clock_ms},
};
use assistant_core::execution::EffectClass;
use rusqlite::{OptionalExtension, params};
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

fn class_name(class: EffectClass) -> &'static str {
    match class {
        EffectClass::Read => "read",
        EffectClass::Idempotent => "idempotent",
        EffectClass::Verifiable => "verifiable",
        EffectClass::NonIdempotent => "non_idempotent",
    }
}

impl Store {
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
            let existing: Option<(String,String,String,i64,i64,String)> = tx.query_row("SELECT state,run_id,node_id,iteration,attempt,effect_class FROM effect WHERE id=?1", [&request.id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).optional()?;
            if let Some((state, run, node, iteration, attempt, class)) = existing.as_ref() {
                if !matches!(state.as_str(), "intent" | "failed") || run != request.token.run_id() || node != &request.node_id || *iteration != request.iteration || *attempt != request.attempt || class != class_name(request.class) { return Ok(Err(RunError::InvalidTransition)); }
                tx.execute("UPDATE effect SET state='dispatching',message_id=?1,sending_account=?2,outcome=NULL WHERE id=?3", params![request.message_id,request.sending_account,request.id])?;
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
        clock: Arc<dyn Clock>,
    ) -> Result<(), RunError> {
        let generation = token.stored_generation()?;
        self.write(move |tx| {
            let now = match clock_ms(clock.as_ref()) { Ok(now) => now, Err(error) => return Ok(Err(error)) };
            let row: Option<(String,i64,String,String,i64,i64)> = tx.query_row("SELECT e.node_id,e.iteration,c.node_result,c.next_node,c.next_iteration,c.remaining_ms FROM effect e JOIN effect_checkpoint c ON c.effect_id=e.id JOIN run r ON r.id=e.run_id WHERE e.id=?1 AND e.run_id=?2 AND e.state='dispatching' AND r.state='running' AND r.claim_owner=?3 AND r.claim_generation=?4 AND r.claim_expiry>?5 AND r.next_node=e.node_id AND r.iteration=e.iteration", params![effect_id,token.run_id(),token.owner(),generation,now], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).optional()?;
            let Some((node, iteration, result, next, next_iteration, remaining)) = row else { return Ok(Err(RunError::StaleClaim)); };
            tx.execute("UPDATE effect SET state='sent',outcome=?1 WHERE id=?2 AND state='dispatching'", params![outcome,effect_id])?;
            tx.execute("UPDATE run SET next_node=?1,iteration=?2,remaining_allowance_ms=?3 WHERE id=?4", params![next,next_iteration,remaining,token.run_id()])?;
            tx.execute("INSERT INTO node_result(run_id,node_id,iteration,result) VALUES (?1,?2,?3,?4)", params![token.run_id(),node,iteration,result])?;
            Ok(Ok(()))
        }).await.map_err(map_store_error)?
    }
}

#[cfg(test)]
mod tests;
