//! The list an `ask` step has the owner pick from: computed from the run, checked whole, and frozen
//! into the question with what is shown of each item.

use bosco_core::definitions::workflow::Choose;
use bosco_core::display;
use bosco_core::n0::eval;
use serde_json::{Map, Value, json};

use super::drive::{evaluate_value, value_to_json};
use super::failure::FailureCode;

/// The most items one question offers: what a phone message and its buttons still hold.
pub(crate) const MAX_ITEMS: usize = 20;
/// The most bytes the items of one question may take, serialised, the fields nobody shows included.
const MAX_BYTES: usize = 64 * 1024;
/// A test case named a number the computed list does not have.
pub(crate) const UNLISTED: &str = "choose_fixture_unlisted";

/// A list as frozen with its question: each item whole, what is shown of each, and whether some field
/// is shown nowhere.
pub(super) struct Listed {
    pub items: Vec<Value>,
    pub shown: Vec<Value>,
    pub unshown: bool,
}

/// The items `choose` offers; or why the list cannot be
/// offered. Nothing is cut: a question that shows less than what is chosen would mislead.
pub(super) fn listed(choose: &Choose, env: &eval::Env) -> Result<Listed, FailureCode> {
    let list = evaluate_value(&choose.from, env).and_then(|value| value_to_json(&value));
    let Some(Value::Array(items)) = list else {
        return Err(FailureCode::ChooseUnshowable);
    };
    if items.len() > MAX_ITEMS {
        return Err(FailureCode::ChooseTooMany);
    }
    if items.is_empty() {
        return Ok(Listed {
            items,
            shown: Vec::new(),
            unshown: false,
        });
    }
    let field = |item: &Value, name: &str| -> Option<Value> {
        match &item[name] {
            Value::Null => None,
            Value::String(text) if text.trim().is_empty() => None,
            value => Some(value.clone()),
        }
    };
    let mut shown = Vec::with_capacity(items.len());
    let mut unshown = false;
    for item in &items {
        // A line break in a title would write a numbered line of its own on a phone, and a
        // character that reorders would show another title than the one chosen.
        let title = field(item, &choose.title)
            .filter(|title| title.as_str().is_none_or(|text| text.chars().any(seen)))
            .map(one_line)
            .ok_or(FailureCode::ChooseNoTitle)?;
        let mut entry = Map::from_iter([("title".to_owned(), title)]);
        for (role, name) in choose.shown().skip(1) {
            if let Some(value) = field(item, name) {
                let value = match role {
                    "value" => one_line(value),
                    "text" => readable(value),
                    _ => value,
                };
                entry.insert(role.to_owned(), value);
            }
        }
        let drawn: Vec<&str> = choose
            .shown()
            .filter(|(role, _)| entry.contains_key(*role))
            .map(|(_, name)| name)
            .collect();
        unshown |= item.as_object().is_some_and(|fields| {
            fields.iter().any(|(key, value)| {
                !drawn.contains(&key.as_str())
                    && !value.is_null()
                    && value.as_str().is_none_or(|text| !text.trim().is_empty())
            })
        });
        shown.push(Value::Object(entry));
    }
    if json!(items).to_string().len() > MAX_BYTES {
        return Err(FailureCode::ChooseTooLarge);
    }
    // The bounds and the addresses a display accepts are the ones a question may show.
    let block = json!({"type": "list", "numbered": true, "items": shown});
    display::read(&json!({"title": "-", "summary": "-", "blocks": [block]}))
        .map_err(|_| FailureCode::ChooseUnshowable)?;
    // A number too large to be bound exactly would leave the question without its binding.
    crate::run_questions::digest(&json!(items)).map_err(|_| FailureCode::ChooseUnshowable)?;
    Ok(Listed {
        items,
        shown,
        unshown,
    })
}

/// Whether `c` puts something on the screen.
fn seen(c: char) -> bool {
    !(c.is_whitespace() || c.is_control() || display::invisible(c))
}

fn readable(value: Value) -> Value {
    match value {
        Value::String(text) => Value::String(
            display::visible(&text)
                .chars()
                .map(|c| match c {
                    c if display::invisible(c) => format!("⟨U+{:04X}⟩", u32::from(c)),
                    c => c.to_string(),
                })
                .collect(),
        ),
        other => other,
    }
}

fn one_line(value: Value) -> Value {
    match value {
        Value::String(text) => readable(Value::String(
            text.split_whitespace().collect::<Vec<_>>().join(" "),
        )),
        other => other,
    }
}
