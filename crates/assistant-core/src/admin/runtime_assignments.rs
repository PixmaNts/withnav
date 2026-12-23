//! Reading `config.json`'s assistant-owned keys back into the assignments document. Every other
//! key of that file (another client's theme, its own preferences) is left where it is: the file is
//! shared, the document is not.

use assistant_api::web::Diagnostic;
use serde_json::Value;
use std::collections::BTreeMap;

use super::assignments::{AgentAssignment, Assignments, DEFAULT_AGENT, LAYERS};
use super::{Checked, VERSION};

fn diag(code: &'static str, path: String, message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        code: code.to_owned(),
        path,
        step_id: None,
        message: message.into(),
    }
}

impl Assignments {
    /// `config.json` as an assignments document. A file naming no agent is not a failure: a home
    /// that never assigned anything starts from the runtime's own fallback.
    pub fn from_runtime_file(document: Value) -> Checked<Self> {
        let Some(root) = document.as_object() else {
            return Checked::Invalid(vec![diag(
                "admin_shape",
                String::new(),
                "config.json is a JSON object",
            )]);
        };
        let mut errors = Vec::new();
        let default_agent = match root.get("default_agent") {
            None => DEFAULT_AGENT.to_owned(),
            Some(Value::String(agent)) => agent.clone(),
            Some(_) => {
                errors.push(diag(
                    "admin_shape",
                    "/default_agent".into(),
                    "the default agent is a role name",
                ));
                DEFAULT_AGENT.to_owned()
            }
        };
        let agents = match root.get("agents") {
            None => BTreeMap::new(),
            Some(value) => match role_map_with_shorthand(value, "agents", false) {
                Ok(map) => map,
                Err(mut found) => {
                    errors.append(&mut found);
                    BTreeMap::new()
                }
            },
        };
        let layers = match root.get("layers") {
            None => BTreeMap::new(),
            // The runtime accepts a layer as a plain alias (`{"instinct": "gateway/model"}`), which
            // is how a hand-written file usually states one; the document always holds the object.
            Some(value) => match role_map_with_shorthand(value, "layers", true) {
                Ok(map) => map,
                Err(mut found) => {
                    errors.append(&mut found);
                    BTreeMap::new()
                }
            },
        };
        if !errors.is_empty() {
            return Checked::Invalid(errors);
        }
        let assignments = Self {
            version: VERSION,
            default_agent,
            agents,
            layers,
            // The runtime files never hold it: only the database does.
            workflow_decision: None,
        };
        // A home whose default agent is not among its declared roles keeps the runtime's fallback
        // instead of an assignment it cannot start: the screen shows the roles that do exist.
        let assignments = if assignments.agents.is_empty()
            || assignments.agents.contains_key(&assignments.default_agent)
        {
            assignments
        } else {
            Self {
                default_agent: DEFAULT_AGENT.to_owned(),
                ..assignments
            }
        };
        match assignments.validate() {
            errors if errors.is_empty() => Checked::Ok(assignments),
            errors => Checked::Invalid(errors),
        }
    }
}

/// `key` as a role map, where a plain string is an assignment with no variant of its own: the
/// runtime reads that shorthand for a layer, and a hand-written file uses it.
fn role_map_with_shorthand(
    value: &Value,
    key: &str,
    shorthand: bool,
) -> Result<BTreeMap<String, AgentAssignment>, Vec<Diagnostic>> {
    let Some(object) = value.as_object() else {
        return Err(vec![diag(
            "admin_shape",
            format!("/{key}"),
            "a map of role name to assignment",
        )]);
    };
    let mut errors = Vec::new();
    let mut roles = BTreeMap::new();
    for (role, raw) in object {
        let base = format!("/{key}/{role}");
        if shorthand && let Value::String(model) = raw {
            match model.trim() {
                "" => errors.push(diag("admin_shape", base, "an assignment names a model")),
                model => {
                    roles.insert(
                        role.clone(),
                        AgentAssignment {
                            model: model.to_owned(),
                            variant: None,
                        },
                    );
                }
            }
            continue;
        }
        let Some(entry) = raw.as_object() else {
            errors.push(diag(
                "admin_shape",
                base,
                if shorthand {
                    "an assignment is a model string or an object with a model"
                } else {
                    "an assignment is an object with a model"
                },
            ));
            continue;
        };
        if let Some(unknown) = entry
            .keys()
            .find(|field| !matches!(field.as_str(), "model" | "variant"))
        {
            errors.push(diag(
                "admin_shape",
                format!("{base}/{unknown}"),
                "an assignment holds `model` and optionally `variant`",
            ));
            continue;
        }
        match serde_json::from_value::<AgentAssignment>(raw.clone()) {
            Ok(assignment) => {
                roles.insert(role.clone(), assignment);
            }
            Err(error) => errors.push(diag("admin_shape", base, error.to_string())),
        }
    }
    if errors.is_empty() {
        Ok(roles)
    } else {
        Err(errors)
    }
}

