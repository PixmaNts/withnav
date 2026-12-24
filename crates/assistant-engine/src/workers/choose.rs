//! The list an `ask` step has the owner pick from: computed from the run, checked whole, and frozen
//! into the card with what is shown of each item.

use assistant_core::display;
use assistant_core::n0::eval;
use serde_json::{Map, Value, json};

use super::drive::{evaluate_value, value_to_json};

/// The most items one question offers: what a phone message and its buttons still hold.
pub(crate) const MAX_ITEMS: usize = 20;
/// The most bytes the items of one question may take, serialised, the fields nobody shows included.
const MAX_BYTES: usize = 64 * 1024;
/// A test case named a number the computed list does not have.
pub(crate) const UNLISTED: &str = "choose_fixture_unlisted";

/// A list as frozen with its card: each item whole, what is shown of each, and whether some field
/// is shown nowhere.
pub(super) struct Listed {
    pub items: Vec<Value>,
    pub shown: Vec<Value>,
    pub unshown: bool,
}

/// The items `choose` offers; or why the list cannot be
/// offered. Nothing is cut: a question that shows less than what is chosen would mislead.
pub(super) fn listed(choose: &Value, env: &eval::Env) -> Result<Listed, &'static str> {
    let list = evaluate_value(&choose["from"], env).and_then(|value| value_to_json(&value));
    let Some(Value::Array(items)) = list else {
        return Err("choose_unshowable");
    };
    if items.len() > MAX_ITEMS {
        return Err("choose_too_many");
    }
    if items.is_empty() {
        return Ok(Listed {
            items,
            shown: Vec::new(),
            unshown: false,
        });
    }
    let field = |item: &Value, name: &str| -> Option<Value> {
        let value = &item[choose[name].as_str()?];
        match value {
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
        let title = field(item, "title")
            .filter(|title| title.as_str().is_none_or(|text| text.chars().any(seen)))
            .map(one_line)
            .ok_or("choose_no_title")?;
        let mut entry = Map::from_iter([("title".to_owned(), title)]);
        for name in ["text", "value", "url"] {
            if let Some(value) = field(item, name) {
                let value = match name {
                    "value" => one_line(value),
                    "text" => readable(value),
                    _ => value,
                };
                entry.insert(name.to_owned(), value);
            }
        }
        let drawn: Vec<&str> = entry
            .keys()
            .filter_map(|key| choose[key].as_str())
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
        return Err("choose_too_large");
    }
    // The bounds and the addresses a display accepts are the ones a card may show.
    let block = json!({"type": "list", "numbered": true, "items": shown});
    display::read(&json!({"title": "-", "summary": "-", "blocks": [block]}))
        .map_err(|_| "choose_unshowable")?;
    // A number too large to be bound exactly would leave the card without its binding.
    crate::cards::digest(&json!(items)).map_err(|_| "choose_unshowable")?;
    Ok(Listed {
        items,
        shown,
        unshown,
    })
}

/// A character that shows nothing by itself: two titles differing only by one would read alike.
fn invisible(c: char) -> bool {
    matches!(c,
        '\u{00ad}' | '\u{034f}' | '\u{061c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
        | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{feff}' | '\u{ffa0}'
        | '\u{fff9}'..='\u{fffb}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}'
        | '\u{e0000}'..='\u{e007f}'
        // The selectors choose the drawing of the character before them, or do nothing.
        | '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}')
}

/// Whether `c` puts something on the screen.
fn seen(c: char) -> bool {
    !(c.is_whitespace() || c.is_control() || invisible(c))
}

fn readable(value: Value) -> Value {
    match value {
        Value::String(text) => Value::String(
            display::visible(&text)
                .chars()
                .map(|c| match c {
                    c if invisible(c) => format!("⟨U+{:04X}⟩", u32::from(c)),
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
