//! The rights approved workflow versions hold beyond their persona's definition (`grant_right`):
//! the MCP and native tools their steps call and the personas allowed to execute them. The owner reads them
//! and takes one back here.
//!
//! A right is identified by (holder, target, right name), not by version, and its current state is
//! that of the latest version that holds it. A withdrawal revokes it on every version at once, so
//! a draining run of an older version is refused too. A version activated later is born revoked
//! ([`withdrawn_at`], read where activation inserts the grants), unless the owner approved a card
//! that named the withdrawn right: then that version holds it, older ones staying revoked.

#![allow(clippy::disallowed_macros)]

use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;

use std::collections::BTreeSet;

use assistant_api::web::{
    AgentStepTools, WithdrawnRight, WorkflowCaller, WorkflowRightItem, WorkflowRightKind,
};
use assistant_core::definitions::{blocks, validator::AGENT_WORKFLOW_TOOL_PREFIX};

use super::effects::tool::{CALL, NATIVE_TARGET, TOOL_TARGET, ToolTarget};
use super::{Store, StoreError};
use crate::source;

/// When the owner withdrew this right, if it is still withdrawn: the revocation of its grant on
/// the latest version that holds it. `target` is the right's public name ([`ToolTarget::name`]
/// for a tool, the persona for execute).
pub(super) fn withdrawn_at(
    tx: &Transaction<'_>,
    workflow: &str,
    kind: WorkflowRightKind,
    target: &str,
) -> rusqlite::Result<Option<i64>> {
    let tool = ToolTarget::named(target);
    let (holder_kind, holder_id, target_kind, target_id, right) = match kind {
        WorkflowRightKind::Tool => {
            let (target_kind, target_id) = tool.right();
            ("workflow", workflow, target_kind, target_id, CALL)
        }
        WorkflowRightKind::Execute => ("persona", target, "workflow", workflow, "execute"),
    };
    Ok(tx
        .query_row(
            "SELECT revoked_at FROM grant_right
             WHERE holder_kind=?1 AND holder_id=?2 AND target_kind=?3 AND target_id=?4
               AND right_name=?5 AND provenance='definition' AND definition_kind='workflow'
               AND definition_id=?6
             ORDER BY definition_version DESC LIMIT 1",
            params![
                holder_kind,
                holder_id,
                target_kind,
                target_id,
                right,
                workflow
            ],
            |row| row.get(0),
        )
        .optional()?
        .flatten())
}

/// The rights `definition` asks for that the owner has withdrawn from `workflow`.
pub(super) fn withdrawn_rights(
    tx: &Transaction<'_>,
    workflow: &str,
    definition: &Value,
) -> rusqlite::Result<Vec<WithdrawnRight>> {
    let tools = ToolTarget::all(definition)
        .into_iter()
        .map(|tool| (WorkflowRightKind::Tool, tool.name()));
    let executes = super::definitions::callable::contract(definition)
        .map(|contract| contract.allow)
        .unwrap_or_default()
        .into_iter()
        .map(|persona| (WorkflowRightKind::Execute, persona));
    let mut withdrawn = Vec::new();
    for (kind, target) in tools.chain(executes) {
        if let Some(withdrawn_at) = withdrawn_at(tx, workflow, kind, &target)? {
            withdrawn.push(WithdrawnRight {
                kind,
                target,
                withdrawn_at,
            });
        }
    }
    Ok(withdrawn)
}

/// Records one owner decision on a right in the engine's journal, in the caller's transaction.
pub(super) fn journal(tx: &Transaction<'_>, entry: &Value) -> rusqlite::Result<()> {
    journal_as(tx, "grant", entry)
}

/// Appends one owner decision to the engine's journal under `entity_type`, with that type's next
/// revision.
pub(super) fn journal_as(
    tx: &Transaction<'_>,
    entity_type: &str,
    entry: &Value,
) -> rusqlite::Result<()> {
    let previous: Option<i64> = tx.query_row(
        "SELECT MAX(revision) FROM change_log WHERE entity_type=?1",
        [entity_type],
        |row| row.get(0),
    )?;
    tx.execute(
        "INSERT INTO change_log(entity_type,revision,projection) VALUES(?1,?2,?3)",
        params![entity_type, previous.unwrap_or(0) + 1, entry.to_string()],
    )?;
    Ok(())
}

