//! Values an N0 expression reads and computes, decoded from JSON against their declared types.
//!
//! Decoding checks every value against the type the checker assumed: an input that does not match
//! (a string where an int was declared, `1.0` for an integer, a value outside an enum) fails the
//! step before evaluation, instead of reaching an operation the checker proved safe for another
//! type. JSON Schema itself accepts `1.0` as an integer, but CPython's `json` reads it as a float,
//! so `str(x)` and `tasks[x]` would no longer behave as typed.
//!
//! Field access reads data keys only. A Python dictionary would expose its own methods, so
//! `fields.items` returned the bound method instead of the data key in the 2026-12-08 trial; an
//! object here is a plain key map, and an absent key reads as `None`.

use super::diagnostics::{Code, Diagnostic, Span};
use super::schema::Type;
use serde_json::Value as Json;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use time::{Date, OffsetDateTime};

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    None,
    Bool(bool),
    /// CPython integers are unbounded; N0 holds 64 bits and reports an overflow as a step error.
    Int(i64),
    Float(f64),
    Str(String),
    Date(Date),
    DateTime(OffsetDateTime),
    List(Vec<Value>),
    Object(BTreeMap<String, Value>),
}

fn input_error(pointer: &str, message: impl Into<String>) -> Diagnostic {
    let pointer = if pointer.is_empty() { "/" } else { pointer };
    let message = format!("input at `{pointer}`: {}", message.into());
    Diagnostic::new(Code::Input, message, Span::new(0, 0))
}

impl Value {
    /// Decode `json` as a value of type `ty`, or report where it does not match.
    pub fn from_json(json: &Json, ty: &Type) -> Result<Value, Diagnostic> {
        decode(json, ty, String::new())
    }

    /// Encode a computed value. Dates, NaN and infinities have no agreed JSON form yet.
    pub fn to_json(&self) -> Result<Json, Diagnostic> {
        let unsupported = |what: &str| {
            let message = format!("{what} cannot be returned as JSON");
            Diagnostic::new(Code::Unsupported, message, Span::new(0, 0))
        };
        Ok(match self {
            Value::None => Json::Null,
            Value::Bool(b) => Json::Bool(*b),
            Value::Int(n) => Json::from(*n),
            Value::Float(f) => serde_json::Number::from_f64(*f)
                .map(Json::Number)
                .ok_or_else(|| unsupported("NaN or infinity"))?,
            Value::Str(s) => Json::String(s.clone()),
            Value::Date(_) | Value::DateTime(_) => return Err(unsupported("a date")),
            Value::List(items) => {
                Json::Array(items.iter().map(Value::to_json).collect::<Result<_, _>>()?)
            }
            Value::Object(fields) => Json::Object(
                fields
                    .iter()
                    .map(|(k, v)| Ok((k.clone(), v.to_json()?)))
                    .collect::<Result<_, Diagnostic>>()?,
            ),
        })
    }

    /// CPython's `==` for the values N0 compares: ints and floats compare exactly, NaN equals
    /// nothing, and values of different kinds are never equal.
    pub fn py_eq(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::Int(_) | Value::Float(_), Value::Int(_) | Value::Float(_)) => {
                numeric_cmp(self, other) == Some(Ordering::Equal)
            }
            (a, b) => a == b,
        }
    }

    /// CPython's ordering for comparable values; `None` when CPython's `<` is false both ways
    /// (NaN) or would raise (different kinds).
    pub fn py_cmp(&self, other: &Value) -> Option<Ordering> {
        match (self, other) {
            (Value::Int(_) | Value::Float(_), Value::Int(_) | Value::Float(_)) => {
                numeric_cmp(self, other)
            }
            (Value::Str(a), Value::Str(b)) => Some(a.cmp(b)),
            (Value::Date(a), Value::Date(b)) => Some(a.cmp(b)),
            (Value::DateTime(a), Value::DateTime(b)) => Some(a.cmp(b)),
            _ => None,
        }
    }
}

