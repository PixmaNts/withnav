//! The journal of the calls a workflow step sends outside, so an action is never done twice.
//!
//! [`Store::begin_tool_effect`] notes a call as `dispatching` before it leaves and is the only
//! source of the permit to send it. [`Store::settle_tool`] records what came back, once, with the
//! step's result. A run cut between the two keeps that row, and `Store::reclaim_expired` reads it:
//! a call harmless to repeat goes back to `intent`, for the first commit to take again; any other
//! is recorded as `unknown`, its run stopped with an incident, and is never sent again. A read that
//! gets no answer goes back to `intent` too. `attempt` counts the times a call left again, before a
//! stop as after it; [`EffectClass::may_leave_again`] says when that is enough.
#![allow(clippy::disallowed_macros)]

use super::kanban::Incident;
use std::sync::Arc;

use bosco_core::definitions::rights;
use bosco_core::definitions::workflow::{Step, StepKind, Tool, Workflow};
use bosco_core::execution::{Cut, EffectClass};
use rusqlite::{OptionalExtension, Transaction, params};

use super::{Store, claim::map_store_error};
use crate::guard::Dispatching;
use crate::ids::sql_tool_effect;
use crate::{
    Permit,
    ports::clock::Clock,
    run::{ClaimToken, RunError, clock_ms},
};

/// A call's class as `effect.effect_class` stores it: recovery decides by it whether the call may
/// be made again.
pub(super) fn class_name(class: EffectClass) -> &'static str {
    match class {
        EffectClass::Read => "read",
        EffectClass::Idempotent => "idempotent",
        EffectClass::NonIdempotent => "non_idempotent",
    }
}

/// The right a workflow version holds on an MCP tool it calls (`grant_right`).
pub(crate) const TOOL_TARGET: &str = "mcp_tool";
/// The right a workflow version holds on a native tool it calls.
pub(crate) const NATIVE_TARGET: &str = "native_tool";
pub(crate) const CALL: &str = "call";
/// What starts the record of a call refused for want of a written `fetch` rule; its pattern
/// follows.
pub(crate) const NEEDS_RULE: &str = "needs the written rule: fetch ";
/// What is recorded of a read that got no answer.
pub(crate) const NO_ANSWER: &str = "no answer came to this read";
/// What is recorded of an answered call whose step kept only the beginning of the text.
pub(crate) const TEXT_TRUNCATED: &str = "answered, text truncated";
/// The outcome of an app's call that got no answer in time. Stored since 0.16.1: keep the words.
pub(crate) const APP_NO_ANSWER: &str = "the app gave no answer in time";

/// The tool a step calls, as its right names it: an MCP tool as `<server>/<tool>`, or a read-only
/// native tool by its name.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ToolTarget {
    Mcp(String),
    Native(String),
}

impl ToolTarget {
    /// The `target_kind` and `target_id` of the right to call it.
    pub(crate) fn right(&self) -> (&'static str, &str) {
        match self {
            Self::Mcp(tool) => (TOOL_TARGET, tool),
            Self::Native(name) => (NATIVE_TARGET, name),
        }
    }

    /// The one name of this right outside the store, on a question and on the rights screen:
    /// `<server>/<tool>`, or `native:<tool>`. A server id holds no `:`, so neither form can be
    /// read as the other.
    pub(crate) fn name(&self) -> String {
        match self {
            Self::Mcp(tool) => tool.clone(),
            Self::Native(name) => format!("{}{name}", rights::NATIVE_RIGHT),
        }
    }

    /// The tool [`Self::name`] gives this name.
    pub(crate) fn named(name: &str) -> Self {
        match name.strip_prefix(rights::NATIVE_RIGHT) {
            Some(native) => Self::Native(native.to_owned()),
            None => Self::Mcp(name.to_owned()),
        }
    }

    /// The tool a stored right names.
    pub(crate) fn stored(target_kind: &str, target_id: String) -> Self {
        if target_kind == NATIVE_TARGET {
            Self::Native(target_id)
        } else {
            Self::Mcp(target_id)
        }
    }