/// The states a run never leaves; a run in any other still reads its own version's grants.
const FINISHED: &str = "'succeeded','failed','timed_out','stopped','cancelled'";

/// One right of a workflow as stored, over the versions that matter: the active one and those of
/// runs not finished.
struct Held {
    holder_kind: String,
    holder_id: String,
    target_kind: String,
    target_id: String,
    withdrawn_at: Option<i64>,
    approved_at: Option<i64>,
}

fn held(tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<Vec<Held>> {
    tx.prepare(&format!(
        "SELECT g.holder_kind, g.holder_id, g.target_kind, g.target_id,
            (SELECT h.revoked_at FROM grant_right h
             WHERE h.holder_kind=g.holder_kind AND h.holder_id=g.holder_id
               AND h.target_kind=g.target_kind AND h.target_id=g.target_id
               AND h.right_name=g.right_name AND h.provenance='definition'
               AND h.definition_kind='workflow' AND h.definition_id=?1
             ORDER BY h.definition_version DESC LIMIT 1) AS withdrawn_at,
            MIN((SELECT c.answered_at FROM definition_change d JOIN card c ON c.change_id=d.id
                 WHERE d.target_kind='workflow' AND d.target_id=g.definition_id
                   AND d.proposed_version=g.definition_version AND c.state='approved'))
         FROM grant_right g
         WHERE g.provenance='definition' AND g.definition_kind='workflow' AND g.definition_id=?1
           AND ((g.target_kind IN (?2,?4) AND g.right_name=?3 AND g.holder_kind='workflow')
             OR (g.target_kind='workflow' AND g.right_name='execute' AND g.holder_kind='persona'))
         GROUP BY g.holder_kind, g.holder_id, g.target_kind, g.target_id
         HAVING withdrawn_at IS NOT NULL
            OR SUM(g.definition_version=(SELECT active_version FROM workflow WHERE id=?1)
               OR g.definition_version IN (SELECT definition_version FROM run
                    WHERE workflow_id=?1 AND state NOT IN ({FINISHED}))) > 0
         ORDER BY g.holder_kind DESC, g.holder_id, g.target_id"
    ))?
    .query_map(params![workflow, TOOL_TARGET, CALL, NATIVE_TARGET], |row| {
        Ok(Held {
            holder_kind: row.get(0)?,
            holder_id: row.get(1)?,
            target_kind: row.get(2)?,
            target_id: row.get(3)?,
            withdrawn_at: row.get(4)?,
            approved_at: row.get(5)?,
        })
    })?
    .collect()
}

/// The ids of the steps of `definition`, at any depth, that call `tool`.
fn steps_calling(definition: &Value, tool: &ToolTarget) -> Vec<String> {
    blocks::all(&definition["steps"])
        .into_iter()
        .filter(|step| ToolTarget::of(step).as_ref() == Some(tool))
        .filter_map(|step| step["id"].as_str().map(str::to_owned))
        .collect()
}

/// The active version of `workflow` and those of its runs not finished, with their definitions:
/// everything that may still make a call.
fn versions_in_effect(
    tx: &Transaction<'_>,
    workflow: &str,
) -> rusqlite::Result<Vec<(i64, bool, Value)>> {
    tx.prepare(&format!(
        "SELECT v.version, COALESCE(v.version=w.active_version,0), v.definition
         FROM workflow w JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=w.id
         WHERE w.id=?1 AND (v.version=w.active_version OR v.version IN
           (SELECT definition_version FROM run WHERE workflow_id=?1 AND state NOT IN ({FINISHED})))
         ORDER BY v.version DESC"
    ))?
    .query_map([workflow], |row| {
        let text: String = row.get(2)?;
        Ok((
            row.get(0)?,
            row.get(1)?,
            serde_json::from_str(&text).unwrap_or(Value::Null),
        ))
    })?
    .collect()
}

/// The workflows acting as `persona` that call `callee`, nested or as an agent's tool, and may
/// still run: enabled ones, and retired ones with a run not finished.
fn callers(
    tx: &Transaction<'_>,
    persona: &str,
    callee: &str,
) -> rusqlite::Result<Vec<WorkflowCaller>> {
    let ids = tx
        .prepare(
            "SELECT id FROM workflow w WHERE persona_id=?1 AND id<>?2
               AND (state='enabled' OR (state='disabled' AND EXISTS(SELECT 1 FROM run r
                 WHERE r.workflow_id=w.id AND r.state IN ('queued','running','waiting'))))
             ORDER BY id",
        )?
        .query_map([persona, callee], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let tool = format!("{AGENT_WORKFLOW_TOOL_PREFIX}{callee}");
    let mut callers = Vec::new();
    for workflow in ids {
        let mut call_steps = BTreeSet::new();
        let mut agent_steps = BTreeSet::new();
        for (_, _, definition) in versions_in_effect(tx, &workflow)? {
            for step in blocks::all(&definition["steps"]) {
                let Some(id) = step["id"].as_str() else {
                    continue;
                };
                if step.pointer("/call/workflow").and_then(Value::as_str) == Some(callee) {
                    call_steps.insert(id.to_owned());
                }
                if agent_tools(step).contains(&tool) {
                    agent_steps.insert(id.to_owned());
                }
            }
        }
        if !call_steps.is_empty() || !agent_steps.is_empty() {
            callers.push(WorkflowCaller {
                workflow,
                call_steps: call_steps.into_iter().collect(),
                agent_steps: agent_steps.into_iter().collect(),
            });
        }
    }
    Ok(callers)
}

/// What the active version of a workflow in service reads of the others: the workflows it calls,
/// nested or as an agent's tool, and the events that start it.
pub(crate) struct Reader {
    pub(crate) id: String,
    callees: BTreeSet<String>,
    events: BTreeSet<String>,
}

impl Reader {
    /// Whether a new version of the target changes what this workflow does. A workflow that calls
    /// itself is not another one.
    pub(crate) fn reads(&self, target_kind: &str, target_id: &str) -> bool {
        if target_kind == source::TARGET_KIND {
            self.events
                .contains(&format!("{target_id}@{}", source::EVENT_KIND_VERSION))
        } else {
            self.id != target_id && self.callees.contains(target_id)
        }
    }
}

impl Store {
    /// Every workflow not retired with what its active version reads, ordered by id. A
    /// workflow that never had an active version reads nothing. One whose version is missing or
    /// damaged fails the whole list: without it nobody can say « none ».
    pub(crate) fn readers(&self) -> Result<Vec<Reader>, StoreError> {
        self.read(|tx| {
            tx.prepare(
                "SELECT w.id,v.definition,v.content_hash FROM workflow w
                 LEFT JOIN definition_version v
                   ON v.target_kind='workflow' AND v.target_id=w.id AND v.version=w.active_version
                 WHERE w.state<>'disabled' AND w.active_version IS NOT NULL ORDER BY w.id",
            )?
            .query_map([], |row| {
                let (text, hash): (Option<String>, Option<String>) = (row.get(1)?, row.get(2)?);
                let definition = text
                    .zip(hash)
                    .and_then(|(text, hash)| super::definitions::intact(&text, &hash))
                    .ok_or_else(|| {
                        super::views::invalid(1, "an active version is missing or damaged")
                    })?;
                Ok(Reader {
                    id: row.get(0)?,
                    callees: callees(&definition),
                    events: definition["subscribe"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|subscription| subscription["event"].as_str())
                        .map(str::to_owned)
                        .collect(),
                })
            })?
            .collect()
        })
    }
}

/// The workflows the steps of `definition` call, nested or as an agent's tool.
pub(super) fn callees(definition: &Value) -> BTreeSet<String> {
    blocks::all(&definition["steps"])
        .into_iter()
        .flat_map(|step| {
            let nested = step.pointer("/call/workflow").and_then(Value::as_str);
            let listed = agent_tools(step).into_iter().filter_map(|tool| {
                tool.strip_prefix(AGENT_WORKFLOW_TOOL_PREFIX)
                    .map(str::to_owned)
            });
            nested.map(str::to_owned).into_iter().chain(listed)
        })
        .collect()
}

/// The tools an agent step lists; none for another step.
fn agent_tools(step: &Value) -> Vec<String> {
    step.pointer("/agent/tools")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|tool| tool.as_str().map(str::to_owned))
        .collect()
}

/// When the owner approved `version` of `workflow`.
fn approved_at(
    tx: &Transaction<'_>,
    workflow: &str,
    version: i64,
) -> rusqlite::Result<Option<i64>> {
    tx.query_row(
        "SELECT MIN(c.answered_at) FROM definition_change d JOIN card c ON c.change_id=d.id
         WHERE d.target_kind='workflow' AND d.target_id=?1 AND d.proposed_version=?2
           AND c.state='approved'",
        params![workflow, version],
        |row| row.get(0),
    )
}

/// The step `run` failed at because the right it needed had been withdrawn when it ended: its
/// version's tool grant, or its persona's execute grant on the workflow a nested step calls.
fn refused_right(tx: &Transaction<'_>, run: &str) -> rusqlite::Result<Option<String>> {
    let row: Option<(String, Option<String>, String, String, String)> = tx
        .query_row(
            "SELECT r.workflow_id, w.persona_id, r.next_node, r.failure_cause, v.definition
             FROM run r JOIN workflow w ON w.id=r.workflow_id
             JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=r.workflow_id
               AND v.version=r.definition_version
             WHERE r.id=?1 AND r.state='failed' AND r.next_node IS NOT NULL
               AND r.failure_cause IN ('revoked','unauthorized')",
            [run],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .optional()?;
    let Some((workflow, persona, node, cause, text)) = row else {
        return Ok(None);
    };
    let definition: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let steps = blocks::all(&definition["steps"]);
    let Some(step) = steps.iter().find(|step| step["id"] == node.as_str()) else {
        return Ok(None);
    };
    let tool = ToolTarget::of(step);
    let callee = step.pointer("/call/workflow").and_then(Value::as_str);
    let withdrawn: bool = match (tool, callee, persona) {
        (Some(tool), ..) if cause == "revoked" => tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM grant_right g JOIN run r ON r.id=?1
             WHERE g.holder_kind='workflow' AND g.holder_id=?2 AND g.target_kind=?3
               AND g.target_id=?4 AND g.definition_version=r.definition_version
               AND g.revoked_at<=r.finished_at)",
            params![run, workflow, tool.right().0, tool.right().1],
            |row| row.get(0),
        )?,
        (None, Some(callee), Some(persona)) if cause == "unauthorized" => tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM grant_right g JOIN run r ON r.id=?1
             WHERE g.holder_kind='persona' AND g.holder_id=?2 AND g.target_kind='workflow'
               AND g.target_id=?3 AND g.right_name='execute' AND g.revoked_at<=r.finished_at)",
            params![run, persona, callee],
            |row| row.get(0),
        )?,
        _ => false,
    };
    Ok(withdrawn.then_some(node))
}

