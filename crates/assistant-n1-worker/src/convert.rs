//! Conversion between JSON and the interpreter's values.
//!
//! The interpreter has its own value model, and only part of it has a JSON spelling. The converter
//! is deliberately small and total: anything without a JSON counterpart is refused with a message
//! naming the Python type, never stringified into the reply. Refusing a set or a `bytes` is what
//! keeps the reply's bytes a function of the program's output rather than of hash seeding or of a
//! `repr` that could be made to say anything.

use monty_types::{MontyObject, ObjectRef};
use serde_json::{Number, Value, value::Map};

/// Deepest value the converter walks, on either side.
///
/// Beyond this the converter would recurse on a value the sandbox built, and a deep enough one
/// would overflow the worker's stack. Refusing is bounded work; walking is not.
pub const MAX_DEPTH: usize = 64;

/// Builds the interpreter value bound to `source`.
///
/// # Errors
/// A JSON number that no interpreter value represents: an integer outside the 64-bit range, or a
/// float that is not finite.
pub fn json_to_monty(value: &Value) -> Result<MontyObject, String> {
    json_to_monty_at(value, 0)
}

fn json_to_monty_at(value: &Value, depth: usize) -> Result<MontyObject, String> {
    if depth > MAX_DEPTH {
        return Err(format!("source is nested deeper than {MAX_DEPTH} levels"));
    }
    Ok(match value {
        Value::Null => MontyObject::none(),
        Value::Bool(flag) => MontyObject::bool(*flag),
        Value::Number(number) => number_to_monty(number)?,
        Value::String(text) => MontyObject::string(text.clone()),
        Value::Array(items) => MontyObject::list(
            items
                .iter()
                .map(|item| json_to_monty_at(item, depth + 1))
                .collect::<Result<Vec<_>, _>>()?,
        ),
        Value::Object(entries) => MontyObject::dict(
            entries
                .iter()
                .map(|(key, item)| {
                    Ok((
                        MontyObject::string(key.clone()),
                        json_to_monty_at(item, depth + 1)?,
                    ))
                })
                .collect::<Result<Vec<_>, String>>()?,
        ),
    })
}

fn number_to_monty(number: &Number) -> Result<MontyObject, String> {
    if let Some(integer) = number.as_i64() {
        return Ok(MontyObject::int(integer));
    }
    if let Some(unsigned) = number.as_u64() {
        let integer = i64::try_from(unsigned)
            .map_err(|_| format!("source integer {unsigned} does not fit in 64 bits"))?;
        return Ok(MontyObject::int(integer));
    }
    number
        .as_f64()
        .filter(|float| float.is_finite())
        .map(MontyObject::float)
        .ok_or_else(|| format!("source number {number} is not a finite float"))
}

/// Spells one interpreter value as JSON.
///
/// # Errors
/// A value with no JSON counterpart: `set`, `bytes`, `decimal`, a class instance, an integer wider
/// than 64 bits, a non-string dict key, a non-finite float, or nesting deeper than [`MAX_DEPTH`].
pub fn monty_to_json(value: &MontyObject) -> Result<Value, String> {
    object_to_json(value.as_ref(), 0)
}

pub(crate) fn object_to_json(value: ObjectRef<'_>, depth: usize) -> Result<Value, String> {
    if depth > MAX_DEPTH {
        return Err(format!("result is nested deeper than {MAX_DEPTH} levels"));
    }
    let type_name = value.type_name();
    match type_name {
        "NoneType" => Ok(Value::Null),
        "bool" => value
            .as_bool()
            .map(Value::Bool)
            .ok_or_else(|| "bool result could not be read".to_owned()),
        "int" => match value.as_int() {
            Some(integer) => Ok(Value::from(integer)),
            None => {
                Err("int result does not fit in 64 bits, so it has no JSON spelling".to_owned())
            }
        },
        "float" => {
            let float = value
                .as_float()
                .ok_or_else(|| "float result could not be read".to_owned())?;
            Number::from_f64(float)
                .map(Value::Number)
                .ok_or_else(|| format!("float result {float} is not a finite JSON number"))
        }
        "str" => value
            .as_str()
            .map(|text| Value::String(text.to_owned()))
            .ok_or_else(|| "str result could not be read".to_owned()),
        "list" | "tuple" => {
            let items = value
                .items()
                .ok_or_else(|| format!("{type_name} result could not be read"))?;
            items
                .into_iter()
                .map(|item| object_to_json(item, depth + 1))
                .collect::<Result<Vec<_>, _>>()
                .map(Value::Array)
        }
        "dict" => {
            let pairs = value
                .pairs()
                .ok_or_else(|| "dict result could not be read".to_owned())?;
            let mut entries = Map::new();
            for (key, item) in pairs {
                let Some(key) = key.as_str() else {
                    return Err(format!(
                        "dict key of type {} has no JSON spelling; JSON object keys are strings",
                        key.type_name()
                    ));
                };
                entries.insert(key.to_owned(), object_to_json(item, depth + 1)?);
            }
            Ok(Value::Object(entries))
        }
        other => Err(format!(
            "value of type {other} has no JSON spelling; return str, int, float, bool, None, list, tuple or dict"
        )),
    }
}