    /// The tool `step` calls, if it is a `tool` step.
    pub(crate) fn of(step: &Step) -> Option<Self> {
        match &step.kind {
            StepKind::Tool(tool) => Some(Self::called(tool)),
            _ => None,
        }
    }

    /// The tool the `tool` object of a step names.
    pub(crate) fn called(tool: &Tool) -> Self {
        if tool.server == rights::NATIVE_SERVER {
            Self::Native(tool.name.clone())
        } else {
            Self::Mcp(format!("{}/{}", tool.server, tool.name))
        }
    }

    /// Every tool `workflow`'s steps call.
    pub(crate) fn all(workflow: &Workflow) -> Vec<Self> {
        let mcp = rights::tools(workflow)
            .into_iter()
            .map(|(server, name)| Self::Mcp(format!("{server}/{name}")));
        let native = rights::native_tools(workflow).into_iter().map(Self::Native);
        mcp.chain(native).collect()
    }
}

/// One tool call about to be sent: the claimed run, the step and its iteration, and the tool.
pub(crate) struct ToolDispatch {
    pub(crate) token: ClaimToken,
    pub(crate) effect_id: String,
    pub(crate) node_id: String,
    pub(crate) iteration: i64,
    pub(crate) tool: ToolTarget,
    pub(crate) class: EffectClass,
}

/// A call noted as leaving.
pub(crate) struct Departure {
    pub(crate) permit: Permit,
    /// The times it has left, this one included.
    pub(crate) sent: u32,
}

/// Why the first commit records no call.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DispatchRefusal {
    /// The owner asked for the run to be cancelled.
    Cancelled,
    /// The workflow may no longer make it: disabled, another active version, or no unrevoked
    /// right for this tool at the run's version. Why, in words.
    Withdrawn(&'static str),
    /// The workflow's persona is paused: the call is not refused for good, the run waits for
    /// the resume.
    PersonaPaused,
    /// This step's call was already attempted: it is never sent twice.
    Attempted,
    /// No answer came to it before, and it may not leave again: it left as many times as it may, or
    /// its tool no longer says that it only reads.
    Unanswered,
}

/// What a sent call came to, for the second commit.
pub(crate) enum ToolSettlement {
    /// A usable answer: the step's result and where the run goes next.
    Sent {
        result: String,
        next_node: String,
        next_iteration: i64,
        elapsed: std::time::Duration,
        /// What is recorded of the answer, without its content.
        outcome: &'static str,
    },
    /// The server answered, but not with a result the step can use.
    Unusable(String),
    /// The server definitely did not perform the call (an `isError` answer, a JSON-RPC error).
    Failed(String),
    /// The host sent nothing.
    Refused(String),
    /// No answer came to a call that may leave again: it is noted as still to be made.
    AskAgain,
    /// The call may have been performed: the run stops and an incident is opened.
    Unknown { reason: String, bosco: String },
}

impl Store {
    /// The tool calls begun whose result is not recorded, of the runs that can still go on: each
    /// may be made again.
    pub(crate) fn unsettled_tool_calls(&self) -> Result<Vec<String>, super::StoreError> {
        self.read(|tx| {
            tx.prepare(concat!(
                "SELECT e.id FROM effect e JOIN run r ON r.id=e.run_id
                 WHERE e.state IN ('intent','dispatching') AND ",
                sql_tool_effect!("e.id"),
                "
                   AND r.state IN ('queued','running','waiting') AND r.cancel_requested=0"
            ))?
            .query_map([], |row| row.get(0))?
            .collect()
        })
    }

