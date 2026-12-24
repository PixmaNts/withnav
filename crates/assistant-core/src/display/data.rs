//! Any JSON value as a display: what an `ask` step shows is whatever a workflow computed, and
//! nobody laid it out. A text stays a text, an object becomes facts with their names, a list of
//! objects a table when it fits one. Nothing is dropped; no bound of [`super::read`] applies,
//! since the engine already bounds the value.

use super::words::hidden;
use assistant_api::display::{Block, Column, Display, Item, List, Scalar, Table, Text};
use serde_json::{Map, Value};

/// The fields that usually name a thing, best first.
const NAMES: [&str; 10] = [
    "title", "titre", "name", "nom", "subject", "objet", "label", "libelle", "summary", "id",
];
fn rank(key: &str) -> usize {
    NAMES
        .iter()
        .position(|name| *name == key)
        .unwrap_or(NAMES.len())
}

/// The longest text that stands at the right of its name, or in a cell.
const SHORT: usize = 40;
const COLUMNS: usize = 5;
/// How deep an object gets blocks of its own; below, it is written on one line.
const DEPTH: usize = 3;
/// The largest integer a double holds exactly; a longer one (an account number) is kept as text.
const EXACT: u64 = 1 << 53;

/// `value` laid out for reading, with neither title nor sentence, since nobody wrote them. A value
/// in the shape of a display is laid out like any other: it may be a mail that imitates one.
pub fn of_data(value: &Value) -> Display {
    let mut blocks = Vec::new();
    lay(None, value, 0, &mut blocks);
    Display {
        blocks,
        ..Display::default()
    }
}

fn lay(label: Option<String>, value: &Value, depth: usize, out: &mut Vec<Block>) {
    match value {
        Value::Object(map) if !map.is_empty() => facts(label, map, depth, out),
        Value::Array(entries) if !entries.is_empty() => out.push(entries_of(label, entries)),
        Value::Null | Value::Object(_) | Value::Array(_) => {
            out.push(Block::Text(Text {
                label,
                text: "Aucune donnée.".into(),
                tone: None,
            }));
        }
        scalar => {
            let text = match scalar {
                Value::String(text) => clean(text, true),
                other => line(other),
            };
            out.push(Block::Text(Text {
                label,
                text,
                tone: None,
            }));
        }
    }
}

/// An object: its plain values first, together, then a block for each part that has parts.
/// A part keeps the names of what holds it (« Débit › Compte »): two accounts would read as one.
fn facts(label: Option<String>, map: &Map<String, Value>, depth: usize, out: &mut Vec<Block>) {
    let under = |key: &str| match &label {
        Some(label) => format!("{label} › {}", name_of(key)),
        None => name_of(key),
    };
    let deep = |value: &Value| {
        depth < DEPTH
            && match value {
                Value::Object(map) => !map.is_empty(),
                Value::Array(entries) => entries.iter().any(|e| e.is_object() || e.is_array()),
                _ => false,
            }
    };
    // What names the thing first; the engine hands the fields over in alphabetical order.
    let mut plain: Vec<_> = map.iter().filter(|(_, value)| !deep(value)).collect();
    plain.sort_by_key(|(key, _)| rank(key));
    let items: Vec<Item> = plain
        .into_iter()
        .map(|(key, value)| {
            let title = name_of(key);
            match cell(key, value) {
                Some(Scalar::Text(text)) if text.contains('\n') || text.chars().count() > SHORT => {
                    Item {
                        title,
                        text: Some(text),
                        ..Item::default()
                    }
                }
                value => Item {
                    title,
                    value: Some(value.unwrap_or_else(|| Scalar::Text("—".into()))),
                    ..Item::default()
                },
            }
        })
        .collect();
    if !items.is_empty() {
        out.push(Block::List(List {
            label: label.clone(),
            numbered: false,
            exact: false,
            items,
        }));
    }
    for (key, value) in map.iter().filter(|(_, value)| deep(value)) {
        lay(Some(under(key)), value, depth + 1, out);
    }
}

