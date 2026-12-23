//! The inputs of a view or a tool: their types, and reading the values given for them.

use assistant_api::extension::Field;
use serde_json::{Map, Value, json};

/// The words an author writes for a type, beside a fixed list of choices.
const TYPES: [(&str, Kind); 8] = [
    ("string", Kind::String),
    ("text", Kind::Text),
    ("number", Kind::Number),
    ("integer", Kind::Integer),
    ("boolean", Kind::Boolean),
    ("date", Kind::Date),
    ("money", Kind::Money),
    ("file", Kind::File),
];

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    String,
    /// Several lines.
    Text,
    Number,
    Integer,
    Boolean,
    /// `2026-12-23`.
    Date,
    /// The owner types euros, the program gets whole cents: a sum of floats lies by a cent.
    Money,
    /// One file the owner gave: `{"name", "text"}`, or for one that is no text
    /// `{"name", "size", "type", "ref"}`, the reference being the host's for one call.
    File,
    Choice(Vec<String>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Input {
    pub name: String,
    pub label: Option<String>,
    pub kind: Kind,
    pub optional: bool,
}

impl Input {
    /// The type written in the manifest: `"date?"` or `["balcon", "salon"]`.
    pub(super) fn read(name: &str, value: &toml::Value, label: Option<&str>) -> Option<Self> {
        let (kind, optional) = match value {
            toml::Value::String(word) => {
                let bare = word.trim_end_matches('?');
                let kind = TYPES.iter().find(|(known, _)| *known == bare)?.1.clone();
                (kind, bare.len() < word.len())
            }
            toml::Value::Array(choices) => {
                let choices: Vec<String> = choices
                    .iter()
                    .map(|choice| choice.as_str().map(str::to_owned))
                    .collect::<Option<_>>()?;
                (!choices.is_empty()).then_some((Kind::Choice(choices), false))?
            }
            _ => return None,
        };
        Some(Self {
            name: name.to_owned(),
            label: label.map(str::to_owned),
            kind,
            optional,
        })
    }

    pub(super) fn types() -> String {
        TYPES.map(|(name, _)| name).join(", ")
    }

    pub fn field(&self) -> Field {
        let (kind, choices) = match &self.kind {
            Kind::Choice(choices) => ("choice", choices.clone()),
            kind => (
                TYPES
                    .iter()
                    .find(|(_, known)| known == kind)
                    .map_or("string", |(name, _)| *name),
                Vec::new(),
            ),
        };
        Field {
            name: self.name.clone(),
            label: self.label.clone().unwrap_or_else(|| self.name.clone()),
            kind: kind.to_owned(),
            choices,
            optional: self.optional,
        }
    }

    /// Why `value` is not one this input takes.
    fn refusal(&self, value: &Value) -> Option<String> {
        let text = value.as_str();
        let good = match &self.kind {
            Kind::String | Kind::Text => text.is_some(),
            Kind::Number => value.is_number(),
            Kind::Integer | Kind::Money => value.is_i64(),
            Kind::Boolean => value.is_boolean(),
            Kind::Date => text
                .is_some_and(|text| text.len() == 10 && text.parse::<jiff::civil::Date>().is_ok()),
            Kind::File => {
                value["name"].is_string()
                    && (value["text"].is_string()
                        || value["ref"].is_string() && value["size"].is_u64())
            }
            Kind::Choice(choices) => text.is_some_and(|text| choices.iter().any(|c| c == text)),
        };
        if good {
            return None;
        }
        let wants = match &self.kind {
            Kind::String | Kind::Text => "text".to_owned(),
            Kind::Number => "a number".to_owned(),
            Kind::Integer => "a whole number".to_owned(),
            Kind::Money => "a whole number of cents".to_owned(),
            Kind::Boolean => "true or false".to_owned(),
            Kind::Date => "a date such as \"2026-12-23\"".to_owned(),
            Kind::File => "a file the owner gave".to_owned(),
            Kind::Choice(choices) => format!("one of {}", choices.join(", ")),
        };
        let mut shown = value.to_string();
        if shown.chars().count() > 80 {
            shown = shown.chars().take(80).chain(['…']).collect();
        }
        Some(format!("{} must be {wants}, not {shown}", self.name))
    }
}

/// The arguments of one call: every declared input, an optional one left out being `null`, or
/// everything that is wrong with what was given.
pub fn arguments(inputs: &[Input], given: &Map<String, Value>) -> Result<Value, Vec<String>> {
    let mut faults: Vec<String> = given
        .keys()
        .filter(|name| !inputs.iter().any(|input| input.name == **name))
        .map(|name| {
            let known: Vec<&str> = inputs.iter().map(|input| input.name.as_str()).collect();
            format!(
                "\"{name}\" is not an input; they are {}",
                if known.is_empty() {
                    "none".to_owned()
                } else {
                    known.join(", ")
                }
            )
        })
        .collect();
    let mut out = Map::new();
    for input in inputs {
        let value = given.get(&input.name).unwrap_or(&Value::Null);
        if value.is_null() || (value == "" && input.optional) {
            if !input.optional {
                faults.push(format!("{} is missing", input.name));
            }
            out.insert(input.name.clone(), Value::Null);
            continue;
        }
        if let Some(fault) = input.refusal(value) {
            faults.push(fault);
        }
        out.insert(input.name.clone(), value.clone());
    }
    if faults.is_empty() {
        Ok(json!(out))
    } else {
        Err(faults)
    }
}
