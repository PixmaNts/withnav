//! Provisional document-level validation for the workflow schema's supported subset.

use super::{declarations, expressions::N0Checker, references, schema_validation, scope, shape};
use crate::n0::{schema, syntax};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

pub struct Context<'a> {
    pub reserved_ids: &'a [&'a str],
    pub approved_kinds: &'a [&'a str],
    pub priced_models: &'a [&'a str],
    pub declared_tools: &'a [&'a str],
    pub authorized_tools: &'a [&'a str],
    pub known_inputs: &'a [&'a str],
    /// The payload schema of each approved event kind that has one, as `kind@version`. `event`
    /// is visible to expressions only when the workflow subscribes to exactly one kind and that
    /// kind is here: its type then comes from the approved schema, never from the caller.
    pub event_schemas: &'a [(&'a str, &'a Value)],
    pub other_workflows: &'a [references::Workflow<'a>],
    pub supported_kinds: &'a [&'a str],
}

fn diag(code: &'static str, path: &str, step: Option<&str>, message: &str) -> shape::Diagnostic {
    shape::Diagnostic {
        code,
        path: path.into(),
        step_id: step.map(str::to_owned),
        message: message.into(),
    }
}

fn ptr(path: &str, key: &str) -> String {
    format!("{path}/{}", key.replace('~', "~0").replace('/', "~1"))
}

/// Parse and validate a workflow document. The caller supplies the current approved catalogue and
/// complete affected workflow graph; no definition hash or storage state is changed here.
pub fn validate(bytes: &[u8], context: &Context<'_>) -> Vec<shape::Diagnostic> {
    let (document, _) = match super::parse(bytes) {
        Ok(value) => value,
        Err(_) => return vec![diag("parse", "", None, "invalid definition envelope")],
    };
    let mut errors = schema_validation::validate(&document);
    if !errors.is_empty() {
        return errors;
    }
    if document["steps"].as_array().is_some_and(Vec::is_empty) {
        errors.push(diag(
            "empty_workflow",
            "/steps",
            None,
            "workflow must contain at least one step",
        ));
    }
    let id = document["id"].as_str().unwrap_or_default();
    let candidate = references::Workflow {
        id,
        queued: document["mode"] == "queued",
        calls: &[],
    };
    if context
        .other_workflows
        .iter()
        .any(|workflow| workflow.id == id)
    {
        errors.push(diag(
            "ambiguous_workflow_snapshot",
            "/id",
            None,
            "candidate conflicts with a supplied workflow version",
        ));
    }
    let mut workflows: Vec<_> = context
        .other_workflows
        .iter()
        .filter(|w| w.id != id)
        .map(|w| references::Workflow {
            id: w.id,
            queued: w.queued,
            calls: w.calls,
        })
        .collect();
    workflows.push(candidate);
    errors.extend(references::check_calls(&workflows));
    for (i, input) in document["inputs"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        if !input
            .as_str()
            .is_some_and(|v| context.known_inputs.contains(&v))
        {
            errors.push(diag(
                "unknown_input",
                &format!("/inputs/{i}"),
                None,
                "input is not known",
            ));
        }
    }
    let subscriptions: Vec<_> = document["subscribe"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, item)| {
            (
                item["event"].as_str().unwrap_or_default(),
                format!("/subscribe/{i}/event"),
            )
        })
        .collect();
    let projected: Vec<_> = subscriptions
        .iter()
        .map(|(kind, path)| declarations::Subscription {
            kind,
            location: declarations::Location {
                path,
                step_id: None,
            },
        })
        .collect();
    let catalogue = declarations::Catalogue {
        declared_tools: context.declared_tools,
        authorized_tools: context.authorized_tools,
        approved_kinds: context.approved_kinds,
        priced_models: context.priced_models,
    };
    errors.extend(declarations::check(&[], &projected, &[], &[], &catalogue));
    let initial_scope = event_scope(&subscriptions, context);
    let mut ids = HashSet::new();
    let mut writes = BTreeMap::new();
    let output_schemas = document["outputs"].as_object().expect("schema checked");
    let checker = N0Checker {
        limits: syntax::Limits::default(),
    };
    let walker = Walker {
        context,
        checker: &checker,
        scope: &initial_scope,
    };
    walk(
        &document["steps"],
        "/steps",
        &walker,
        &mut ids,
        &mut writes,
        output_schemas,
        &mut errors,
    );
    for (name, definition) in document["outputs"].as_object().into_iter().flatten() {
        if schema::from_schema(definition).is_err() {
            errors.push(diag(
                "invalid_output_schema",
                &ptr("/outputs", name),
                None,
                "unsupported output schema",
            ));
        }
        if !writes.contains_key(name) {
            errors.push(diag(
                "output_not_on_every_route",
                &ptr("/outputs", name),
                None,
                "required output is not written",
            ));
        }
    }
    errors
}

