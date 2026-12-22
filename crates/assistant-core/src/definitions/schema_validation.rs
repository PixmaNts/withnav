//! Offline interpreter for the keywords used by the bundled workflow schema.
//! Unknown keywords fail closed; this is not a general-purpose JSON Schema implementation.

use super::shape::Diagnostic;
use serde_json::Value;

const SCHEMA: &str = include_str!("../../schemas/workflow.json");
/// The shapes of a `tool` step whose answer is text, beside the structured one of the workflow
/// schema: each is one more alternative of a step.
const TOOL_STEPS: &str = include_str!("tool_steps.json");
const SOURCE_SCHEMA: &str = include_str!("../../schemas/source.json");

/// Validate a bundled provisional definition schema, chosen by the document's top-level `kind`:
/// `source` documents are closed by the source schema and every other document (including an
/// unknown kind) by the workflow schema, whose kind constant refuses it as before. Root errors use
/// the empty JSON Pointer.
pub fn validate(document: &Value) -> Vec<Diagnostic> {
    let text = match document.get("kind").and_then(Value::as_str) {
        Some("source") => SOURCE_SCHEMA,
        _ => SCHEMA,
    };
    let schema: Value = match serde_json::from_str(text) {
        Ok(schema) => schema,
        Err(_) => return vec![error("", "bundled schema is invalid")],
    };
    let schema = if text == SCHEMA {
        match with_tool_steps(schema) {
            Some(schema) => schema,
            None => return vec![error("", "bundled schema is invalid")],
        }
    } else {
        schema
    };
    let mut errors = Vec::new();
    check(&schema, &schema, document, "", 0, &mut errors);
    errors
}

/// The workflow schema with the [`TOOL_STEPS`] shapes added to the ones a step may take.
fn with_tool_steps(mut schema: Value) -> Option<Value> {
    let shapes: Value = serde_json::from_str(TOOL_STEPS).ok()?;
    let definitions = schema.get_mut("$defs")?.as_object_mut()?;
    for (name, shape) in shapes.as_object()? {
        definitions.insert(name.clone(), shape.clone());
        definitions
            .get_mut("step")?
            .get_mut("oneOf")?
            .as_array_mut()?
            .push(serde_json::json!({"$ref": format!("#/$defs/{name}")}));
    }
    Some(schema)
}

fn error(path: &str, message: &str) -> Diagnostic {
    Diagnostic {
        code: "schema",
        path: path.into(),
        step_id: None,
        message: message.into(),
    }
}

fn pointer(path: &str, part: &str) -> String {
    format!("{path}/{}", part.replace('~', "~0").replace('/', "~1"))
}

