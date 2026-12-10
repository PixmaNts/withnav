//! Transactional dispatcher reservation; production policy is not wired.
#![allow(clippy::disallowed_macros)]

use super::{Store, StoreError};
#[cfg(test)]
use crate::dispatcher::Sessions;
use crate::dispatcher::{Decision, Request, Reservation};
use crate::ports::clock::Clock;
use crate::run::{clock_ms, next_generation};
use rusqlite::{OptionalExtension, Transaction, params};
use std::sync::Arc;

/// Policy reads only transaction-local authoritative data. No production implementation exists.
pub(crate) trait Policy: Send + Sync {
    fn rights(&self, tx: &Transaction<'_>, persona: &str, required: &str)
    -> rusqlite::Result<bool>;
    fn within_budget(
        &self,
        tx: &Transaction<'_>,
        persona: &str,
        bucket: &str,
    ) -> rusqlite::Result<bool>;
}

impl Store {
    /// Release an unstarted reservation and reverse its original usage charge.
    /// A stale generation cannot release a newer reservation.
    #[cfg(test)]
    pub(crate) async fn recover_unstarted(
        &self,
        reservation: Reservation,
    ) -> Result<bool, StoreError> {
        self.write(move |tx| {
            let generation = i64::try_from(reservation.generation).map_err(|_| rusqlite::Error::InvalidQuery)?;
            let record: Option<(String,String)> = tx.query_row("SELECT persona_id,usage_bucket FROM dispatcher_reservation WHERE task_id=?1 AND generation=?2 AND session_id=?3 AND started=0", params![reservation.task_id,generation,reservation.session_id], |r| Ok((r.get(0)?,r.get(1)?))).optional()?;
            let Some((persona, bucket)) = record else { return Ok(false); };
            if tx.execute("UPDATE task SET state='todo',lock_owner=NULL,lock_expiry=NULL,revision=revision+1 WHERE id=?1 AND state='running' AND lock_owner=?2 AND last_lock_generation=?3", params![reservation.task_id,reservation.session_id,generation])? != 1 { return Ok(false); }
            if tx.execute("UPDATE dispatcher_usage SET deliveries=deliveries-1 WHERE persona_id=?1 AND bucket=?2 AND deliveries>0", params![persona,bucket])? != 1 { return Err(rusqlite::Error::InvalidQuery); }
            if tx.execute("DELETE FROM dispatcher_reservation WHERE task_id=?1 AND generation=?2 AND session_id=?3 AND started=0", params![reservation.task_id,generation,reservation.session_id])? != 1 { return Err(rusqlite::Error::InvalidQuery); }
            Ok(true)
        }).await
    }

    /// Mark the reserved generation started only while its task lock is live.
    pub(crate) async fn mark_started(
        &self,
        reservation: Reservation,
        clock: Arc<dyn Clock>,
    ) -> Result<bool, StoreError> {
        self.write(move |tx| {
            let now = clock_ms(clock.as_ref()).map_err(|_| rusqlite::Error::InvalidQuery)?;
            let generation = i64::try_from(reservation.generation).map_err(|_| rusqlite::Error::InvalidQuery)?;
            Ok(tx.execute("UPDATE dispatcher_reservation SET started=1 WHERE task_id=?1 AND generation=?2 AND session_id=?3 AND persona_id=?4 AND started=0 AND EXISTS(SELECT 1 FROM task WHERE id=?1 AND state='running' AND lock_owner=?3 AND last_lock_generation=?2 AND lock_expiry>?5)", params![reservation.task_id,generation,reservation.session_id,reservation.persona_id,now])? == 1)
        }).await
    }

