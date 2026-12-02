//! Read-only inspector for TOML representations of the implemented invoice workflow.
//!
//! The inspector validates the fixed runtime contract only. Caller-provided permissions are
//! unverified input used to ask the runtime parser whether those names are recognized; this
//! does not authenticate, grant, construct, or activate anything. Scenario replay is not run.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::domain::WorkflowVersion;
use crate::workflow::{InvoiceDefinition, mandate::Effect, runtime::Refusal};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TomlDefinition {
    runtime: String,
    schema: u32,
    remind_before_ms: i64,
    steps: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    NotRun,
    Passed,
    Failed,
}

#[derive(Debug, Clone)]
pub struct Inspection {
    /// JSON matching `InvoiceDefinition::parse`'s definition payload, when TOML parses.
    pub definition: Option<Value>,
    pub parse_error: Option<String>,
    /// The caller supplied these strings; they are not verified grants or authority.
    pub permissions: Vec<String>,
    pub permissions_unverified: bool,
    /// Result of `InvoiceDefinition::parse`, which checks the fixed sequence and permission names.
    pub contract_state: State,
    pub contract_error: Option<String>,
    /// No scenario behavior is executed by this inspector.
    pub scenario_replay: State,
    /// Effects implied by the runtime's fixed sequence, not a grant or caller input.
    pub derived_effect_permissions: Option<Vec<String>>,
    /// Recognized caller-provided permission names; still unverified as authorization.
    pub supplied_permissions_recognized: Option<Vec<String>>,
    /// Full line-oriented diff; `None` when no previous TOML was supplied.
    pub diff: Option<String>,
}

/// Parse TOML, form the runtime's JSON shape, and validate with the actual fixed invoice parser.
/// This function has no persistence or activation path.
pub fn inspect(text: &str, previous_toml: Option<&str>, permissions: &[String]) -> Inspection {
    let diff = previous_toml.map(|previous| line_diff(previous, text));
    let parsed = toml::from_str::<TomlDefinition>(text);
    let raw = match parsed {
        Ok(raw) => raw,
        Err(error) => {
            return Inspection {
                definition: None,
                parse_error: Some(error.to_string()),
                permissions: permissions.to_vec(),
                permissions_unverified: true,
                contract_state: State::NotRun,
                contract_error: None,
                scenario_replay: State::NotRun,
                derived_effect_permissions: None,
                supplied_permissions_recognized: None,
                diff,
            };
        }
    };
    let definition = json!({
        "runtime": raw.runtime,
        "schema": raw.schema,
        "remind_before_ms": raw.remind_before_ms,
        "steps": raw.steps,
    });
    let candidate = WorkflowVersion {
        id: "untrusted-draft-inspection".into(),
        workflow_id: "untrusted-draft-inspection".into(),
        version: 0,
        definition: definition.clone(),
        definition_text: Some(text.to_owned()),
        diff: String::new(),
        test_cases: json!([]),
        permission_delta: Vec::new(),
        permissions: Some(permissions.to_vec()),
        granted: false,
        created_at: 0,
    };
    match InvoiceDefinition::parse(&candidate) {
        Ok((_definition, effects)) => Inspection {
            definition: Some(definition),
            parse_error: None,
            permissions: permissions.to_vec(),
            permissions_unverified: true,
            contract_state: State::Passed,
            contract_error: None,
            scenario_replay: State::NotRun,
            derived_effect_permissions: Some(vec![
                "item.create".into(),
                "evidence.attach".into(),
                "reminder.schedule".into(),
                "decision.ask".into(),
                "item.mark_paid".into(),
            ]),
            supplied_permissions_recognized: Some(
                permissions
                    .iter()
                    .filter(|name| {
                        Effect::from_permission(name)
                            .is_some_and(|effect| effects.contains(&effect))
                    })
                    .cloned()
                    .collect(),
            ),
            diff,
        },
        Err(error) => Inspection {
            definition: Some(definition),
            parse_error: None,
            permissions: permissions.to_vec(),
            permissions_unverified: true,
            contract_state: State::Failed,
            contract_error: Some(refusal_text(error)),
            scenario_replay: State::NotRun,
            derived_effect_permissions: None,
            supplied_permissions_recognized: None,
            diff,
        },
    }
}

fn refusal_text(refusal: Refusal) -> String {
    format!("{refusal:?}")
}

fn line_diff(previous: &str, proposed: &str) -> String {
    let mut diff = String::from("--- previous\n+++ proposed\n");
    for line in previous.lines() {
        diff.push('-');
        diff.push_str(line);
        diff.push('\n');
    }
    for line in proposed.lines() {
        diff.push('+');
        diff.push_str(line);
        diff.push('\n');
    }
    diff
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEFINITION: &str = "runtime = \"invoice-tracking\"\nschema = 1\nremind_before_ms = 86400000\nsteps = [\"extract\", \"create_item\", \"attach_evidence\", \"schedule_reminder\", \"wait_paid\"]\n";

    #[test]
    fn validates_fixed_definition_and_marks_permissions_unverified() {
        let permissions = vec!["item.create".into(), "evidence.attach".into()];
        let report = inspect(DEFINITION, None, &permissions);
        assert_eq!(report.contract_state, State::Passed);
        assert!(report.permissions_unverified);
        assert_eq!(
            report.derived_effect_permissions.unwrap(),
            vec![
                "item.create",
                "evidence.attach",
                "reminder.schedule",
                "decision.ask",
                "item.mark_paid"
            ]
        );
        assert_eq!(report.supplied_permissions_recognized.unwrap(), permissions);
        assert_eq!(report.scenario_replay, State::NotRun);
        assert!(report.definition.is_some());
    }

    #[test]
    fn unsupported_sequence_and_unknown_permission_fail_contract() {
        let unsupported = DEFINITION.replace("wait_paid", "pay");
        assert_eq!(
            inspect(&unsupported, None, &[]).contract_state,
            State::Failed
        );
        assert_eq!(
            inspect(DEFINITION, None, &["shell.execute".into()]).contract_state,
            State::Failed
        );
    }

    #[test]
    fn reports_full_line_diff_and_parse_failure_not_as_test_failure() {
        let report = inspect(DEFINITION, Some("old = true\n"), &[]);
        let diff = report.diff.unwrap();
        assert!(diff.contains("-old = true"));
        assert!(diff.contains("+runtime = \"invoice-tracking\""));
        let malformed = inspect("broken = [", None, &[]);
        assert_eq!(malformed.contract_state, State::NotRun);
        assert_eq!(malformed.scenario_replay, State::NotRun);
    }
}