    /// The first commit: the call is noted only under the run's live claim at that step, with no
    /// cancellation asked for, while its workflow is enabled at the run's pinned version, its
    /// persona not paused and that version holding an unrevoked right to call exactly this tool.
    /// A refusal writes nothing, but for a call left unanswered, which it settles.
    pub(crate) async fn begin_tool_effect(
        &self,
        dispatch: ToolDispatch,
        clock: Arc<dyn Clock>,
    ) -> Result<Result<Departure, DispatchRefusal>, RunError> {
        let generation = dispatch.token.generation();
        self.write(move |tx| {
            let now = match clock_ms(clock.as_ref()) {
                Ok(now) => now,
                Err(error) => return Ok(Err(error)),
            };
            let run = dispatch.token.run_id();
            let fenced: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM run WHERE id=?1 AND state='running' AND claim_owner=?2 AND claim_generation=?3 AND claim_expiry>?4 AND next_node=?5 AND iteration=?6)",
                params![run, dispatch.token.owner(), generation, now, dispatch.node_id, dispatch.iteration],
                |r| r.get(0),
            )?;
            if !fenced {
                return Ok(Err(RunError::StaleClaim));
            }
            // Read in the transaction that records the call, so a cancellation or a pause
            // committed after the driver's last look still stops it before anything is sent.
            let (cancelled, paused): (bool, bool) = tx.query_row(
                "SELECT r.cancel_requested=1, EXISTS(SELECT 1 FROM workflow w JOIN persona p
                   ON p.id=w.persona_id WHERE w.id=r.workflow_id AND p.state='paused')
                 FROM run r WHERE r.id=?1",
                [run],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            if cancelled {
                return Ok(Ok(Err(DispatchRefusal::Cancelled)));
            }
            let pinned: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM run r JOIN workflow w ON w.id=r.workflow_id
                   WHERE r.id=?1 AND w.state<>'invalid'
                   AND EXISTS(SELECT 1 FROM definition_version v WHERE v.target_kind='workflow'
                     AND v.target_id=w.id AND v.version=r.definition_version))",
                [run],
                |r| r.get(0),
            )?;
            if !pinned {
                return Ok(Ok(Err(DispatchRefusal::Withdrawn(
                    "the workflow is no longer enabled at this run's version",
                ))));
            }
            let (target_kind, target) = dispatch.tool.right();
            let class = class_name(dispatch.class);
            let granted: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM run r JOIN grant_right g
                   ON g.holder_kind='workflow' AND g.holder_id=r.workflow_id
                  AND g.definition_kind='workflow' AND g.definition_id=r.workflow_id
                  AND g.definition_version=r.definition_version
                 WHERE r.id=?1 AND g.target_kind=?2
                   AND g.target_id=?3 AND g.right_name=?4 AND g.revoked_at IS NULL)",
                params![run, target_kind, target, CALL],
                |r| r.get(0),
            )?;
            if !granted {
                return Ok(Ok(Err(DispatchRefusal::Withdrawn(
                    "the approved version holds no right to call this tool",
                ))));
            }
            if paused {
                return Ok(Ok(Err(DispatchRefusal::PersonaPaused)));
            }
            // Noted before and left without an answer: an `intent` was a read, or a write its app
            // keeps once, when it left. It leaves again only if it still is one now: its server
            // may have been updated meanwhile.
            let left: Option<u32> = tx
                .query_row(
                    "SELECT attempt+1 FROM effect
                     WHERE id=?1 AND run_id=?2 AND node_id=?3 AND iteration=?4 AND state='intent'",
                    params![dispatch.effect_id, run, dispatch.node_id, dispatch.iteration],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(sent) = left {
                if !dispatch.class.may_leave_again(Cut::Stop, sent) {
                    tx.execute(
                        "UPDATE effect SET state='failed',outcome=?2 WHERE id=?1",
                        params![dispatch.effect_id, NO_ANSWER],
                    )?;
                    return Ok(Ok(Err(DispatchRefusal::Unanswered)));
                }
                tx.execute(
                    "UPDATE effect SET state='dispatching',attempt=?2 WHERE id=?1",
                    params![dispatch.effect_id, sent],
                )?;
                return Ok(Ok(Ok((dispatch.effect_id, sent + 1))));
            }
            // One call per step and iteration, ever: any other recorded attempt is never sent again.
            let attempted: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM effect WHERE run_id=?1 AND ((node_id=?2 AND iteration=?3) OR state='dispatching'))",
                params![run, dispatch.node_id, dispatch.iteration],
                |r| r.get(0),
            )?;
            if attempted {
                return Ok(Ok(Err(DispatchRefusal::Attempted)));
            }
            tx.execute(
                "INSERT INTO effect(id,run_id,node_id,iteration,attempt,effect_class,state)
                 VALUES (?1,?2,?3,?4,0,?5,'dispatching')",
                params![dispatch.effect_id, run, dispatch.node_id, dispatch.iteration, class],
            )?;
            Ok(Ok(Ok((dispatch.effect_id, 1))))
        })
        .await
        .map_err(map_store_error)?
        .map(|committed| {
            committed.map(|(key, sent)| Departure {
                permit: Permit::issue(Dispatching::committed(key)),
                sent,
            })
        })
    }

    /// The second commit, under the same claim; once only, as the effect gets its last state.
    pub(crate) async fn settle_tool(
        &self,
        token: ClaimToken,
        effect_id: String,
        settlement: ToolSettlement,
        clock: Arc<dyn Clock>,
    ) -> Result<(), RunError> {
        let generation = token.generation();
        self.write(move |tx| {
            let now = match clock_ms(clock.as_ref()) {
                Ok(now) => now,
                Err(error) => return Ok(Err(error)),
            };
            let run = token.run_id();
            let row: Option<(String, i64, i64)> = tx
                .query_row(
                    "SELECT e.node_id,e.iteration,r.remaining_allowance_ms FROM effect e JOIN run r ON r.id=e.run_id
                     WHERE e.id=?1 AND e.run_id=?2 AND e.state IN ('intent','dispatching') AND r.state='running'
                       AND r.claim_owner=?3 AND r.claim_generation=?4 AND r.claim_expiry>?5
                       AND r.next_node=e.node_id AND r.iteration=e.iteration",
                    params![effect_id, run, token.owner(), generation, now],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let Some((node, iteration, remaining)) = row else {
                return Ok(Err(RunError::StaleClaim));
            };
            match settlement {
                ToolSettlement::Sent {
                    result,
                    next_node,
                    next_iteration,
                    elapsed,
                    outcome,
                } => {
                    let elapsed_ms = i64::try_from(elapsed.as_nanos().div_ceil(1_000_000))
                        .unwrap_or(i64::MAX);
                    tx.execute(
                        "UPDATE effect SET state='sent',outcome=?1 WHERE id=?2",
                        params![outcome, effect_id],
                    )?;
                    tx.execute(
                        "UPDATE run SET next_node=?1,iteration=?2,remaining_allowance_ms=?3 WHERE id=?4",
                        params![next_node, next_iteration, remaining.saturating_sub(elapsed_ms).max(0), run],
                    )?;
                    tx.execute(
                        "INSERT INTO node_result(run_id,node_id,iteration,result,duration_ms) VALUES (?1,?2,?3,?4,?5)",
                        params![run, node, iteration, result, elapsed_ms],
                    )?;
                }
                ToolSettlement::Unusable(outcome) => {
                    tx.execute(
                        "UPDATE effect SET state='sent',outcome=?1 WHERE id=?2",
                        params![outcome, effect_id],
                    )?;
                }
                ToolSettlement::Failed(outcome) => {
                    tx.execute(
                        "UPDATE effect SET state='failed',outcome=?1 WHERE id=?2",
                        params![outcome, effect_id],
                    )?;
                }
                ToolSettlement::Refused(outcome) => {
                    tx.execute(
                        "UPDATE effect SET state='refused',outcome=?1 WHERE id=?2",
                        params![outcome, effect_id],
                    )?;
                }
                ToolSettlement::AskAgain => {
                    tx.execute("UPDATE effect SET state='intent' WHERE id=?1", [&effect_id])?;
                }
                ToolSettlement::Unknown {
                    reason,
                    bosco,
                } => {
                    record_unknown(tx, run, &effect_id, &bosco, &reason)?;
                }
            }
            Ok(Ok(()))
        })
        .await
        .map_err(map_store_error)?
    }
}

