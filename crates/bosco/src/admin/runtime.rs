//! What the session runtime would say of the documents: its own catalogue parser and assignment
//! resolver. A document the administration accepts can still leave a persona unable to open a
//! conversation; this is the check that prevents it.

use bosco_core::admin::Assignments;
use withnav_harness::assignments::{AgentModel, AssignmentResolver, Layer, LayerAssignment};
use withnav_harness::provider::config::ModelsConfig;
use withnav_harness::settings::Settings;

use super::files::{self, Documents, OWNED_KEYS};

/// The catalogue as the runtime parses the file that would be written.
pub(super) fn parsed(documents: &Documents) -> Result<ModelsConfig, String> {
    ModelsConfig::parse(&files::models_text(documents)?)
        .map_err(|error| format!("the runtime would refuse this catalogue: {error}"))
}

/// Refused when the runtime would not resolve the assignments: every agent role on a `chat` model
/// with a variant it offers, every layer on the API it requires, and for every persona served the
/// default agent present in its roster with a usable model. `personas` holds each one with the
/// model its definition names, if any.
pub(super) fn accepts(
    documents: &Documents,
    personas: &[(String, Option<String>)],
) -> Result<(), String> {
    let config = parsed(documents)?;
    let settings = settings_of(&documents.assignments)?;
    let resolver = AssignmentResolver::new(&config, &settings);
    let mut problems = role_problems(&resolver, &documents.assignments);
    let agent = crate::profile::AGENT;
    let assigned = settings.agent_assignment(agent).ok().flatten().is_some();
    for (persona, model) in personas {
        // The runtime checks the default agent only when the session's agent has a model to run
        // on; a persona with neither an assignment nor a model of its own is checked when it gets
        // one. Each persona's sessions see only its own agent and the `bosco` alias of it.
        if !assigned && model.is_none() {
            continue;
        }
        let records = [
            (persona.as_str(), model.as_deref(), true),
            (agent, model.as_deref(), true),
        ];
        if let Err(error) = resolver.default_agent_check(&records) {
            problems.push(format!("persona {persona}: {error}"));
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "the session runtime would refuse these assignments: {}",
            problems.join("; ")
        ))
    }
}

fn settings_of(assignments: &Assignments) -> Result<Settings, String> {
    let document = serde_json::to_value(assignments)
        .map_err(|error| format!("the assignments cannot be serialised: {error}"))?;
    let mut settings = Settings::default();
    for key in OWNED_KEYS {
        if let Some(value) = document.get(key) {
            settings.set_dotted(key, value.clone());
        }
    }
    Ok(settings)
}

fn role_problems(resolver: &AssignmentResolver<'_>, assignments: &Assignments) -> Vec<String> {
    let mut problems = Vec::new();
    for role in assignments.agents.keys() {
        match resolver.agent_model(role, None) {
            Ok(AgentModel::Assigned(_) | AgentModel::Unassigned) => {}
            Ok(AgentModel::Fallback(warning)) => {
                problems.push(format!("agents.{role}: {}", warning.reason));
            }
            Err(error) => problems.push(format!("agents.{role}: {error}")),
        }
    }
    for layer in [Layer::Reflex, Layer::Instinct, Layer::Metacognition] {
        if !assignments.layers.contains_key(layer.config_key()) {
            continue;
        }
        match resolver.layer_assignment(layer) {
            Ok(LayerAssignment::Enabled(_)) => {}
            Ok(LayerAssignment::Disabled(reason)) => {
                problems.push(format!("layers.{layer}: {reason}"));
            }
            Err(error) => problems.push(format!("layers.{layer}: {error}")),
        }
    }
    problems
}
