//! Declared types of the values an N0 expression reads, built from the JSON Schema subset of
//! definitions: object, array, string, integer, number, boolean, enum and nullable, no `oneOf`.
//!
//! A schema keyword that changes which values are valid but is not in the subset is refused
//! rather than ignored: ignoring it would let the checker assume a type the value may not have.
//! Nullable is written as JSON Schema writes it, `"type": ["string", "null"]` or a `null` enum
//! member; the OpenAPI `nullable` keyword is not JSON Schema and is refused.

use super::diagnostics::{Code, Diagnostic, Span};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// Nesting bound for schemas, so a hostile definition cannot drive unbounded recursion.
pub(crate) const MAX_SCHEMA_DEPTH: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Type {
    None,
    Bool,
    Int,
    /// JSON `number`: an integer or a float at run time.
    Number,
    Str,
    /// A string restricted to these values.
    Enum(Vec<String>),
    /// What `dates.day` returns: a local calendar day.
    Date,
    /// An aware date and time; the type of `now`.
    DateTime,
    List(Box<Type>),
    Object(BTreeMap<String, Type>),
    /// May be `None`: nullable, or an object property outside `required`. An absent property
    /// reads as `None` (technical specification 05 §1.3 guards absence with `is not None`).
    Optional(Box<Type>),
}

impl Type {
    pub(crate) fn optional(self) -> Type {
        match self {
            Type::Optional(_) | Type::None => self,
            other => Type::Optional(Box::new(other)),
        }
    }

    /// Short name for diagnostics.
    pub(crate) fn describe(&self) -> String {
        match self {
            Type::None => "None".into(),
            Type::Bool => "bool".into(),
            Type::Int => "int".into(),
            Type::Number => "number".into(),
            Type::Str => "str".into(),
            Type::Enum(values) => format!("one of {values:?}"),
            Type::Date => "date".into(),
            Type::DateTime => "datetime".into(),
            Type::List(item) => format!("list of {}", item.describe()),
            Type::Object(_) => "object".into(),
            Type::Optional(inner) => format!("{} or None", inner.describe()),
        }
    }
}

/// Keywords that describe a value without restricting it further than the subset tracks; the
/// checker may ignore them. `additionalProperties` is listed because the checker refuses every
/// undeclared field anyway.
const ANNOTATIONS: &[&str] = &[
    "title",
    "description",
    "default",
    "examples",
    "format",
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "minLength",
    "maxLength",
    "pattern",
    "minItems",
    "maxItems",
    "additionalProperties",
];

/// Convert a schema to the type the checker reasons with.
pub fn from_schema(schema: &Value) -> Result<Type, Diagnostic> {
    convert(schema, String::new(), 0)
}

/// The pointer goes in the message: `Diagnostic::at` later sets the definition path, which
/// would overwrite it.
fn fail(pointer: &str, message: impl Into<String>) -> Diagnostic {
    let pointer = if pointer.is_empty() { "/" } else { pointer };
    let message = format!("schema at `{pointer}`: {}", message.into());
    Diagnostic::new(Code::Schema, message, Span::new(0, 0))
}

/// Every entry must be a string: silently dropping `5` from `"type": ["string", 5]` would accept
/// a schema that means something else.
fn strings<'a>(items: &'a [Value], pointer: &str, what: &str) -> Result<Vec<&'a str>, Diagnostic> {
    items
        .iter()
        .map(|item| {
            item.as_str()
                .ok_or_else(|| fail(pointer, format!("{what} must be strings")))
        })
        .collect()
}

fn convert(schema: &Value, pointer: String, depth: usize) -> Result<Type, Diagnostic> {
    if depth > MAX_SCHEMA_DEPTH {
        let message = format!("schema nests deeper than {MAX_SCHEMA_DEPTH} levels");
        return Err(fail(&pointer, message));
    }
    let object = schema
        .as_object()
        .ok_or_else(|| fail(&pointer, "a schema must be an object"))?;
    const STRUCTURE: &[&str] = &["type", "properties", "required", "items", "enum"];
    if let Some(key) = object
        .keys()
        .find(|k| !STRUCTURE.contains(&k.as_str()) && !ANNOTATIONS.contains(&k.as_str()))
    {
        let message = format!("schema keyword `{key}` is outside the supported subset");
        return Err(fail(&pointer, message));
    }
    if let Some(values) = object.get("enum") {
        return enumeration(values, object, &pointer);
    }
    let names: Vec<&str> = match object.get("type") {
        Some(Value::String(name)) => vec![name.as_str()],
        Some(Value::Array(items)) => strings(items, &pointer, "`type` entries")?,
        _ => return Err(fail(&pointer, "`type` must name the value's type")),
    };
    let nullable = names.contains(&"null");
    let concrete: Vec<&str> = names.iter().copied().filter(|n| *n != "null").collect();
    let [name] = concrete[..] else {
        let message = "`type` must name one type, optionally with \"null\"";
        return Err(fail(&pointer, message));
    };
    let ty = match name {
        "string" => Type::Str,
        "integer" => Type::Int,
        "number" => Type::Number,
        "boolean" => Type::Bool,
        "array" => {
            let items = object
                .get("items")
                .ok_or_else(|| fail(&pointer, "an array schema needs `items`"))?;
            let item = convert(items, format!("{pointer}/items"), depth + 1)?;
            Type::List(Box::new(item))
        }
        "object" => properties(object, &pointer, depth)?,
        other => return Err(fail(&pointer, format!("unsupported type `{other}`"))),
    };
    Ok(if nullable { ty.optional() } else { ty })
}