/// `event` as expressions see it: an object whose `payload` has the subscribed kind's approved
/// schema, or nothing when that schema is missing or ambiguous.
fn event_scope(subscriptions: &[(&str, String)], context: &Context<'_>) -> scope::Scope {
    let mut visible = scope::Scope::new();
    let [(kind, _)] = subscriptions else {
        return visible;
    };
    let payload = context
        .event_schemas
        .iter()
        .find(|(approved, _)| approved == kind)
        .and_then(|(_, schema)| schema::from_schema(schema).ok());
    if let Some(payload) = payload {
        let event = schema::Type::Object(BTreeMap::from([("payload".to_owned(), payload)]));
        visible.insert("event".into(), scope::Type::N0(event));
    }
    visible
}

/// An expression checked against `scope`; a read of `event` while it has no approved type says so.
fn checked(
    walker: &Walker<'_>,
    expression: &scope::Expression<'_>,
) -> Result<Option<schema::Type>, shape::Diagnostic> {
    walker
        .checker
        .check_typed(expression, walker.scope)
        .map_err(|error| {
            if !walker.scope.contains_key("event")
                && error.code == "n0.unknown_name"
                && error.message.starts_with("unknown name `event`")
            {
                diag(
                    "event_schema_unavailable",
                    expression.path,
                    (!expression.step_id.is_empty()).then_some(expression.step_id),
                    "the event can be read only by a workflow subscribed to exactly one approved kind with a payload schema",
                )
            } else {
                error
            }
        })
}

/// What every step of one document is checked against.
struct Walker<'a> {
    context: &'a Context<'a>,
    checker: &'a N0Checker,
    scope: &'a scope::Scope,
}

