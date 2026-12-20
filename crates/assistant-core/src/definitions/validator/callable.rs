//! The optional callable contract of a workflow: who may execute it and which of those personas
//! see it pinned. Pinning is a context choice, never a right, so a pin naming a persona the
//! workflow does not allow is refused instead of silently granting it.

use super::super::shape::Diagnostic;
use super::{MAX_RESULT_CONTAINERS, diag, result_containers};
use crate::n0::schema;
use serde_json::Value;
use std::collections::BTreeSet;

/// The longest description a callable tool shows a persona searching the catalogue.
pub const MAX_CALLABLE_DESCRIPTION: usize = 500;
/// The most personas one callable contract may list as allowed or pinned.
pub const MAX_CALLABLE_PERSONAS: usize = 32;

/// Check the optional `callable` object the schema already shaped. An absent contract passes.
pub(super) fn validate(document: &Value, context: &super::Context<'_>) -> Vec<Diagnostic> {
    let Some(callable) = document.get("callable") else {
        return Vec::new();
    };
    let mut errors = Vec::new();
    let mut input_type = None;
    let description = callable["description"].as_str().unwrap_or_default();
    if description.trim().is_empty() || description.chars().count() > MAX_CALLABLE_DESCRIPTION {
        errors.push(diag(
            "callable_description_bounds",
            "/callable/description",
            None,
            &format!(
                "a callable description says what the workflow does, in 1 to {MAX_CALLABLE_DESCRIPTION} characters"
            ),
        ));
    }
    match schema::from_schema(&callable["input"]) {
        Ok(ty @ schema::Type::Object(_)) => {
            input_type = Some(ty.clone());
            if result_containers(&ty) > MAX_RESULT_CONTAINERS {
                errors.push(diag(
                    "callable_input_containers",
                    "/callable/input",
                    None,
                    &format!(
                        "a callable input nests at most {MAX_RESULT_CONTAINERS} containers (arrays or objects)"
                    ),
                ));
            }
        }
        Ok(_) => errors.push(diag(
            "callable_input_not_object",
            "/callable/input",
            None,
            "a callable input is an object result schema with named fields",
        )),
        Err(_) => errors.push(diag(
            "invalid_callable_input",
            "/callable/input",
            None,
            "a callable input is an object result schema of primitive, array or object fields",
        )),
    }
    let mut allowed = BTreeSet::new();
    let allow = callable["allow"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if allow.is_empty() {
        errors.push(diag(
            "empty_callable_allow",
            "/callable/allow",
            None,
            "a callable lists at least one persona allowed to execute it",
        ));
    }
    if allow.len() > MAX_CALLABLE_PERSONAS {
        errors.push(diag(
            "callable_persona_count",
            "/callable/allow",
            None,
            &format!("a callable lists at most {MAX_CALLABLE_PERSONAS} personas"),
        ));
    }
    for (i, item) in allow.iter().enumerate() {
        let persona = item.as_str().unwrap_or_default();
        if !allowed.insert(persona) {
            errors.push(diag(
                "duplicate_callable_persona",
                &format!("/callable/allow/{i}"),
                None,
                &format!("persona {persona:?} is listed twice in allow"),
            ));
        }
    }
    if let Some(input_type) = input_type.as_ref() {
        let subscriptions = document["subscribe"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        if !subscriptions.is_empty() {
            let compatible = match subscriptions {
                [subscription] => {
                    let kind = subscription["event"].as_str().unwrap_or_default();
                    context
                        .event_schemas
                        .iter()
                        .find(|(approved, _)| *approved == kind)
                        .and_then(|(_, schema)| schema::from_schema(schema).ok())
                        .is_some_and(|payload| &payload == input_type)
                }
                _ => false,
            };
            if !compatible {
                errors.push(diag(
                    "callable_input_event_mismatch",
                    "/callable/input",
                    None,
                    "a callable workflow that also subscribes to events types event.payload from its one subscribed kind; its callable input must match that payload schema",
                ));
            }
        }
    }
    let pin = callable["pin"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if pin.len() > MAX_CALLABLE_PERSONAS {
        errors.push(diag(
            "callable_persona_count",
            "/callable/pin",
            None,
            &format!("a callable lists at most {MAX_CALLABLE_PERSONAS} personas"),
        ));
    }
    let mut pinned = BTreeSet::new();
    for (i, item) in pin.iter().enumerate() {
        let persona = item.as_str().unwrap_or_default();
        if !pinned.insert(persona) {
            errors.push(diag(
                "duplicate_callable_persona",
                &format!("/callable/pin/{i}"),
                None,
                &format!("persona {persona:?} is listed twice in pin"),
            ));
        } else if !allowed.contains(persona) {
            errors.push(diag(
                "callable_pin_not_allowed",
                &format!("/callable/pin/{i}"),
                None,
                &format!(
                    "persona {persona:?} is pinned but not allowed to execute: a pin is a context choice and never grants permission"
                ),
            ));
        }
    }
    errors
}