    pub(crate) async fn reserve_task(
        &self,
        request: Request,
        clock: Arc<dyn Clock>,
        policy: Arc<dyn Policy>,
    ) -> Result<Decision, StoreError> {
        self.write(move |tx| {
            let now = clock_ms(clock.as_ref()).map_err(|_| rusqlite::Error::InvalidQuery)?;
            let expiry = now.checked_add(request.lease_ms).filter(|_| request.lease_ms > 0).ok_or(rusqlite::Error::InvalidQuery)?;
            if request.session_id.is_empty() || request.coordinator.is_empty() || request.usage_bucket.is_empty() { return Err(rusqlite::Error::InvalidQuery); }
            let task: Option<(String, Option<String>, String, i64, i64)> = tx.query_row("SELECT assignee_kind,assignee_id,required_rights,revision,last_lock_generation FROM task WHERE id=?1 AND state='todo'", [&request.task_id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?;
            let Some((kind, assignee, required, revision, generation)) = task else { return Ok(Decision::NotEligible); };
            if i64::try_from(request.expected_revision).ok() != Some(revision) || kind == "owner" { return Ok(Decision::NotEligible); }
            let rights = if kind == "persona" { policy.rights(tx, assignee.as_deref().ok_or(rusqlite::Error::InvalidQuery)?, &required)? } else { false };
            if !rights {
                let next_revision = revision.checked_add(1).ok_or(rusqlite::Error::InvalidQuery)?;
                tx.execute("UPDATE task SET assignee_kind='persona',assignee_id=?1,revision=?2 WHERE id=?3 AND revision=?4 AND state='todo'", params![request.coordinator,next_revision,request.task_id,revision])?;
                return Ok(Decision::Reassigned);
            }
            let persona = assignee.ok_or(rusqlite::Error::InvalidQuery)?;
            let enabled: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM persona WHERE id=?1 AND state='enabled')", [&persona], |r| r.get(0))?;
            let (total, per_persona): (i64,i64) = tx.query_row("SELECT count(*),coalesce(sum(persona_id=?1),0) FROM dispatcher_reservation", [&persona], |r| Ok((r.get(0)?,r.get(1)?)))?;
            // Pilot default, reversible: conservative limits until settings are wired.
            if !enabled || total >= 1 || per_persona >= 1 || !policy.within_budget(tx, &persona, &request.usage_bucket)? { return Ok(Decision::NotEligible); }
            let generation = u64::try_from(generation).ok().and_then(|g| next_generation(g).ok()).ok_or(rusqlite::Error::InvalidQuery)?;
            let next_revision = revision.checked_add(1).ok_or(rusqlite::Error::InvalidQuery)?;
            tx.execute("UPDATE task SET state='running',lock_owner=?1,lock_expiry=?2,last_lock_generation=?3,revision=?4 WHERE id=?5 AND state='todo' AND revision=?6", params![request.session_id,expiry,i64::try_from(generation).map_err(|_| rusqlite::Error::InvalidQuery)?,next_revision,request.task_id,revision])?;
            tx.execute("INSERT INTO dispatcher_reservation(task_id,generation,session_id,persona_id,usage_bucket) VALUES(?1,?2,?3,?4,?5)", params![request.task_id,i64::try_from(generation).map_err(|_| rusqlite::Error::InvalidQuery)?,request.session_id,persona,request.usage_bucket])?;
            tx.execute("INSERT INTO dispatcher_usage(persona_id,bucket,deliveries) VALUES(?1,?2,1) ON CONFLICT(persona_id,bucket) DO UPDATE SET deliveries=deliveries+1", params![persona,request.usage_bucket])?;
            Ok(Decision::Reserved(Reservation { task_id: request.task_id, persona_id: persona, session_id: request.session_id, generation }))
        }).await
    }

    /// Test-only orchestration; production start requires live fencing and recovery.
    #[cfg(test)]
    pub(crate) async fn dispatch<S: Sessions>(
        &self,
        request: Request,
        clock: Arc<dyn Clock>,
        policy: Arc<dyn Policy>,
        sessions: &S,
    ) -> Result<Decision, StoreError> {
        let decision = self.reserve_task(request, clock.clone(), policy).await?;
        if let Decision::Reserved(reservation) = &decision {
            if !self.mark_started(reservation.clone(), clock).await? {
                return Ok(Decision::NotEligible);
            }
            sessions
                .start(reservation.clone())
                .await
                .map_err(|_| StoreError::WriterStopped)?;
        }
        Ok(decision)
    }
}

#[cfg(test)]
mod tests;
