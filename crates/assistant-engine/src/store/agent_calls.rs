//! Durable dispatch acknowledgments for sessionless agent steps.
#![allow(clippy::disallowed_macros)]

use super::Store;
use crate::{
    ports::{
        agents::{AgentCallObserver, AgentCallOutcome, CallRecord},
        clock::Clock,
    },
    run::{ClaimToken, clock_ms},
};
use rusqlite::params;
use std::sync::{Arc, Mutex};

pub(crate) struct Journal {
    pub store: Store,
    pub token: ClaimToken,
    pub step: String,
    pub iteration: i64,
    pub clock: Arc<dyn Clock>,
    pub active: Mutex<Option<i64>>,
}

impl Store {
    pub(crate) fn agent_calls(
        &self,
        run: String,
        step: String,
        iteration: i64,
    ) -> Result<Option<i64>, super::StoreError> {
        self.read(move |tx| tx.query_row(
            "SELECT MIN(seq) FROM agent_call WHERE run_id=?1 AND step_id=?2 AND iteration=?3 AND read_only=0 AND (outcome IS NULL OR outcome='interrupted')",
            params![run, step, iteration], |row| row.get(0)))
    }
}

impl Journal {
    async fn record(&self, tool: &str, settlement: Option<(i64, AgentCallOutcome)>) -> Option<i64> {
        let token = self.token.clone();
        let generation = token.stored_generation().ok()?;
        let step = self.step.clone();
        let iteration = self.iteration;
        let tool = tool.to_owned();
        let clock = self.clock.clone();
        self.store.write(move |tx| {
            let Ok(now) = clock_ms(clock.as_ref()) else { return Ok(None) };
            let valid: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM run r WHERE id=?1 AND state='running' AND claim_owner=?2 AND claim_generation=?3 AND claim_expiry>?4 AND next_node=?5 AND iteration=?6 AND (?7 OR (cancel_requested=0 AND EXISTS (SELECT 1 FROM workflow w JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=w.id AND v.version=r.definition_version WHERE w.id=r.workflow_id AND w.state='enabled' AND NOT EXISTS(SELECT 1 FROM persona p WHERE p.id=w.persona_id AND p.state='paused')))))",
                params![token.run_id(), token.owner(), generation, now, step, iteration, settlement.is_some()], |r| r.get(0))?;
            if !valid { return Ok(None); }
            if let Some((seq, outcome)) = settlement {
                let outcome = match outcome {
                    AgentCallOutcome::Ok => "ok",
                    AgentCallOutcome::Error => "error",
                    AgentCallOutcome::Denied => "denied",
                    AgentCallOutcome::Interrupted => "interrupted",
                };
                let changed = tx.execute("UPDATE agent_call SET settled_at=?1,outcome=?2 WHERE run_id=?3 AND step_id=?4 AND seq=?5 AND iteration=?6 AND tool=?7 AND outcome IS NULL", params![now, outcome, token.run_id(), step, seq, iteration, tool])?;
                return Ok((changed == 1).then_some(seq));
            }
            let read_only = matches!(tool.as_str(), "read" | "grep" | "glob");
            let seq = tx.query_row("INSERT INTO agent_call(run_id,step_id,seq,iteration,tool,read_only,dispatched_at) VALUES (?1,?2,(SELECT COALESCE(MAX(seq),0)+1 FROM agent_call WHERE run_id=?1 AND step_id=?2),?3,?4,?5,?6) RETURNING seq", params![token.run_id(), step, iteration, tool, read_only, now], |r| r.get(0))?;
            Ok(Some(seq))
        }).await.ok().flatten()
    }
}

impl AgentCallObserver for Journal {
    fn sequence(&self) -> Option<i64> {
        *self.active.lock().ok()?
    }
    fn dispatched<'a>(&'a self, _: &'a str, tool: &'a str) -> CallRecord<'a> {
        Box::pin(async move {
            let Some(seq) = self.record(tool, None).await else {
                return false;
            };
            self.active.lock().is_ok_and(|mut active| {
                *active = Some(seq);
                true
            })
        })
    }

    fn settled<'a>(
        &'a self,
        _: &'a str,
        tool: &'a str,
        outcome: AgentCallOutcome,
    ) -> CallRecord<'a> {
        Box::pin(async move {
            let Some(seq) = self.active.lock().ok().and_then(|mut active| active.take()) else {
                return false;
            };
            self.record(tool, Some((seq, outcome))).await.is_some()
        })
    }
}