fn check(
    root: &Value,
    schema: &Value,
    value: &Value,
    path: &str,
    depth: usize,
    errors: &mut Vec<Diagnostic>,
) {
    if depth > 128 {
        errors.push(error(path, "schema nesting limit exceeded"));
        return;
    }
    let Some(object) = schema.as_object() else {
        errors.push(error(path, "invalid bundled schema"));
        return;
    };
    if object.contains_key("$ref")
        && object.len() > 1
        && object.keys().any(|key| key != "$ref" && key != "$comment")
    {
        errors.push(error(path, "unsupported reference siblings"));
        return;
    }
    const ALLOWED: &[&str] = &[
        "$schema",
        "$comment",
        "$defs",
        "$ref",
        "title",
        "type",
        "additionalProperties",
        "required",
        "properties",
        "const",
        "enum",
        "items",
        "oneOf",
        "not",
        "minLength",
        "minItems",
        "maxItems",
        "uniqueItems",
        "minimum",
        "maximum",
        "minProperties",
    ];
    if object.keys().any(|key| !ALLOWED.contains(&key.as_str())) {
        errors.push(error(path, "unsupported schema keyword"));
        return;
    }
    if let Some(reference) = object.get("$ref") {
        let Some(target) = reference
            .as_str()
            .and_then(|r| r.strip_prefix('#'))
            .and_then(|p| root.pointer(p))
        else {
            errors.push(error(path, "unresolved or external schema reference"));
            return;
        };
        check(root, target, value, path, depth + 1, errors);
    }
    if let Some(kind) = object.get("type").and_then(Value::as_str) {
        let matches = match kind {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_string(),
            "integer" => value.is_i64() || value.is_u64(),
            "number" => value.is_number(),
            "boolean" => value.is_boolean(),
            "null" => value.is_null(),
            _ => false,
        };
        if !matches {
            errors.push(error(path, "value has the wrong type"));
            return;
        }
    }
    if object
        .get("const")
        .is_some_and(|expected| expected != value)
    {
        errors.push(error(path, "value does not match constant"));
    }
    if object
        .get("enum")
        .and_then(Value::as_array)
        .is_some_and(|choices| !choices.contains(value))
    {
        errors.push(error(path, "value is not an allowed choice"));
    }
    if let Some(not) = object.get("not") {
        let mut nested = Vec::new();
        check(root, not, value, path, depth + 1, &mut nested);
        if nested.is_empty() {
            errors.push(error(path, "unsupported construct"));
        }
    }
    if let Some(variants) = object.get("oneOf").and_then(Value::as_array) {
        let count = variants
            .iter()
            .filter(|variant| {
                let mut nested = Vec::new();
                check(root, variant, value, path, depth + 1, &mut nested);
                nested.is_empty()
            })
            .count();
        if count != 1 {
            errors.push(error(path, "value must match exactly one supported shape"));
        }
    }
    if let Some(map) = value.as_object() {
        if object
            .get("minProperties")
            .and_then(Value::as_u64)
            .is_some_and(|n| map.len() < n as usize)
        {
            errors.push(error(path, "object has too few properties"));
        }
        if let Some(required) = object.get("required").and_then(Value::as_array) {
            for key in required.iter().filter_map(Value::as_str) {
                if !map.contains_key(key) {
                    errors.push(error(&pointer(path, key), "required field is missing"));
                }
            }
        }
        let properties = object.get("properties").and_then(Value::as_object);
        for (key, item) in map {
            let child = pointer(path, key);
            if let Some(property) = properties.and_then(|p| p.get(key)) {
                check(root, property, item, &child, depth + 1, errors);
            } else if let Some(additional) = object.get("additionalProperties") {
                if additional == &Value::Bool(false) {
                    errors.push(error(&child, "unknown field"));
                } else if additional.is_object() {
                    check(root, additional, item, &child, depth + 1, errors);
                }
            }
        }
    }
    if let Some(items) = value.as_array() {
        if object
            .get("minItems")
            .and_then(Value::as_u64)
            .is_some_and(|n| items.len() < n as usize)
            || object
                .get("maxItems")
                .and_then(Value::as_u64)
                .is_some_and(|n| items.len() > n as usize)
        {
            errors.push(error(path, "array length outside allowed bounds"));
        }
        if object.get("uniqueItems") == Some(&Value::Bool(true))
            && items
                .iter()
                .enumerate()
                .any(|(i, v)| items[..i].contains(v))
        {
            errors.push(error(path, "array items must be unique"));
        }
        if let Some(item_schema) = object.get("items") {
            for (i, item) in items.iter().enumerate() {
                check(
                    root,
                    item_schema,
                    item,
                    &pointer(path, &i.to_string()),
                    depth + 1,
                    errors,
                );
            }
        }
    }
    if let Some(text) = value.as_str()
        && object
            .get("minLength")
            .and_then(Value::as_u64)
            .is_some_and(|n| text.chars().count() < n as usize)
    {
        errors.push(error(path, "string is too short"));
    }
    if let Some(minimum) = object.get("minimum").and_then(Value::as_f64)
        && value.as_f64().is_some_and(|v| v < minimum)
    {
        errors.push(error(path, "number is below minimum"));
    }
    if let Some(maximum) = object.get("maximum").and_then(Value::as_f64)
        && value.as_f64().is_some_and(|v| v > maximum)
    {
        errors.push(error(path, "number is above maximum"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn schema_rejects_unknown_and_missing_fields() {
        let value = serde_json::json!({"lang":1,"kind":"workflow","id":"w","extra":true});
        let errors = validate(&value);
        assert!(errors.iter().any(|e| e.path == "/extra"));
        assert!(errors.iter().any(|e| e.path == "/steps"));
    }
}
