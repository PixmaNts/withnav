//! The optional callable contract: its execute rights and its two readbacks.
//!
//! A workflow's `callable` object names the personas allowed to execute it (`allow`) and the
//! separate subset pinned into their context (`pin`). The allowlist is a right derived from the
//! approved version, written as `grant_right` rows with `holder_kind='persona'`,
//! `target_kind='workflow'`, `right_name='execute'`; the pinned subset is never a right. The
//! rights delta the approval card binds includes one `execute:<persona>` right per allowed
//! persona, merged with the definition's own inputs and MCP calls. A new version derives its own
//! rows (runs and checks are scoped to the version they read), and an owner revocation of an
//! execute right is carried into later rows so approving a version or rolling back never
//! restores a right the owner took away.
#![allow(clippy::disallowed_macros)]

use std::collections::BTreeSet;

use assistant_api::web::{CallableWorkflowItem, OutputDeclaration, WorkflowCallable};
use assistant_core::definitions::rights::{self, RightsDelta};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;

use super::super::{Store, StoreError};

/// The right each allowed persona holds on the workflow version: `execute:<persona>`.
pub(crate) const EXECUTE_RIGHT_PREFIX: &str = "execute:";

/// The callable contract a validated definition declares, if any.
pub(crate) struct Contract {
    pub(crate) description: String,
    pub(crate) input: Value,
    pub(crate) allow: Vec<String>,
    pub(crate) pin: Vec<String>,
}

pub(crate) fn contract(definition: &Value) -> Option<Contract> {
    let callable = definition.get("callable")?;
    let description = callable.get("description")?.as_str()?.to_owned();
    let input = callable.get("input")?.clone();
    let allow = callable
        .get("allow")?
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let pin = callable
        .get("pin")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    Some(Contract {
        description,
        input,
        allow,
        pin,
    })
}

/// The execute rights `definition`'s callable contract asks for.
fn execute_rights(definition: &Value) -> BTreeSet<String> {
    contract(definition)
        .map(|contract| {
            contract
                .allow
                .into_iter()
                .map(|persona| format!("{EXECUTE_RIGHT_PREFIX}{persona}"))
                .collect()
        })
        .unwrap_or_default()
}

/// The rights delta from `base` to `proposed`: the shared definition rights (inputs and MCP
/// calls) plus the callable contract's per-persona execute rights, sorted and distinct in one
/// list, as the approval card binds them.
pub(crate) fn rights_delta(base: Option<&Value>, proposed: &Value) -> RightsDelta {
    let shared = rights::delta(base, proposed);
    let before = base.map(execute_rights).unwrap_or_default();
    let after = execute_rights(proposed);
    let mut added: BTreeSet<String> = shared.added.into_iter().collect();
    let mut removed: BTreeSet<String> = shared.removed.into_iter().collect();
    added.extend(after.difference(&before).cloned());
    removed.extend(before.difference(&after).cloned());
    RightsDelta {
        added: added.into_iter().collect(),
        removed: removed.into_iter().collect(),
    }
}

/// Derive the approved version's execute grants for its allowed personas. A persona whose
/// execute right on this workflow was revoked earlier gets a row carrying that revocation, so
/// the new version or a rollback never restores it.
pub(crate) fn activate(
    tx: &Transaction<'_>,
    workflow_id: &str,
    version: i64,
    definition: &Value,
) -> rusqlite::Result<()> {
    let Some(contract) = contract(definition) else {
        return Ok(());
    };
    for persona in contract.allow {
        let revoked_at: Option<i64> = tx.query_row(
            "SELECT MIN(revoked_at) FROM grant_right
             WHERE holder_kind='persona' AND holder_id=?1 AND target_kind='workflow'
               AND target_id=?2 AND right_name='execute' AND provenance='definition'
               AND definition_kind='workflow' AND definition_id=?2 AND revoked_at IS NOT NULL",
            params![persona, workflow_id],
            |row| row.get(0),
        )?;
        tx.execute(
            "INSERT INTO grant_right(id,holder_kind,holder_id,target_kind,target_id,right_name,
                provenance,definition_kind,definition_id,definition_version,revoked_at)
             VALUES (?1,'persona',?2,'workflow',?3,'execute','definition','workflow',?3,?4,?5)",
            params![
                format!("persona:{persona}:workflow:{workflow_id}@{version}:execute"),
                persona,
                workflow_id,
                version,
                revoked_at
            ],
        )?;
    }
    Ok(())
}