impl Store {
    /// The step of `run` refused for a withdrawn right, if it ended that way.
    pub(crate) fn run_withdrawn_right(&self, run: String) -> Result<Option<String>, StoreError> {
        self.read(move |tx| refused_right(tx, &run))
    }

    /// The tools of every agent step that may still run, by workflow, newest version first.
    pub(crate) fn agent_step_tools(&self) -> Result<Vec<AgentStepTools>, StoreError> {
        self.read(|tx| {
            let workflows = tx
                .prepare("SELECT id, state, persona_id FROM workflow ORDER BY id")?
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut items = Vec::new();
            for (workflow, state, persona) in workflows {
                for (version, active, definition) in versions_in_effect(tx, &workflow)? {
                    for step in blocks::all(&definition["steps"]) {
                        let tools = agent_tools(step);
                        let Some(id) = step["id"].as_str().filter(|_| !tools.is_empty()) else {
                            continue;
                        };
                        items.push(AgentStepTools {
                            workflow: workflow.clone(),
                            persona: persona.clone(),
                            state: state.clone(),
                            version: u64::try_from(version).unwrap_or_default(),
                            active,
                            approved_at: approved_at(tx, &workflow, version)?,
                            step: id.to_owned(),
                            tools,
                        });
                    }
                }
            }
            Ok(items)
        })
    }

