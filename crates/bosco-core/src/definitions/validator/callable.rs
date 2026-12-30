//! The optional callable contract of a workflow: who may execute it and which of those personas
//! see it pinned. Pinning is a context choice, never a right, so a pin naming a persona the
//! workflow does not allow is refused instead of silently granting it.

use super::{Context, Diagnostic, MAX_RESULT_CONTAINERS, diag, result_containers};
use crate::definitions::workflow::{Callable, Subscription};
use crate::n0::schema;
use serde_json::Value;
use std::collections::BTreeSet;

/// The longest description a callable tool shows a persona searching the catalogue.
const MAX_CALLABLE_DESCRIPTION: usize = 500;
/// The most personas one callable contract may list as allowed or pinned.
const MAX_CALLABLE_PERSONAS: usize = 32;

/// What a closed object schema is called in its diagnostics, and the code of each way it can be
/// refused: a callable input and an agent step's result share one rule, one wording of it, and
/// distinct codes so an author sees which contract was refused.
pub(super) struct ObjectSchemaCodes {
    pub what: &'static str,
    pub containers: &'static str,
    pub not_object: &'static str,
    pub invalid: &'static str,
}

/// Check that `schema` is a closed object result schema of primitive, array or object fields
/// nested within [`MAX_RESULT_CONTAINERS`], pushing a diagnostic at `path` for each way it is
/// not, and return its type when it is one.
pub(super) fn object_schema(
    schema: &Value,
    path: &str,
    step: Option<&str>,
    codes: &ObjectSchemaCodes,
    errors: &mut Vec<Diagnostic>,
) -> Option<schema::Type> {
    let what = codes.what;
    match schema::from_schema(schema) {
        Ok(ty @ schema::Type::Object(_)) => {
            if result_containers(&ty) > MAX_RESULT_CONTAINERS {
                errors.push(diag(
                    codes.containers,
                    path,
                    step,
                    &format!(
                        "{what} nests at most {MAX_RESULT_CONTAINERS} containers (arrays or objects)"
                    ),
                ));
            }
            Some(ty)
        }
        Ok(_) => {
            errors.push(diag(
                codes.not_object,
                path,
                step,
                &format!("{what} is an object result schema with named fields"),
            ));
            None
        }
        Err(_) => {
            errors.push(diag(
                codes.invalid,
                path,
                step,
                &format!("{what} is an object result schema of primitive, array or object fields"),
            ));
            None
        }
    }
}

/// The callable contract: what it says, its typed arguments and who may run or pin it.
pub(super) fn validate(
    callable: &Callable,
    subscriptions: &[Subscription],
    context: &Context<'_>,
) -> Vec<Diagnostic> {
    let mut errors = Vec::new();
    let description = &callable.description;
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
    let input_type = object_schema(
        &callable.input,
        "/callable/input",
        None,
        &ObjectSchemaCodes {
            what: "a callable input",
            containers: "callable_input_containers",
            not_object: "callable_input_not_object",
            invalid: "invalid_callable_input",
        },
        &mut errors,
    );
    if callable.allow.is_empty() {
        errors.push(diag(
            "empty_callable_allow",
            "/callable/allow",
            None,
            "a callable lists at least one persona allowed to execute it",
        ));
    }
    let allowed = personas("allow", &callable.allow, &mut errors);
    if let Some(input_type) = input_type
        && !subscriptions.is_empty()
        && !matches_event(&input_type, subscriptions, context)
    {
        errors.push(diag(
            "callable_input_event_mismatch",
            "/callable/input",
            None,
            "a callable workflow that also subscribes to events types event.payload from its one subscribed kind; its callable input must match that payload schema",
        ));
    }
    personas("pin", &callable.pin, &mut errors);
    for (i, persona) in callable.pin.iter().enumerate() {
        if !allowed.contains(persona.as_str()) {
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

/// Whether `input` is the payload of the one event kind subscribed.
fn matches_event(
    input: &schema::Type,
    subscriptions: &[Subscription],
    context: &Context<'_>,
) -> bool {
    let [subscription] = subscriptions else {
        return false;
    };
    context
        .event_schemas
        .iter()
        .find(|(approved, _)| *approved == subscription.event)
        .and_then(|(_, schema)| schema::from_schema(schema).ok())
        .is_some_and(|payload| &payload == input)
}

/// The personas of the callable's `list`, none twice and not too many.
fn personas<'a>(
    list: &str,
    written: &'a [String],
    errors: &mut Vec<Diagnostic>,
) -> BTreeSet<&'a str> {
    if written.len() > MAX_CALLABLE_PERSONAS {
        errors.push(diag(
            "callable_persona_count",
            &format!("/callable/{list}"),
            None,
            &format!("a callable lists at most {MAX_CALLABLE_PERSONAS} personas"),
        ));
    }
    let mut met = BTreeSet::new();
    for (i, persona) in written.iter().enumerate() {
        if !met.insert(persona.as_str()) {
            errors.push(diag(
                "duplicate_callable_persona",
                &format!("/callable/{list}/{i}"),
                None,
                &format!("persona {persona:?} is listed twice in {list}"),
            ));
        }
    }
    met
}