/// The layers the runtime knows, for a caller that offers them in a form.
pub fn layer_names() -> Vec<&'static str> {
    LAYERS.iter().map(|(name, _)| *name).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn another_clients_keys_are_ignored() {
        let Checked::Ok(assignments) = Assignments::from_runtime_file(json!({
            "default_agent": "assistant",
            "agents": {"assistant": {"model": "omniroute/x", "variant": "high"}},
            "layers": {"instinct": {"model": "omniroute/j"}},
            "tui": {"theme": "dark"},
            "permissions": {"review": "on"}
        })) else {
            panic!("refused");
        };
        assert_eq!(assignments.default_agent, "assistant");
        assert_eq!(
            assignments.agents["assistant"].variant.as_deref(),
            Some("high")
        );
        assert_eq!(assignments.layers["instinct"].model, "omniroute/j");
        assert_eq!(
            layer_names(),
            ["reflex", "instinct", "metacognition", "learning"]
        );
    }

    #[test]
    fn a_home_with_no_assignment_takes_the_runtimes_fallback() {
        let Checked::Ok(assignments) = Assignments::from_runtime_file(json!({"tui": {}})) else {
            panic!("refused");
        };
        assert_eq!(assignments.default_agent, DEFAULT_AGENT);
        assert!(assignments.agents.is_empty());
    }

    // Given the shape a hand-written config.json uses, where a layer is its alias written plain
    // When it is read
    // Then the layer is an assignment with no variant of its own, and an agent keeps its object form
    #[test]
    fn a_layer_written_as_a_plain_alias_is_read_as_an_assignment() {
        let Checked::Ok(assignments) = Assignments::from_runtime_file(json!({
            "agents": {"assistant": {"model": "omniroute/x", "variant": "high"}},
            "layers": {"instinct": "omniroute/openrouter/typesafe/jev-1.14"},
            "default_agent": "assistant"
        })) else {
            panic!("refused");
        };
        assert_eq!(
            assignments.layers["instinct"],
            AgentAssignment {
                model: "omniroute/openrouter/typesafe/jev-1.14".into(),
                variant: None
            }
        );
        assert_eq!(assignments.layers["instinct"].variant, None);
        // An agent is never a bare string: that form belongs to a layer alone.
        let Checked::Invalid(errors) =
            Assignments::from_runtime_file(json!({"agents": {"assistant": "omniroute/x"}}))
        else {
            panic!("accepted a bare agent");
        };
        assert_eq!(errors[0].path, "/agents/assistant");
        // A blank layer is refused rather than read as "no model".
        let Checked::Invalid(errors) =
            Assignments::from_runtime_file(json!({"layers": {"instinct": "  "}}))
        else {
            panic!("accepted a blank layer");
        };
        assert_eq!(errors[0].path, "/layers/instinct");
    }

    #[test]
    fn an_assignment_missing_its_model_is_refused_at_its_pointer() {
        let Checked::Invalid(errors) =
            Assignments::from_runtime_file(json!({"agents": {"assistant": {"variant": "high"}}}))
        else {
            panic!("accepted an assignment with no model");
        };
        assert_eq!(errors[0].path, "/agents/assistant");
    }
}