    /// Every right of every workflow with an active version, held or withdrawn, by workflow.
    pub(crate) fn workflow_rights(&self) -> Result<Vec<WorkflowRightItem>, StoreError> {
        self.read(|tx| {
            let workflows = tx
                .prepare(&format!(
                    "SELECT w.id, w.state, w.active_version, v.definition, w.persona_id,
                        (SELECT COUNT(*) FROM run r WHERE r.workflow_id=w.id
                           AND r.state NOT IN ({FINISHED}))
                     FROM workflow w JOIN definition_version v ON v.target_kind='workflow'
                       AND v.target_id=w.id AND v.version=w.active_version
                     ORDER BY w.id"
                ))?
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, i64>(5)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut items = Vec::new();
            for (workflow, state, version, text, persona, unfinished) in workflows {
                let definition: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                let pinned = definition
                    .pointer("/callable/pin")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                for right in held(tx, &workflow)? {
                    let called = (right.holder_kind == "workflow")
                        .then(|| ToolTarget::stored(&right.target_kind, right.target_id));
                    let tool = called.is_some();
                    let target = called.as_ref().map_or(right.holder_id, ToolTarget::name);
                    let callers = if tool {
                        Vec::new()
                    } else {
                        callers(tx, &target, &workflow)?
                    };
                    items.push(WorkflowRightItem {
                        workflow: workflow.clone(),
                        persona: persona.clone(),
                        state: state.clone(),
                        version: u64::try_from(version).unwrap_or_default(),
                        kind: if tool {
                            WorkflowRightKind::Tool
                        } else {
                            WorkflowRightKind::Execute
                        },
                        steps: called
                            .map(|tool| steps_calling(&definition, &tool))
                            .unwrap_or_default(),
                        pinned: !tool && pinned.iter().any(|p| p.as_str() == Some(&target)),
                        target,
                        approved_at: right.approved_at,
                        unfinished_runs: u64::try_from(unfinished).unwrap_or_default(),
                        withdrawn_at: right.withdrawn_at,
                        callers,
                    });
                }
            }
            Ok(items)
        })
    }