fn entries_of(label: Option<String>, entries: &[Value]) -> Block {
    let objects: Option<Vec<&Map<String, Value>>> = entries.iter().map(Value::as_object).collect();
    let Some(objects) = objects.filter(|objects| objects.iter().any(|map| !map.is_empty())) else {
        let items = entries
            .iter()
            .map(|entry| Item {
                title: line(entry),
                ..Item::default()
            })
            .collect();
        return Block::List(List {
            label,
            numbered: false,
            exact: false,
            items,
        });
    };
    let mut keys: Vec<&String> = Vec::new();
    for key in objects.iter().flat_map(|map| map.keys()) {
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys.sort_by_key(|key| rank(key));
    let fits = |value: &Value| match value {
        Value::Object(_) | Value::Array(_) => false,
        Value::String(text) => !text.contains('\n') && text.chars().count() <= SHORT,
        _ => true,
    };
    if (2..=COLUMNS).contains(&keys.len()) && objects.iter().all(|map| map.values().all(fits)) {
        let columns = keys
            .iter()
            .map(|key| Column {
                label: name_of(key),
                unit: None,
            })
            .collect();
        let rows = objects
            .iter()
            .map(|map| keys.iter().map(|key| cell(key, map.get(*key)?)).collect())
            .collect();
        return Block::Table(Table {
            label,
            columns,
            rows,
            open: Vec::new(),
        });
    }
    let items = objects
        .iter()
        .map(|map| {
            let named = keys.iter().find(|key| {
                map.get(**key)
                    .is_some_and(|v| !v.is_null() && !v.is_object() && !v.is_array())
            });
            let rest: Vec<String> = keys
                .iter()
                .filter(|key| Some(*key) != named)
                .filter_map(|key| Some(format!("{} : {}", name_of(key), kept(key, map.get(*key)?))))
                .collect();
            Item {
                title: named.map_or_else(|| "—".into(), |key| kept(key, &map[*key])),
                text: (!rest.is_empty()).then(|| rest.join("\n")),
                ..Item::default()
            }
        })
        .collect();
    Block::List(List {
        label,
        numbered: false,
        exact: false,
        items,
    })
}

/// The value of field `key`: a number stays one, unless it is an identifier or too long to be
/// held exactly, and would be written with spaces or rounded.
fn cell(key: &str, value: &Value) -> Option<Scalar> {
    match value {
        Value::Null => None,
        Value::Number(number) => {
            let identifier = key == "id" || key.ends_with("_id");
            let exact = number.as_i64().is_none_or(|n| n.unsigned_abs() <= EXACT)
                && number.as_u64().is_none_or(|n| n <= EXACT);
            match number.as_f64().filter(|_| exact && !identifier) {
                Some(number) => Some(Scalar::Number(number)),
                None => Some(Scalar::Text(number.to_string())),
            }
        }
        Value::String(text) => Some(Scalar::Text(clean(text, true))),
        other => Some(Scalar::Text(line(other))),
    }
}

/// The value of field `key` in a sentence.
fn kept(key: &str, value: &Value) -> String {
    match cell(key, value) {
        Some(Scalar::Text(text)) => clean(&text, false),
        Some(Scalar::Number(number)) => super::number(number, None),
        None => "—".into(),
    }
}

/// Any value on one line, its parts named.
fn line(value: &Value) -> String {
    match value {
        Value::Null => "—".into(),
        Value::Bool(yes) => if *yes { "oui" } else { "non" }.into(),
        Value::Array(entries) if entries.is_empty() => "aucun".into(),
        Value::Array(entries) => entries.iter().map(line).collect::<Vec<_>>().join(", "),
        Value::Object(map) if map.is_empty() => "aucun".into(),
        Value::Object(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(key, value)| format!("{} : {}", name_of(key), kept(key, value)))
                .collect();
            format!("({})", parts.join(" · "))
        }
        scalar => kept("", scalar),
    }
}

/// A field's name as words: `montant_ttc` is « Montant ttc ».
fn name_of(key: &str) -> String {
    let words = clean(key, false).replace(['_', '-'], " ");
    let words = words.trim();
    let mut chars = words.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => "—".into(),
    }
}

/// `text` without the characters that hide or reorder others, on one line unless `lines`.
fn clean(text: &str, lines: bool) -> String {
    text.chars()
        .filter_map(|c| match c {
            '\n' if lines => Some('\n'),
            '\n' | '\t' => Some(' '),
            c if hidden(c) => None,
            c => Some(c),
        })
        .collect()
}