/// Records a call being sent as of unknown outcome, with its incident.
pub(super) fn mark_unknown(
    tx: &Transaction<'_>,
    run_id: &str,
    effect_id: &str,
    bosco: &str,
    reason: &str,
) -> rusqlite::Result<()> {
    let incident = insert_unknown_incident(tx, run_id, effect_id, bosco, reason)?;
    if tx.execute("UPDATE effect SET state='unknown',incident_task_id=?1 WHERE id=?2 AND run_id=?3 AND state='dispatching'", params![incident,effect_id,run_id])? != 1 { return Err(rusqlite::Error::QueryReturnedNoRows); }
    Ok(())
}

/// Must share the caller's transaction with stopping the run and changing the effect.
pub(super) fn record_unknown(
    tx: &Transaction<'_>,
    run_id: &str,
    effect_id: &str,
    bosco: &str,
    reason: &str,
) -> rusqlite::Result<()> {
    mark_unknown(tx, run_id, effect_id, bosco, reason)?;
    if tx.execute("UPDATE run SET state='stopped',claim_owner=NULL,claim_expiry=NULL WHERE id=?1 AND state='running'", [run_id])? != 1 { return Err(rusqlite::Error::QueryReturnedNoRows); }
    Ok(())
}

pub(super) fn insert_unknown_incident(
    tx: &Transaction<'_>,
    run_id: &str,
    effect_id: &str,
    bosco: &str,
    reason: &str,
) -> rusqlite::Result<String> {
    let incident = crate::ids::effect_recovery(effect_id);
    super::kanban::insert_incident(
        tx,
        Incident {
            id: &incident,
            creator: "effect_recovery",
            persona: Some(bosco),
            category: "effect_recovery",
            title: "Effect outcome unknown",
            description: reason,
            evidence: &[format!("run={run_id} effect={effect_id}")],
            interrupted: None,
        },
    )?;
    Ok(incident)
}