/// Exact comparison of an int and a float, as CPython does it: converting a 64-bit int to a float
/// would round above 2^53 and make `2**53 + 1 == 2.0**53` true.
fn numeric_cmp(a: &Value, b: &Value) -> Option<Ordering> {
    /// 2^63, exactly representable: every float at or above it exceeds every i64.
    const TWO_63: f64 = (1u64 << 63) as f64;
    fn int_float(i: i64, f: f64) -> Option<Ordering> {
        if f.is_nan() {
            return None;
        }
        if f >= TWO_63 {
            return Some(Ordering::Less);
        }
        if f < -TWO_63 {
            return Some(Ordering::Greater);
        }
        let whole = f.trunc();
        // In range, so the conversion is exact.
        let order = i128::from(i).cmp(&(whole as i128));
        Some(order.then_with(|| 0.0f64.partial_cmp(&(f - whole)).unwrap_or(Ordering::Equal)))
    }
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => Some(x.cmp(y)),
        (Value::Float(x), Value::Float(y)) => x.partial_cmp(y),
        (Value::Int(x), Value::Float(y)) => int_float(*x, *y),
        (Value::Float(x), Value::Int(y)) => int_float(*y, *x).map(Ordering::reverse),
        _ => None,
    }
}

fn decode(json: &Json, ty: &Type, pointer: String) -> Result<Value, Diagnostic> {
    // Name the JSON kind, never the value: inputs may be private and diagnostics reach logs and
    // prompts.
    let kind = match json {
        Json::Null => "null",
        Json::Bool(_) => "a boolean",
        Json::Number(n) if n.is_f64() => "a fractional number",
        Json::Number(_) => "an integer",
        Json::String(_) => "a string",
        Json::Array(_) => "an array",
        Json::Object(_) => "an object",
    };
    let mismatch = || input_error(&pointer, format!("expected {}, got {kind}", ty.describe()));
    Ok(match (ty, json) {
        (Type::Optional(_) | Type::None, Json::Null) => Value::None,
        (Type::Optional(inner), _) => decode(json, inner, pointer)?,
        (Type::Bool, Json::Bool(b)) => Value::Bool(*b),
        (Type::Int, Json::Number(n)) => match n.as_i64() {
            Some(i) => Value::Int(i),
            None if n.is_u64() => {
                return Err(input_error(&pointer, "integer exceeds 64 bits"));
            }
            None => return Err(mismatch()),
        },
        (Type::Number, Json::Number(n)) => match n.as_i64() {
            Some(i) => Value::Int(i),
            None if n.is_u64() => {
                return Err(input_error(&pointer, "integer exceeds 64 bits"));
            }
            // An integer text outside 64 bits reaches here already rounded to a float, while
            // CPython's `json` keeps it an exact int: `18446744073709551617` would compare equal
            // to `18446744073709551616`. Integer text and a float of that size cannot be told
            // apart after parsing, so both fail the step.
            None => match n.as_f64() {
                Some(f) if f.abs() >= (1u64 << 63) as f64 => {
                    let message = "a number of magnitude 2^63 or more is not supported";
                    return Err(input_error(&pointer, message));
                }
                Some(f) => Value::Float(f),
                None => return Err(mismatch()),
            },
        },
        (Type::Str, Json::String(s)) => Value::Str(s.clone()),
        (Type::Enum(values), Json::String(s)) if values.contains(s) => Value::Str(s.clone()),
        (Type::List(item), Json::Array(items)) => Value::List(
            items
                .iter()
                .enumerate()
                .map(|(i, v)| decode(v, item, format!("{pointer}/{i}")))
                .collect::<Result<_, _>>()?,
        ),
        (Type::Object(fields), Json::Object(map)) => {
            let mut object = BTreeMap::new();
            for (name, field) in fields {
                let escaped = name.replace('~', "~0").replace('/', "~1");
                let child = format!("{pointer}/{escaped}");
                match map.get(name) {
                    Some(v) => {
                        object.insert(name.clone(), decode(v, field, child)?);
                    }
                    None if matches!(field, Type::Optional(_)) => {}
                    None => return Err(input_error(&child, "required property is absent")),
                }
            }
            Value::Object(object)
        }
        _ => return Err(mismatch()),
    })
}

