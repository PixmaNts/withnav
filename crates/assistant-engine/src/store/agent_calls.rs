//! Durable dispatch acknowledgments for sessionless agent steps.
#![allow(clippy::disallowed_macros)]

use super::Store;
use super::drive::Pinned;
use crate::{
    ports::{
        agents::{AgentCallObserver, AgentCallOutcome, CallRecord},
        clock::Clock,
    },
    run::{ClaimToken, clock_ms},
};
use rusqlite::{OptionalExtension, Transaction, params};
use std::sync::{Arc, Mutex};

/// The first call of an agent step that may have acted and whose outcome was never recorded.
pub(super) fn in_doubt(
    tx: &Transaction<'_>,
    run: &str,
    step: &str,
    iteration: i64,
) -> rusqlite::Result<Option<i64>> {
    tx.query_row(
        "SELECT MIN(seq) FROM agent_call WHERE run_id=?1 AND step_id=?2 AND iteration=?3
           AND read_only=0 AND (outcome IS NULL OR outcome='interrupted')",
        params![run, step, iteration],
        |r| r.get(0),
    )
}

pub(crate) struct Journal {
    pub store: Store,
    pub token: ClaimToken,
    pub step: String,
    pub iteration: i64,
    pub clock: Arc<dyn Clock>,
    pub active: Mutex<Option<i64>>,
    pub refusal: Mutex<Option<Pinned>>,
    /// The `result` the step declares, and the most bytes of it.
    pub result: Option<(serde_json::Value, usize)>,
}

impl Store {
    pub(crate) fn agent_calls(
        &self,
        run: String,
        step: String,
        iteration: i64,
        resume: bool,
    ) -> Result<Option<i64>, super::StoreError> {
        self.read(move |tx| tx.query_row(
            "SELECT MIN(seq) FROM agent_call WHERE run_id=?1 AND step_id=?2 AND iteration=?3 AND read_only=0 AND (?4 OR outcome IS NULL OR outcome='interrupted')",
            params![run, step, iteration, resume], |row| row.get(0)))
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
        let result = self.store.write(move |tx| {
            let refused = |reason| Ok(Err(reason));
            let Ok(now) = clock_ms(clock.as_ref()) else { return refused(Pinned::Stale) };
            let state: Option<(bool, bool)> = tx.query_row(
                "SELECT cancel_requested=1, EXISTS (SELECT 1 FROM workflow w JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=w.id AND v.version=r.definition_version WHERE w.id=r.workflow_id AND w.state<>'invalid' AND NOT EXISTS(SELECT 1 FROM persona p WHERE p.id=w.persona_id AND p.state='paused')) FROM run r WHERE id=?1 AND state='running' AND claim_owner=?2 AND claim_generation=?3 AND claim_expiry>?4 AND next_node=?5 AND iteration=?6",
                params![token.run_id(), token.owner(), generation, now, step, iteration], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
            match state {
                None => return refused(Pinned::Stale),
                Some((true, _)) if settlement.is_none() => return refused(Pinned::CancelRequested),
                Some((_, false)) if settlement.is_none() => return refused(Pinned::Withdrawn),
                _ => {}
            }
            if let Some((seq, outcome)) = settlement {
                let outcome = match outcome {
                    AgentCallOutcome::Ok => "ok",
                    AgentCallOutcome::Error => "error",
                    AgentCallOutcome::Denied => "denied",
                    AgentCallOutcome::Interrupted => "interrupted",
                    AgentCallOutcome::Unknown => "unknown",
                };
                let changed = tx.execute("UPDATE agent_call SET settled_at=?1,outcome=?2 WHERE run_id=?3 AND step_id=?4 AND seq=?5 AND iteration=?6 AND tool=?7 AND outcome IS NULL", params![now, outcome, token.run_id(), step, seq, iteration, tool])?;
                return Ok(if changed == 1 { Ok(seq) } else { Err(Pinned::Stale) });
            }
            let read_only = assistant_core::definitions::validator::AGENT_READ_ONLY_TOOLS.contains(&tool.as_str());
            let seq = tx.query_row("INSERT INTO agent_call(run_id,step_id,seq,iteration,tool,read_only,dispatched_at) VALUES (?1,?2,(SELECT COALESCE(MAX(seq),0)+1 FROM agent_call WHERE run_id=?1 AND step_id=?2),?3,?4,?5,?6) RETURNING seq", params![token.run_id(), step, iteration, tool, read_only, now], |r| r.get(0))?;
            Ok(Ok(seq))
        }).await.ok()?;
        match result {
            Ok(seq) => Some(seq),
            Err(reason) => {
                *self.refusal.lock().ok()? = Some(reason);
                None
            }
        }
    }
}

impl AgentCallObserver for Journal {
    fn may_ask(&self) -> CallRecord<'_> {
        Box::pin(async move {
            let pinned = self.token.stored_generation().ok().and_then(|generation| {
                let now = clock_ms(self.clock.as_ref()).ok()?;
                let run = self.token.run_id().to_owned();
                let owner = self.token.owner().to_owned();
                self.store
                    .pinned_at(
                        run,
                        owner,
                        generation,
                        self.step.clone(),
                        self.iteration,
                        now,
                    )
                    .ok()
            });
            match pinned.unwrap_or(Pinned::Stale) {
                Pinned::Ready => true,
                why => {
                    if let Ok(mut refusal) = self.refusal.lock() {
                        *refusal = Some(why);
                    }
                    false
                }
            }
        })
    }

    fn answer_retries(&self) -> usize {
        if self.result.is_some() { 2 } else { 0 }
    }

    fn answer_fault(&self, answer: &str) -> Option<String> {
        let (declared, max_bytes) = self.result.as_ref()?;
        crate::workers::answer::read(answer, declared, *max_bytes)
            .err()
            .map(|fault| fault.told())
    }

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