#[cfg(test)]
mod tests {
    use super::Store;

    // Given a tool call left unrecorded by runs in each state
    // Then only the calls of runs that can still go on are held as unsettled
    #[tokio::test]
    async fn a_call_is_unsettled_only_while_its_run_can_resume() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("engine.db");
        let store = Store::open(&path).unwrap();
        let writer = rusqlite::Connection::open(&path).unwrap();
        writer
        .execute_batch(
            "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition) VALUES ('workflow','wf',1,'fixture','{}');
             INSERT INTO workflow(id,mode,state,active_version) VALUES ('wf','parallel','enabled',1);",
        )
        .unwrap();
        for (at, state) in [
            "queued",
            "running",
            "waiting",
            "cancelled",
            "failed",
            "timed_out",
            "stopped",
        ]
        .iter()
        .enumerate()
        {
            writer
            .execute(
                "INSERT INTO run(id,workflow_id,definition_version,state,admission_sequence,remaining_allowance_ms) VALUES (?1,'wf',1,?1,?2,50)",
                rusqlite::params![state, i64::try_from(at).unwrap() + 1],
            )
            .unwrap();
            writer
            .execute(
                "INSERT INTO effect(id,run_id,node_id,iteration,attempt,effect_class,state) VALUES ('tool:'||?1,?1,'first',0,0,'idempotent','dispatching')",
                [state],
            )
            .unwrap();
        }
        let mut unsettled = store.unsettled_tool_calls().unwrap();
        unsettled.sort();
        assert_eq!(unsettled, ["tool:queued", "tool:running", "tool:waiting"]);
        store
            .write(|tx| crate::store::retire::end_invalidated(tx, "wf", 1))
            .await
            .unwrap();
        assert!(store.unsettled_tool_calls().unwrap().is_empty());
    }
}