fn properties(
    object: &Map<String, Value>,
    pointer: &str,
    depth: usize,
) -> Result<Type, Diagnostic> {
    let empty = Map::new();
    let declared = match object.get("properties") {
        None => &empty,
        Some(Value::Object(declared)) => declared,
        Some(_) => return Err(fail(pointer, "`properties` must be an object")),
    };
    let required: Vec<&str> = match object.get("required") {
        None => Vec::new(),
        Some(Value::Array(names)) => strings(names, pointer, "`required` entries")?,
        Some(_) => return Err(fail(pointer, "`required` must be a list of names")),
    };
    if let Some(name) = required.iter().find(|n| !declared.contains_key(**n)) {
        return Err(fail(
            pointer,
            format!("required property `{name}` is not declared"),
        ));
    }
    let mut fields = BTreeMap::new();
    for (name, schema) in declared {
        let escaped = name.replace('~', "~0").replace('/', "~1");
        let ty = convert(schema, format!("{pointer}/properties/{escaped}"), depth + 1)?;
        let ty = if required.contains(&name.as_str()) {
            ty
        } else {
            ty.optional()
        };
        fields.insert(name.clone(), ty);
    }
    Ok(Type::Object(fields))
}

/// A string enum, optionally with `null`. Other enums are refused: the subset compares an enum
/// with string literals only.
fn enumeration(
    values: &Value,
    object: &Map<String, Value>,
    pointer: &str,
) -> Result<Type, Diagnostic> {
    let message = "`enum` must list strings, optionally with null";
    let values = values
        .as_array()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| fail(pointer, message))?;
    let mut strings = Vec::new();
    let mut nullable = false;
    for value in values {
        match value {
            Value::String(s) => strings.push(s.clone()),
            Value::Null => nullable = true,
            _ => return Err(fail(pointer, message)),
        }
    }
    let typed = match object.get("type") {
        None => true,
        Some(Value::String(t)) => t == "string",
        Some(Value::Array(t)) => t
            .iter()
            .all(|t| matches!(t.as_str(), Some("string" | "null"))),
        Some(_) => false,
    };
    if strings.is_empty() || !typed {
        return Err(fail(pointer, message));
    }
    let ty = Type::Enum(strings);
    Ok(if nullable { ty.optional() } else { ty })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::n0::diagnostics::Code;
    use std::collections::BTreeMap;

    use serde_json::json;

    #[test]
    fn n0_schema_subset_to_types() {
        let schema = json!({
            "type": "object",
            "required": ["amount", "items", "state"],
            "properties": {
                "amount": {"type": ["integer", "null"], "minimum": 0},
                "supplier": {"type": "string", "description": "who sent it"},
                "items": {"type": "array", "items": {"type": "object", "properties": {}}},
                "state": {"enum": ["up", "down"]},
                "ratio": {"type": "number"},
                "paid": {"type": "boolean"},
            }
        });
        let Type::Object(fields) = from_schema(&schema).unwrap() else {
            panic!("object expected");
        };
        assert_eq!(fields["amount"], Type::Optional(Box::new(Type::Int)));
        assert_eq!(fields["supplier"], Type::Optional(Box::new(Type::Str)));
        let empty = Type::Object(BTreeMap::new());
        assert_eq!(fields["items"], Type::List(Box::new(empty)));
        assert_eq!(
            fields["state"],
            Type::Enum(vec!["up".into(), "down".into()])
        );
        assert_eq!(fields["ratio"], Type::Number.optional());
        assert_eq!(fields["paid"], Type::Bool.optional());
    }

    #[test]
    fn n0_schema_outside_subset_refused_with_pointer() {
        for (schema, pointer) in [
            (json!({"oneOf": []}), ""),
            (json!({"type": "string", "nullable": true}), ""),
            (json!({"type": ["string", "integer"]}), ""),
            (json!({"type": "array"}), ""),
            (json!({"enum": [1, 2]}), ""),
            (json!({"type": "integer", "enum": ["a"]}), ""),
            (json!({"type": "object", "required": ["x"]}), ""),
            (
                json!({"type": "object", "properties": {"a": {"$ref": "#"}}}),
                "/properties/a",
            ),
            (
                json!({"type": "array", "items": {"type": "null"}}),
                "/items",
            ),
            (json!({"type": ["string", 5]}), ""),
            (
                json!({"type": "object", "properties": {}, "required": [1]}),
                "",
            ),
            (
                json!({"type": "object", "properties": {"a/b": {"type": "x"}}}),
                "/properties/a~1b",
            ),
        ] {
            let diagnostic = from_schema(&schema).expect_err(&schema.to_string());
            assert_eq!(diagnostic.code, Code::Schema, "{schema}");
            let pointer = if pointer.is_empty() { "/" } else { pointer };
            let expected = format!("schema at `{pointer}`: ");
            assert!(
                diagnostic.message.starts_with(&expected),
                "{schema}: {diagnostic}"
            );
        }
        let mut deep = json!({"type": "string"});
        for _ in 0..MAX_SCHEMA_DEPTH {
            deep = json!({"type": "array", "items": deep});
        }
        from_schema(&deep).expect("exactly at the depth bound");
        let over = json!({"type": "array", "items": deep});
        assert!(from_schema(&over).is_err());
    }
}
