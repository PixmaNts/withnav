//! A persona's answer held to the `result` its step declares: what the model is told to write,
//! the one object read from what it wrote, and why none fits.

use assistant_core::n0::{schema, value};
use serde_json::{Map, Value};

use crate::ports::tools::declared_result;

/// What the model is told after the step's goal.
pub(crate) fn instruction(declared: &Value) -> String {
    format!("\n\nAnswer with one JSON object and nothing else, matching this schema:\n{declared}")
}

/// Why an answer is not the declared result.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Fault {
    NoObject,
    Several,
    Missing(String),
    Wrong(String, String),
    TooLarge,
}

impl Fault {
    /// For the model, which is asked again.
    pub(crate) fn told(&self) -> String {
        match self {
            Self::NoObject => "it holds no JSON object".into(),
            Self::Several => "it holds several objects that fit: give one".into(),
            Self::Missing(field) => format!("the field \"{field}\" is missing"),
            Self::Wrong(field, kind) => format!("the field \"{field}\" must be {}", kind_en(kind)),
            Self::TooLarge => "the object is too large: give less".into(),
        }
    }

    /// For the owner, on the run's page.
    pub(crate) fn words(&self) -> String {
        match self {
            Self::NoObject => "la réponse ne contient aucun objet JSON".into(),
            Self::Several => "la réponse contient plusieurs objets possibles".into(),
            Self::Missing(field) => format!("il manque « {field} »"),
            Self::Wrong(field, kind) => {
                format!("« {field} » n’est pas {}", kind_fr(kind))
            }
            Self::TooLarge => "la réponse est trop volumineuse".into(),
        }
    }
}

fn kind_en(kind: &str) -> &'static str {
    match kind {
        "array" => "a list, as declared",
        "object" => "an object, as declared",
        "string" => "a text",
        "integer" => "a whole number",
        "number" => "a number",
        "boolean" => "true or false",
        _ => "of the declared type",
    }
}

fn kind_fr(kind: &str) -> &'static str {
    match kind {
        "array" => "la liste déclarée",
        "object" => "l’objet déclaré",
        "string" => "un texte",
        "integer" => "un nombre entier",
        "number" => "un nombre",
        "boolean" => "vrai ou faux",
        _ => "du type déclaré",
    }
}

/// The declared result in `answer`: the answer itself, or the one object among its words (in a
/// code fence or not) that fits.
pub(crate) fn read(answer: &str, declared: &Value, max_bytes: usize) -> Result<Value, Fault> {
    let mut fitting = Vec::new();
    let mut first_fault = None;
    for object in objects(answer) {
        match fit(&object, declared, max_bytes) {
            Ok(result) => fitting.push(result),
            Err(fault) => {
                first_fault.get_or_insert(fault);
            }
        }
    }
    match fitting.len() {
        1 => Ok(fitting.remove(0)),
        0 => Err(first_fault.unwrap_or(Fault::NoObject)),
        _ => Err(Fault::Several),
    }
}

/// The JSON objects written in `text`, none inside another.
fn objects(text: &str) -> Vec<Value> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find('{').map(|at| from + at) {
        let mut values = serde_json::Deserializer::from_str(&text[at..]).into_iter::<Value>();
        match values.next() {
            Some(Ok(value)) => {
                from = at + values.byte_offset();
                found.push(value);
            }
            _ => from = at + 1,
        }
    }
    found
}

/// `object` projected onto the declared fields, the undeclared ones dropped.
fn fit(object: &Value, declared: &Value, max_bytes: usize) -> Result<Value, Fault> {
    let empty = Map::new();
    let properties = declared["properties"].as_object().unwrap_or(&empty);
    let required = declared["required"].as_array();
    for (name, field) in properties {
        let needed = required.is_some_and(|all| all.iter().any(|one| one == name.as_str()));
        let wrong = || {
            let kind = field["type"].as_str().unwrap_or_default();
            Fault::Wrong(name.clone(), kind.to_owned())
        };
        match object.get(name) {
            None if needed => return Err(Fault::Missing(name.clone())),
            None => {}
            Some(given) => {
                let typed = schema::from_schema(field).map_err(|_| wrong())?;
                value::Value::from_json(given, &typed).map_err(|_| wrong())?;
            }
        }
    }
    let whole = || Fault::Wrong("result".into(), "object".into());
    let typed = schema::from_schema(declared).map_err(|_| whole())?;
    let projected = value::Value::from_json(object, &typed)
        .ok()
        .and_then(|value| value.to_json().ok())
        .ok_or_else(whole)?;
    let present = Value::Object(
        properties
            .iter()
            .filter(|(name, _)| projected.get(*name).is_some())
            .map(|(name, field)| (name.clone(), field.clone()))
            .collect(),
    );
    declared_result(object, &present, max_bytes).ok_or(Fault::TooLarge)
}
