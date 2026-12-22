//! Fenced completion and workflow streak update.
#![allow(clippy::disallowed_macros)]
use super::{Store, claim::map_store_error, kanban::insert_incident};
use crate::{
    ports::clock::Clock,
    run::{ClaimToken, RunError, clock_ms},
    workers::failure_streak::{self, CompletedRun, Streak},
};
use rusqlite::{OptionalExtension, params};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FinishOutcome {
    Succeeded,
    FailureBranch,
    Failed,
    InvalidModelResponse,
    TimedOut,
    Cancelled,
    Revoked,
    RevokedFailureBranch,
    OutsideServiceUnavailable,
    AgentEffectUnknown(i64),
}

impl FinishOutcome {
    fn state(self) -> &'static str {
        match self {
            Self::Succeeded | Self::FailureBranch | Self::RevokedFailureBranch => "succeeded",
            Self::TimedOut => "timed_out",
            Self::Cancelled => "cancelled",
            Self::Failed
            | Self::AgentEffectUnknown(_)
            | Self::InvalidModelResponse
            | Self::Revoked
            | Self::OutsideServiceUnavailable => "failed",
        }
    }
    fn category(self) -> CompletedRun {
        match self {
            Self::Succeeded => CompletedRun::Succeeded,
            Self::FailureBranch => CompletedRun::FailureBranch,
            Self::Failed | Self::InvalidModelResponse | Self::AgentEffectUnknown(_) => {
                CompletedRun::Failed
            }
            Self::TimedOut => CompletedRun::TimedOut,
            Self::Cancelled => CompletedRun::Cancelled,
            Self::Revoked | Self::RevokedFailureBranch => CompletedRun::Revoked,
            Self::OutsideServiceUnavailable => CompletedRun::OutsideServiceUnavailable,
        }
    }
    fn cause(self) -> Option<&'static str> {
        match self {
            Self::Failed => Some("failure"),
            Self::AgentEffectUnknown(_) => Some("effect_unknown"),
            Self::InvalidModelResponse => Some("invalid_response"),
            Self::TimedOut => Some("timeout"),
            Self::Revoked => Some("revoked"),
            Self::OutsideServiceUnavailable => Some("outside_service_unavailable"),
            _ => None,
        }
    }
}

impl Store {
    /// Caller supplies the classified outcome and expected persisted cursor.
    pub(crate) async fn finish_run(
        &self,
        token: ClaimToken,
        outcome: FinishOutcome,
        expected_node: String,
        iteration: i64,
        coordinator: String,
        clock: Arc<dyn Clock>,
    ) -> Result<(), RunError> {
        self.finish_run_with_result(
            token,
            outcome,
            (expected_node, iteration),
            coordinator,
            clock,
            None,
        )
        .await
    }