/// The declared outputs of a workflow definition, by name.
fn outputs(definition: &Value) -> Vec<OutputDeclaration> {
    definition["outputs"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, schema)| OutputDeclaration {
            name: name.clone(),
            kind: schema["type"].as_str().unwrap_or("unknown").to_owned(),
        })
        .collect()
}

fn effective_allowed(
    tx: &Transaction<'_>,
    workflow_id: &str,
    version: i64,
    allow: &[String],
    now_ms: i64,
) -> rusqlite::Result<Vec<String>> {
    let mut effective = Vec::new();
    for persona in allow {
        let granted: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM grant_right
             WHERE holder_kind='persona' AND holder_id=?1 AND target_kind='workflow'
               AND target_id=?2 AND right_name='execute' AND provenance='definition'
               AND definition_kind='workflow' AND definition_id=?2 AND definition_version=?3
               AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at>?4))",
            params![persona, workflow_id, version, now_ms],
            |row| row.get(0),
        )?;
        if granted {
            effective.push(persona.clone());
        }
    }
    Ok(effective)
}

impl Store {
    /// The active version's callable contract of workflow `id`, with the allowed personas that
    /// still hold an unrevoked execute grant at that version; `None` when the workflow is
    /// unknown, has no active version or declares no callable contract.
    pub(crate) fn workflow_callable(
        &self,
        id: String,
        now_ms: i64,
    ) -> Result<Option<WorkflowCallable>, StoreError> {
        self.read(move |tx| {
            let row: Option<(Option<i64>, Option<String>, Option<String>)> = tx
                .query_row(
                    "SELECT w.active_version, v.definition, w.persona_id FROM workflow w
                     LEFT JOIN definition_version v ON v.target_kind='workflow'
                       AND v.target_id=w.id AND v.version=w.active_version
                     WHERE w.id=?1",
                    [&id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((Some(version), Some(text), persona)) = row else {
                return Ok(None);
            };
            let Ok(definition) = serde_json::from_str::<Value>(&text) else {
                return Ok(None);
            };
            let Some(contract) = contract(&definition) else {
                return Ok(None);
            };
            let effective = effective_allowed(tx, &id, version, &contract.allow, now_ms)?;
            Ok(Some(WorkflowCallable {
                description: contract.description,
                input: contract.input,
                allow: contract.allow,
                pin: contract.pin,
                effective,
                persona: persona.or_else(|| definition["persona"].as_str().map(str::to_owned)),
            }))
        })
    }

    /// The callable workflows persona `persona` may use now, ordered by id: enabled workflows
    /// whose active version declares a callable contract and whose unrevoked execute grant at
    /// that version belongs to it. Each carries whether that persona is pinned (primary) or only
    /// searchable (secondary); a pin is never an execute right and a revoked grant hides it.
    pub(crate) fn persona_callables(
        &self,
        persona: String,
        now_ms: i64,
    ) -> Result<Vec<CallableWorkflowItem>, StoreError> {
        self.read(move |tx| {
            let rows = tx
                .prepare(
                    "SELECT w.id, w.active_version, v.definition FROM workflow w
                     JOIN definition_version v ON v.target_kind='workflow'
                       AND v.target_id=w.id AND v.version=w.active_version
                     JOIN grant_right g ON g.holder_kind='persona' AND g.holder_id=?1
                       AND g.target_kind='workflow' AND g.target_id=w.id
                       AND g.right_name='execute' AND g.provenance='definition'
                       AND g.definition_kind='workflow' AND g.definition_id=w.id
                       AND g.definition_version=w.active_version AND g.revoked_at IS NULL
                       AND (g.expires_at IS NULL OR g.expires_at>?2)
                     WHERE w.state='enabled'
                     ORDER BY w.id",
                )?
                .query_map(params![persona, now_ms], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut items = Vec::new();
            for (id, version, text) in rows {
                let Ok(definition) = serde_json::from_str::<Value>(&text) else {
                    continue;
                };
                let Some(contract) = contract(&definition) else {
                    continue;
                };
                if !contract.allow.iter().any(|allowed| allowed == &persona) {
                    continue;
                }
                let Ok(version) = u64::try_from(version) else {
                    continue;
                };
                items.push(CallableWorkflowItem {
                    id,
                    version,
                    description: contract.description,
                    input: contract.input,
                    outputs: outputs(&definition),
                    pinned: contract.pin.iter().any(|pinned| pinned == &persona),
                });
            }
            Ok(items)
        })
    }
}
