//! The one workflow definition the invoice runtime executes.
//!
//! What runs is a version's `definition_text`, the TOML the owner reviewed:
//!
//! ```toml
//! runtime = "invoice-tracking"
//! schema = 1
//! remind_before_ms = 172800000
//! steps = ["extract", "create_item", "attach_evidence", "schedule_reminder", "wait_paid"]
//! ```
//!
//! The version's `definition` JSON must equal that TOML's content exactly (same four keys and
//! values), so what is shown, diffed and executed cannot differ; a mismatch, a missing or
//! non-TOML text (such as a legacy JSON-only version) is refused. Its `permissions` must all be
//! known [`Effect`] permissions. Anything else (another runtime, a step such as `pay` or
//! `call_workflow`, an unknown permission, a version without a permission set) is refused at
//! admission: this runtime does not pretend to run steps it does not implement.

use std::collections::BTreeSet;

use serde::Deserialize;
use serde_json::{Value, json};

use super::mandate::Effect;
use super::runtime::Refusal;
use crate::domain::WorkflowVersion;

pub const RUNTIME_ID: &str = "invoice-tracking";
pub const SUPPORTED_STEPS: [&str; 5] = [
    "extract",
    "create_item",
    "attach_evidence",
    "schedule_reminder",
    "wait_paid",
];
/// The longest reminder lead accepted: 60 days.
const MAX_REMIND_BEFORE_MS: i64 = 60 * 86_400_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvoiceDefinition {
    /// How long before the due date the payment reminder fires.
    pub remind_before_ms: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    runtime: String,
    schema: u32,
    remind_before_ms: i64,
    steps: Vec<String>,
}

impl InvoiceDefinition {
    /// Parses a version into its definition and grant, or the reason it cannot run.
    pub fn parse(version: &WorkflowVersion) -> Result<(Self, BTreeSet<Effect>), Refusal> {
        let unsupported = |reason: String| Refusal::UnsupportedDefinition {
            version: version.version,
            reason,
        };
        let text = version
            .definition_text
            .as_deref()
            .filter(|t| !t.trim().is_empty())
            .ok_or_else(|| unsupported("no TOML definition text to execute".into()))?;
        let table: toml::Table = text.parse().map_err(|e: toml::de::Error| {
            unsupported(format!("definition text is not TOML: {}", e.message()))
        })?;
        if table.get("runtime").and_then(toml::Value::as_str) != Some(RUNTIME_ID) {
            return Err(unsupported(format!(
                "definition is not for the {RUNTIME_ID} runtime"
            )));
        }
        let raw: Raw = toml::Value::Table(table)
            .try_into()
            .map_err(|e: toml::de::Error| unsupported(e.message().to_owned()))?;
        let canonical: Value = json!({
            "runtime": raw.runtime,
            "schema": raw.schema,
            "remind_before_ms": raw.remind_before_ms,
            "steps": raw.steps,
        });
        if version.definition != canonical {
            return Err(unsupported(
                "stored JSON definition does not match the TOML definition text".into(),
            ));
        }
        if raw.schema != 1 {
            return Err(unsupported(format!(
                "schema {} is not supported",
                raw.schema
            )));
        }
        if let Some(step) = raw
            .steps
            .iter()
            .find(|s| !SUPPORTED_STEPS.contains(&s.as_str()))
        {
            return Err(Refusal::UnimplementedStep {
                version: version.version,
                step: step.clone(),
            });
        }
        if raw.steps != SUPPORTED_STEPS {
            return Err(unsupported(
                "steps must be exactly the fixed invoice sequence".into(),
            ));
        }
        if !(0..=MAX_REMIND_BEFORE_MS).contains(&raw.remind_before_ms) {
            return Err(unsupported("remind_before_ms is out of range".into()));
        }
        let permissions = version
            .permissions
            .as_ref()
            .ok_or_else(|| unsupported("legacy version without a full permission set".into()))?;
        let mut grant = BTreeSet::new();
        for permission in permissions {
            let effect =
                Effect::from_permission(permission).ok_or_else(|| Refusal::UnknownPermission {
                    version: version.version,
                    permission: permission.clone(),
                })?;
            grant.insert(effect);
        }
        Ok((
            Self {
                remind_before_ms: raw.remind_before_ms,
            },
            grant,
        ))
    }
}