#[cfg(test)]
mod tests {
    use super::super::schema::from_schema;
    use super::*;
    use serde_json::json;

    #[test]
    fn n0_values_decode_against_declared_types() {
        let ty = from_schema(&json!({
            "type": "object",
            "required": ["n", "items"],
            "properties": {
                "n": {"type": "integer"},
                "x": {"type": "number"},
                "state": {"enum": ["up", "down"]},
                "items": {"type": "array", "items": {"type": ["string", "null"]}},
            }
        }))
        .unwrap();
        let value = Value::from_json(
            &json!({"n": 3, "x": 1.5, "items": ["a", null], "extra": {"ignored": true}}),
            &ty,
        )
        .unwrap();
        let Value::Object(fields) = value else {
            panic!()
        };
        assert_eq!(fields["n"], Value::Int(3));
        assert_eq!(fields["x"], Value::Float(1.5));
        let whole = Value::from_json(&json!({"n": 1, "x": 2, "items": []}), &ty).unwrap();
        assert!(matches!(whole, Value::Object(f) if f["x"] == Value::Int(2)));
        assert!(!fields.contains_key("state") && !fields.contains_key("extra"));
        let items = Value::List(vec![Value::Str("a".into()), Value::None]);
        assert_eq!(fields["items"], items);
        for (input, at) in [
            (json!({"n": 1.0, "items": []}), "/n"),
            (json!({"n": "1", "items": []}), "/n"),
            (json!({"n": 18446744073709551615u64, "items": []}), "/n"),
            (json!({"items": []}), "/n"),
            (json!({"n": 1, "items": [1]}), "/items/0"),
            (json!({"n": 1, "items": [], "state": "dwon"}), "/state"),
            (json!({"n": 1, "items": [], "x": "1"}), "/x"),
            (json!({"n": 1, "items": [], "x": 1e300}), "/x"),
            (
                json!({"n": 1, "items": [], "x": 18446744073709551617.0}),
                "/x",
            ),
            (json!({"n": "private text", "items": []}), "/n"),
        ] {
            let diagnostic = Value::from_json(&input, &ty).expect_err(&input.to_string());
            assert!(!diagnostic.message.contains("private"), "{diagnostic}");
            assert_eq!(diagnostic.code, Code::Input, "{input}");
            let expected = format!("input at `{at}`: ");
            assert!(
                diagnostic.message.starts_with(&expected),
                "{input}: {diagnostic}"
            );
        }
    }

    #[test]
    fn n0_values_compare_as_cpython() {
        let (int, float) = (Value::Int, Value::Float);
        let big = 9_007_199_254_740_993; // 2**53 + 1, not representable as a float
        assert!(!int(big).py_eq(&float(9_007_199_254_740_992.0)));
        assert_eq!(
            int(big).py_cmp(&float(9_007_199_254_740_992.0)),
            Some(Ordering::Greater)
        );
        assert!(int(1).py_eq(&float(1.0)) && float(-0.0).py_eq(&int(0)));
        assert_eq!(int(2).py_cmp(&float(2.5)), Some(Ordering::Less));
        assert_eq!(int(-3).py_cmp(&float(-2.5)), Some(Ordering::Less));
        assert_eq!(
            int(i64::MAX).py_cmp(&float((1u64 << 63) as f64)),
            Some(Ordering::Less)
        );
        assert_eq!(
            int(i64::MIN).py_cmp(&float(i64::MIN as f64)),
            Some(Ordering::Equal)
        );
        assert_eq!(int(0).py_cmp(&float(f64::INFINITY)), Some(Ordering::Less));
        assert_eq!(float(f64::NAN).py_cmp(&float(f64::NAN)), None);
        assert!(!float(f64::NAN).py_eq(&float(f64::NAN)));
        assert!(!Value::Str("1".into()).py_eq(&int(1)));
        assert_eq!(
            Value::Str("é".into()).py_cmp(&Value::Str("z".into())),
            Some(Ordering::Greater)
        );
        assert!(Value::Float(f64::NAN).to_json().is_err());
    }
}