    /// The rights `definition` asks for that the owner has withdrawn from `workflow`, now.
    pub(crate) fn withdrawn_workflow_rights(
        &self,
        workflow: String,
        definition: Value,
    ) -> Result<Vec<WithdrawnRight>, StoreError> {
        self.read(move |tx| withdrawn_rights(tx, &workflow, &definition))
    }

    /// Revokes one right of `workflow` on every version and journals the owner's decision in the
    /// same transaction; false when the workflow holds no such right.
    pub(crate) async fn withdraw_workflow_right(
        &self,
        workflow: String,
        kind: WorkflowRightKind,
        target: String,
        now_ms: i64,
    ) -> Result<bool, StoreError> {
        self.write(move |tx| {
            let tool = ToolTarget::named(&target);
            // (holder_kind, holder_id, target_kind, target_id, right_name)
            let right = match kind {
                WorkflowRightKind::Tool => {
                    let (target_kind, target_id) = tool.right();
                    ["workflow", &workflow, target_kind, target_id, CALL]
                }
                WorkflowRightKind::Execute => {
                    ["persona", &target, "workflow", &workflow, "execute"]
                }
            };
            let revoked = tx.execute(
                "UPDATE grant_right SET revoked_at=?6
                 WHERE holder_kind=?1 AND holder_id=?2 AND target_kind=?3 AND target_id=?4
                   AND right_name=?5 AND provenance='definition' AND definition_kind='workflow'
                   AND definition_id=?7 AND revoked_at IS NULL",
                params![
                    right[0], right[1], right[2], right[3], right[4], now_ms, workflow
                ],
            )?;
            if revoked == 0 {
                return Ok(false);
            }
            journal(
                tx,
                &serde_json::json!({
                    "action": "withdrawn", "actor": "owner", "at": now_ms,
                    "workflow": workflow, "kind": kind, "target": target,
                }),
            )?;
            Ok(true)
        })
        .await
    }
}
