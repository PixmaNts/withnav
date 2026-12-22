//! The rights approved workflow versions hold beyond their persona's definition (`grant_right`):
//! the MCP tools their steps call and the personas allowed to execute them. The owner reads them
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

use assistant_api::web::{WithdrawnRight, WorkflowRightItem, WorkflowRightKind};

use super::effects::tool::{CALL, TOOL_TARGET};
use super::{Store, StoreError};

/// When the owner withdrew this right, if it is still withdrawn: the revocation of its grant on
/// the latest version that holds it.
pub(super) fn withdrawn_at(
    tx: &Transaction<'_>,
    workflow: &str,
    kind: WorkflowRightKind,
    target: &str,
) -> rusqlite::Result<Option<i64>> {
    let (holder_kind, holder_id, target_kind, target_id, right) = match kind {
        WorkflowRightKind::Tool => ("workflow", workflow, TOOL_TARGET, target, CALL),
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
    let tools = assistant_core::definitions::rights::tools(definition)
        .into_iter()
        .map(|(server, name)| (WorkflowRightKind::Tool, format!("{server}/{name}")));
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
    let previous: Option<i64> = tx.query_row(
        "SELECT MAX(revision) FROM change_log WHERE entity_type='grant'",
        [],
        |row| row.get(0),
    )?;
    tx.execute(
        "INSERT INTO change_log(entity_type,revision,projection) VALUES('grant',?1,?2)",
        params![previous.unwrap_or(0) + 1, entry.to_string()],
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
           AND ((g.target_kind=?2 AND g.right_name=?3 AND g.holder_kind='workflow')
             OR (g.target_kind='workflow' AND g.right_name='execute' AND g.holder_kind='persona'))
         GROUP BY g.holder_kind, g.holder_id, g.target_kind, g.target_id
         HAVING withdrawn_at IS NOT NULL
            OR SUM(g.definition_version=(SELECT active_version FROM workflow WHERE id=?1)
               OR g.definition_version IN (SELECT definition_version FROM run
                    WHERE workflow_id=?1 AND state NOT IN ({FINISHED}))) > 0
         ORDER BY g.holder_kind DESC, g.holder_id, g.target_id"
    ))?
    .query_map(params![workflow, TOOL_TARGET, CALL], |row| {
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

/// The ids of the steps of `definition`, at any depth, that call the tool `<server>/<name>`.
fn steps_calling(definition: &Value, target: &str) -> Vec<String> {
    assistant_core::definitions::blocks::all(&definition["steps"])
        .into_iter()
        .filter(|step| {
            step.pointer("/tool/server")
                .and_then(Value::as_str)
                .zip(step.pointer("/tool/name").and_then(Value::as_str))
                .is_some_and(|(server, name)| format!("{server}/{name}") == target)
        })
        .filter_map(|step| step["id"].as_str().map(str::to_owned))
        .collect()
}

impl Store {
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
                    let tool = right.holder_kind == "workflow";
                    let target = if tool {
                        right.target_id
                    } else {
                        right.holder_id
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
                        steps: if tool {
                            steps_calling(&definition, &target)
                        } else {
                            Vec::new()
                        },
                        pinned: !tool && pinned.iter().any(|p| p.as_str() == Some(&target)),
                        target,
                        approved_at: right.approved_at,
                        unfinished_runs: u64::try_from(unfinished).unwrap_or_default(),
                        withdrawn_at: right.withdrawn_at,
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
            // (holder_kind, holder_id, target_kind, target_id, right_name)
            let right = match kind {
                WorkflowRightKind::Tool => ["workflow", &workflow, TOOL_TARGET, &target, CALL],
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