    pub(crate) async fn finish_run_with_result(
        &self,
        token: ClaimToken,
        outcome: FinishOutcome,
        position: (String, i64),
        coordinator: String,
        clock: Arc<dyn Clock>,
        result: Option<(String, i64, i64, Option<String>)>,
    ) -> Result<(), RunError> {
        let (expected_node, iteration) = position;
        if coordinator.is_empty() {
            return Err(RunError::InvalidTransition);
        }
        let generation = token.stored_generation()?;
        let result = self.write(move |tx| {
            let now = match clock_ms(clock.as_ref()) { Ok(now) => now, Err(error) => return Ok(Err(error)) };
            let row: Option<(String,i64,String,i64)> = tx.query_row("SELECT r.workflow_id,w.failure_streak,w.state,r.cancel_requested FROM run r JOIN workflow w ON w.id=r.workflow_id WHERE r.id=?1 AND r.state='running' AND r.claim_owner=?2 AND r.claim_generation=?3 AND r.claim_expiry>?4 AND r.next_node=?5 AND r.iteration=?6 AND (?7 OR NOT EXISTS (SELECT 1 FROM effect WHERE run_id=r.id AND state='dispatching'))", params![token.run_id(),token.owner(),generation,now,expected_node,iteration,outcome == FinishOutcome::TimedOut], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
            let Some((workflow,streak,state,cancel_requested)) = row else {
                let live: Option<(Option<String>,i64,bool)> = tx.query_row("SELECT next_node,iteration,EXISTS(SELECT 1 FROM effect WHERE run_id=run.id AND state='dispatching') FROM run WHERE id=?1 AND state='running' AND claim_owner=?2 AND claim_generation=?3 AND claim_expiry>?4",params![token.run_id(),token.owner(),generation,now],|r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
                return Ok(Err(match live { None => RunError::StaleClaim, Some((node,current,_)) if node.as_deref()!=Some(expected_node.as_str()) || current!=iteration => RunError::IterationMismatch, Some(_) => RunError::InvalidTransition }));
            };
            // Read in the transaction that ends the run: one asked to stop while its last step
            // ran is cancelled, whether that step failed or was the end. A call whose outcome is
            // unknown, or still being sent after a timeout, is never hidden behind it.
            let sending: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM effect WHERE run_id=?1 AND state='dispatching')", [token.run_id()], |r| r.get(0))?;
            let outcome = match super::agent_calls::in_doubt(tx, token.run_id(), &expected_node, iteration)? {
                Some(seq) => FinishOutcome::AgentEffectUnknown(seq),
                None if cancel_requested != 0 && !sending => FinishOutcome::Cancelled,
                None if outcome == FinishOutcome::Cancelled => return Ok(Err(RunError::InvalidTransition)),
                None => outcome,
            };
            if outcome == FinishOutcome::Cancelled && let Some((_, _, _, Some(detail))) = &result {
                // The run ends cancelled, as asked: what its last step met is said here only.
                tracing::info!(run_id = token.run_id(), step = %expected_node, detail, "the last step of a cancelled run had failed");
            }
            let result = if matches!(outcome, FinishOutcome::AgentEffectUnknown(_)) {
                Some((serde_json::json!({"error":"effect_unknown"}).to_string(), 0, result.as_ref().map_or_else(|| tx.query_row("SELECT remaining_allowance_ms FROM run WHERE id=?1", [token.run_id()], |r| r.get(0)), |r| Ok(r.2))?, None))
            } else if outcome == FinishOutcome::Cancelled { None } else { result };
            if let FinishOutcome::AgentEffectUnknown(seq) = outcome {
                super::effects::insert_unknown_incident(tx, token.run_id(), &format!("agent:{}:{expected_node}:{seq}", token.run_id()), &coordinator, "an agent tool may have acted before its outcome was recorded")?;
            }
            let mut failure_cause = outcome.cause().map(str::to_owned);
            if let Some((result, duration_ms, remaining_ms, detail)) = result {
                tx.execute("INSERT INTO node_result (run_id,node_id,iteration,result,duration_ms) VALUES (?1,?2,?3,?4,?5)", params![token.run_id(), expected_node, iteration, result, duration_ms])?;
                tx.execute("UPDATE run SET remaining_allowance_ms=?1 WHERE id=?2", params![remaining_ms, token.run_id()])?;
                if detail.is_some() { failure_cause = detail; }
            }
            let streak = if state == "invalid" || streak >= 3 { Streak::Invalid } else { match streak { 0 => Streak::Zero, 1 => Streak::One, 2 => Streak::Two, _ => return Err(rusqlite::Error::InvalidQuery) } };
            let decision = failure_streak::finish(streak, if cancel_requested != 0 { CompletedRun::Cancelled } else { outcome.category() });
            let next = match decision.streak { Streak::Zero => 0, Streak::One => 1, Streak::Two => 2, Streak::Invalid => 3 };
            let seq: i64 = tx.query_row("SELECT COALESCE(MAX(finished_sequence),0) + 1 FROM run", [], |r| r.get(0))?;
            if tx.execute("UPDATE run SET state=?1,claim_owner=NULL,claim_expiry=NULL,finished_at=?2,finished_sequence=?3,failure_cause=COALESCE(?4,failure_cause) WHERE id=?5 AND state='running' AND claim_owner=?6 AND claim_generation=?7 AND claim_expiry>?2", params![outcome.state(),now,seq,failure_cause,token.run_id(),token.owner(),generation])? != 1 { return Err(rusqlite::Error::QueryReturnedNoRows); }
            if matches!(outcome, FinishOutcome::Cancelled | FinishOutcome::TimedOut) {
                super::calls::cancel_linked_child(tx, token.run_id(), &expected_node)?;
            }
            if outcome == FinishOutcome::Cancelled { super::cancel::withdraw_cards(tx, token.run_id())?; }
            if streak != Streak::Invalid { tx.execute("UPDATE workflow SET failure_streak=?1,state=CASE WHEN ?2 AND state<>'disabled' THEN 'invalid' ELSE state END WHERE id=?3", params![next,decision.invalidate_and_create_incident,workflow])?; }
            if decision.invalidate_and_create_incident && state == "disabled" { super::retire::end_invalidated(tx, &workflow, now)?; }
            if decision.invalidate_and_create_incident { insert_incident(tx, &format!("workflow-failure:{}:{}",workflow,token.run_id()), "workflow_failure", &coordinator, "Workflow invalidated", "Three consecutive runs failed or timed out.", &format!("workflow={workflow} run={}",token.run_id()))?; }
            Ok(Ok(outcome))
        }).await.map_err(map_store_error)?;
        if matches!(
            result,
            Ok(FinishOutcome::Cancelled | FinishOutcome::TimedOut)
        ) {
            self.schedule_changed.notify_one();
        }
        result.map(|_| ())
    }
}

#[cfg(test)]
mod tests;
