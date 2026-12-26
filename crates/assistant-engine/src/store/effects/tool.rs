//! The two commits of one tool call by a workflow step.
//!
//! The first records the call as `dispatching`, non-idempotent for an MCP tool and a read for a
//! read-only native one, only under the run's live
//! claim at that step, with no cancellation asked for, while its workflow is enabled at the
//! run's pinned version with its persona not paused and that version holds an unrevoked right
//! to call exactly this tool; it is the only place a permit for the call is issued. The second
//! records what the call came to, once: a usable answer
//! commits the effect as sent with the step's result and the run's next position together;
//! an answer that cannot be used, a definite failure or a refusal is recorded on the effect
//! and the run stays at the step; an unknown outcome stops the run with an incident and the
//! call is never sent again. A read interrupted by a crash is the one call made again: recovery
//! leaves it as `intent`, and the first commit takes that same record back.

use crate::ids::sql_tool_effect;
use std::sync::Arc;

use assistant_core::definitions::rights;
use assistant_core::execution::EffectClass;
use rusqlite::{OptionalExtension, params};

use super::super::{Store, claim::map_store_error};
use super::class_name;
use crate::guard::Dispatching;
use crate::{
    Permit,
    ports::clock::Clock,
    run::{ClaimToken, RunError, clock_ms},
};

/// The right a workflow version holds on an MCP tool it calls (`grant_right`).
pub(crate) const TOOL_TARGET: &str = "mcp_tool";
/// The right a workflow version holds on a native tool it calls.
pub(crate) const NATIVE_TARGET: &str = "native_tool";
pub(crate) const CALL: &str = "call";
/// What starts the record of a call refused for want of a written `fetch` rule; its pattern
/// follows.
pub(crate) const NEEDS_RULE: &str = "needs the written rule: fetch ";
/// What is recorded of an answered call whose step kept only the beginning of the text.
pub(crate) const TEXT_TRUNCATED: &str = "answered, text truncated";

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

    /// The one name of this right outside the store, on a card and on the rights screen:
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
    pub(crate) fn of(step: &serde_json::Value) -> Option<Self> {
        let tool = step.get("tool")?;
        match tool.get("native") {
            Some(native) => Some(Self::Native(native.as_str()?.to_owned())),
            None => Some(Self::Mcp(format!(
                "{}/{}",
                tool["server"].as_str()?,
                tool["name"].as_str()?
            ))),
        }
    }

    /// Every tool `definition`'s steps call.
    pub(crate) fn all(definition: &serde_json::Value) -> Vec<Self> {
        let mcp = rights::tools(definition)
            .into_iter()
            .map(|(server, name)| Self::Mcp(format!("{server}/{name}")));
        let native = rights::native_tools(definition)
            .into_iter()
            .map(Self::Native);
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
    /// Read and idempotent calls are made again after a crash; a non-idempotent one never.
    pub(crate) class: EffectClass,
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
    /// The call may have been performed: the run stops and an incident is opened.
    Unknown { reason: String, coordinator: String },
}

impl Store {
    /// The tool calls begun whose result is not recorded, of the runs that can still go on: each
    /// may be made again.
    pub(crate) fn unsettled_tool_calls(&self) -> Result<Vec<String>, super::super::StoreError> {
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

    /// The first commit; `Ok(Err(refusal))` when the workflow may not make this call, with
    /// nothing written.
    pub(crate) async fn begin_tool_effect(
        &self,
        dispatch: ToolDispatch,
        clock: Arc<dyn Clock>,
    ) -> Result<Result<Permit, DispatchRefusal>, RunError> {
        let generation = dispatch.token.stored_generation()?;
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
                 WHERE r.id=?1 AND g.provenance='definition' AND g.target_kind=?2
                   AND g.target_id=?3 AND g.right_name=?4 AND g.revoked_at IS NULL
                   AND (g.expires_at IS NULL OR g.expires_at>?5))",
                params![run, target_kind, target, CALL, now],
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
            // A call that may be made again, whose run died before its answer was recorded: recovery
            // made it an intent. A read changes nothing; an extension's write is kept once under
            // this effect's name, in the transaction of what it wrote.
            let repeated = dispatch.class != EffectClass::NonIdempotent
                && tx.execute(
                    "UPDATE effect SET state='dispatching',attempt=attempt+1
                     WHERE id=?1 AND run_id=?2 AND node_id=?3 AND iteration=?4
                       AND effect_class=?5 AND state='intent'",
                    params![dispatch.effect_id, run, dispatch.node_id, dispatch.iteration, class],
                )? == 1;
            if repeated {
                return Ok(Ok(Ok(dispatch.effect_id)));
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
            Ok(Ok(Ok(dispatch.effect_id)))
        })
        .await
        .map_err(map_store_error)?
        .map(|committed| committed.map(|key| Permit::issue(Dispatching::committed(key))))
    }

    /// The second commit, under the same claim; once only, as the effect leaves `dispatching`.
    pub(crate) async fn settle_tool(
        &self,
        token: ClaimToken,
        effect_id: String,
        settlement: ToolSettlement,
        clock: Arc<dyn Clock>,
    ) -> Result<(), RunError> {
        let generation = token.stored_generation()?;
        self.write(move |tx| {
            let now = match clock_ms(clock.as_ref()) {
                Ok(now) => now,
                Err(error) => return Ok(Err(error)),
            };
            let run = token.run_id();
            let row: Option<(String, i64, i64)> = tx
                .query_row(
                    "SELECT e.node_id,e.iteration,r.remaining_allowance_ms FROM effect e JOIN run r ON r.id=e.run_id
                     WHERE e.id=?1 AND e.run_id=?2 AND e.state='dispatching' AND r.state='running'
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
                ToolSettlement::Unknown {
                    reason,
                    coordinator,
                } => {
                    super::record_unknown(tx, run, &effect_id, &coordinator, &reason)?;
                }
            }
            Ok(Ok(()))
        })
        .await
        .map_err(map_store_error)?
    }
}
