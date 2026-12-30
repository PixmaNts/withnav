//! Role assignments: which alias each role of Bosco runs on.
//!
//! `config.json` is a document other clients share, so this module describes only the part the
//! Bosco owns (`default_agent`, `agents.<role>`, `layers.<layer>`); the host replaces exactly
//! those keys and keeps every other key of the file. A decision model is the `instinct` layer: it
//! is the typed `SystemOne` endpoint, and it is validated as such, so a chat model can never be
//! assigned where the engine expects a decision.

use crate::api::web::Diagnostic;
use crate::canonical::pointer;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use super::catalogue::{Api, Catalogue};

/// The layers the runtime knows, with the wire API each one requires.
pub(crate) const LAYERS: [(&str, Api); 3] = [
    ("reflex", Api::Fim),
    ("instinct", Api::SystemOne),
    ("metacognition", Api::Chat),
];

/// The role every session falls back to when nothing else names one.
pub(crate) const DEFAULT_AGENT: &str = "bosco";

/// One agent role's model, and the effort variant it runs with. The runtime's shorthand, the alias
/// alone, is read as well.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Written")]
pub struct AgentAssignment {
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Written {
    Alias(String),
    Entry {
        model: String,
        #[serde(default)]
        variant: Option<String>,
    },
}

impl From<Written> for AgentAssignment {
    fn from(written: Written) -> Self {
        match written {
            Written::Alias(model) => Self {
                model,
                variant: None,
            },
            Written::Entry { model, variant } => Self { model, variant },
        }
    }
}

/// The assignments document: the keys of `config.json` Bosco owns, and the workflow decision model.
/// Whatever else `config.json` holds belongs to another client and is not read here.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Assignments {
    /// The role a session runs as when it names none.
    pub default_agent: String,
    pub agents: BTreeMap<String, AgentAssignment>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub layers: BTreeMap<String, AgentAssignment>,
    /// The decision model a new workflow version's `decide` step runs on when it names none;
    /// unset means the built-in default. It is not the `instinct` layer: that layer decides
    /// permissions inside conversations, this one only fills workflow proposals, and the model it
    /// fills is then part of the version the owner approves. Bosco alone reads it, so it is
    /// kept in `models.json` and never written to the shared `config.json`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workflow_decision: Option<String>,
}

impl Default for Assignments {
    fn default() -> Self {
        Self {
            default_agent: DEFAULT_AGENT.to_owned(),
            agents: BTreeMap::new(),
            layers: BTreeMap::new(),
            workflow_decision: None,
        }
    }
}

fn diag(code: &'static str, path: String, message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        code: code.to_owned(),
        path,
        step_id: None,
        message: message.into(),
    }
}

fn role_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 40
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

impl Assignments {
    /// The rules that need no catalogue: known layers, role and variant names.
    fn validate(&self) -> Vec<Diagnostic> {
        let mut errors = Vec::new();
        if !role_name_ok(&self.default_agent) {
            errors.push(diag(
                "invalid_role_name",
                "/default_agent".into(),
                "a role name is lowercase letters, digits, - and _, at most 40 characters",
            ));
        } else if !self.agents.is_empty() && !self.agents.contains_key(&self.default_agent) {
            // A home that has assigned nothing yet has no roles to name, and its default agent is
            // the runtime's own fallback; the check only applies once a role is declared.
            errors.push(diag(
                "unknown_role",
                "/default_agent".into(),
                format!("no role {} is declared", self.default_agent),
            ));
        }
        for (role, assignment) in &self.agents {
            let base = pointer("/agents", role);
            if !role_name_ok(role) {
                errors.push(diag(
                    "invalid_role_name",
                    base.clone(),
                    "a role name is lowercase letters, digits, - and _, at most 40 characters",
                ));
            }
            errors.extend(assignment_errors(&base, assignment));
        }
        for (layer, assignment) in &self.layers {
            let base = pointer("/layers", layer);
            if !LAYERS.iter().any(|(known, _)| known == layer) {
                errors.push(diag(
                    "unknown_layer",
                    base.clone(),
                    format!(
                        "the layers are {}",
                        LAYERS
                            .iter()
                            .map(|(name, _)| *name)
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                ));
            }
            errors.extend(assignment_errors(&base, assignment));
        }
        if let Some(model) = &self.workflow_decision
            && (model.trim().is_empty() || model.trim() != model)
        {
            errors.push(diag(
                "invalid_model_reference",
                "/workflow_decision".into(),
                "a model reference is a nonempty alias without surrounding spaces",
            ));
        }
        errors
    }

    /// The rules that need the catalogue: every named alias exists and is enabled, and a layer's
    /// alias speaks the wire API that layer requires.
    pub fn validate_against(&self, catalogue: &Catalogue) -> Vec<Diagnostic> {
        let mut errors = self.validate();
        let aliases = catalogue.enabled_aliases();
        let known = |base: &str, assignment: &AgentAssignment| -> Option<Diagnostic> {
            (!aliases.contains(&assignment.model)).then(|| {
                diag(
                    "unknown_model",
                    pointer(base, "model"),
                    format!(
                        "no enabled model {}; declare it in the catalogue first",
                        assignment.model
                    ),
                )
            })
        };
        for (role, assignment) in &self.agents {
            errors.extend(known(&pointer("/agents", role), assignment));
        }
        for (layer, assignment) in &self.layers {
            let base = pointer("/layers", layer);
            errors.extend(known(&base, assignment));
            if let Some((_, api)) = LAYERS.iter().find(|(known, _)| *known == layer)
                && catalogue
                    .models
                    .iter()
                    .find(|model| model.alias() == assignment.model)
                    .is_some_and(|model| model.api != *api)
            {
                errors.push(diag(
                    "wrong_api",
                    pointer(&base, "model"),
                    format!(
                        "the {layer} layer needs a model whose api is {}",
                        api.as_str()
                    ),
                ));
            }
        }
        if let Some(model) = &self.workflow_decision
            && !catalogue.usable_as(model, Api::SystemOne)
        {
            errors.push(diag(
                "wrong_api",
                "/workflow_decision".into(),
                format!("{model} is not an enabled model whose api is systemone"),
            ));
        }
        errors
    }
}

fn assignment_errors(base: &str, assignment: &AgentAssignment) -> Vec<Diagnostic> {
    let mut errors = Vec::new();
    if assignment.model.trim().is_empty() || assignment.model.trim() != assignment.model {
        errors.push(diag(
            "invalid_model_reference",
            pointer(base, "model"),
            "a model reference is a nonempty alias without surrounding spaces",
        ));
    }
    if let Some(variant) = &assignment.variant
        && (variant.is_empty() || variant.len() > 40 || variant.trim() != variant)
    {
        errors.push(diag(
            "invalid_variant_name",
            pointer(base, "variant"),
            "a variant name is 1 to 40 characters, without surrounding spaces",
        ));
    }
    errors
}