fn walk(
    block: &Value,
    path: &str,
    walker: &Walker<'_>,
    ids: &mut HashSet<String>,
    writes: &mut BTreeMap<String, bool>,
    output_schemas: &serde_json::Map<String, Value>,
    errors: &mut Vec<shape::Diagnostic>,
) {
    let context = walker.context;
    for (index, step) in block.as_array().into_iter().flatten().enumerate() {
        let location = ptr(path, &index.to_string());
        let id = step["id"].as_str().unwrap_or_default();
        for kind in ["output", "decide", "ask", "find_tasks"] {
            if step.get(kind).is_some()
                && (kind != "output" || !context.supported_kinds.contains(&kind))
            {
                errors.push(diag(
                    "unregistered_executor",
                    &ptr(&location, kind),
                    Some(id),
                    "step executor is not registered",
                ));
            }
        }
        if context.reserved_ids.contains(&id) {
            errors.push(diag(
                "reserved_step_id",
                &ptr(&location, "id"),
                Some(id),
                "step ID is reserved",
            ));
        }
        if !id
            .bytes()
            .enumerate()
            .all(|(i, b)| b == b'_' || b.is_ascii_alphabetic() || (i > 0 && b.is_ascii_digit()))
            || id.is_empty()
        {
            errors.push(diag(
                "invalid_step_id",
                &ptr(&location, "id"),
                Some(id),
                "step ID is not a supported identifier",
            ));
        }
        if !ids.insert(id.to_owned()) {
            errors.push(diag(
                "duplicate_step_id",
                &ptr(&location, "id"),
                Some(id),
                "step ID is not unique",
            ));
        }
        if let Some(output) = step.get("output").and_then(Value::as_object) {
            for (name, expression) in output {
                let expr_path = ptr(&ptr(&location, "output"), name);
                let expr = scope::Expression {
                    text: expression.as_str().unwrap_or_default(),
                    path: &expr_path,
                    step_id: id,
                    kind: scope::ExpressionKind::Value,
                };
                match (
                    checked(walker, &expr),
                    output_schemas.get(name),
                ) {
                    (Err(d), _) => errors.push(d),
                    (_, None) => errors.push(diag(
                        "unknown_output",
                        &expr_path,
                        Some(id),
                        "output is not declared",
                    )),
                    (Ok(Some(actual)), Some(expected)) => match schema::from_schema(expected) {
                        Ok(expected)
                            if actual == expected
                                || (actual == schema::Type::Int
                                    && expected == schema::Type::Number) => {}
                        _ => errors.push(diag(
                            "output_type_mismatch",
                            &expr_path,
                            Some(id),
                            "output has incompatible type",
                        )),
                    },
                    (Ok(None), Some(_)) => errors.push(diag(
                        "output_type_mismatch",
                        &expr_path,
                        Some(id),
                        "output type is unavailable",
                    )),
                }
                if writes.insert(name.clone(), true).is_some() {
                    errors.push(diag(
                        "duplicate_output_write",
                        &expr_path,
                        Some(id),
                        "output is already written on this route",
                    ));
                }
            }
        }
        for key in ["decide", "ask", "find_tasks"] {
            let Some(node) = step.get(key).and_then(Value::as_object) else {
                continue;
            };
            let node_path = ptr(&location, key);
            if key == "decide" {
                errors.push(diag(
                    "model_budget_unspecified",
                    &node_path,
                    Some(id),
                    "model budget syntax is not specified",
                ));
            }
            if key == "find_tasks" {
                let expression_path = ptr(&node_path, "where");
                let expr = scope::Expression {
                    text: node["where"].as_str().unwrap_or_default(),
                    path: &expression_path,
                    step_id: id,
                    kind: scope::ExpressionKind::Condition,
                };
                if let Err(d) = checked(walker, &expr) {
                    errors.push(d);
                }
            }
            let branches: Vec<(&str, &Value)> = match key {
                "decide" => node["answers"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(name, value)| (name.as_str(), value))
                    .collect(),
                "ask" => node["on_answer"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(name, value)| (name.as_str(), value))
                    .chain(std::iter::once(("on_refused", &node["on_refused"])))
                    .collect(),
                _ => ["none", "one", "several"]
                    .iter()
                    .map(|name| (*name, &node[*name]))
                    .collect(),
            };
            if key == "ask" {
                for option in node["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    if !node["on_answer"]
                        .as_object()
                        .is_some_and(|answers| answers.contains_key(option))
                    {
                        errors.push(diag(
                            "missing_answer",
                            &ptr(&node_path, "on_answer"),
                            Some(id),
                            "option has no answer branch",
                        ));
                    }
                }
            }
            let mut arm_writes = Vec::new();
            for (name, branch) in branches {
                let base = if key == "decide" {
                    ptr(&node_path, "answers")
                } else if key == "ask" && name != "on_refused" {
                    ptr(&node_path, "on_answer")
                } else {
                    node_path.clone()
                };
                let mut arm = writes.clone();
                walk(
                    branch,
                    &ptr(&base, name),
                    walker,
                    ids,
                    &mut arm,
                    output_schemas,
                    errors,
                );
                arm_writes.push(arm);
            }
            if let Some(first) = arm_writes.first() {
                writes.extend(
                    first
                        .iter()
                        .filter(|(k, _)| arm_writes.iter().all(|arm| arm.contains_key(*k)))
                        .map(|(k, v)| (k.clone(), *v)),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests;
