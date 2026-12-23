//! Values Bosco takes itself from an answer it holds, instead of having a model copy them.
//!
//! An author names an answer read for this request and where its values are in it (`from`); the
//! block then carries what the answer holds. A path is the names of the fields joined by dots,
//! with a number for a place in a list; `@key` and `@value` are an entry of an object and its
//! name. Nothing is computed beyond that: no sum, no average, since a figure Bosco signs must be
//! one the reader can find in the source.

use super::limits as max;
use super::words::hidden;
use assistant_api::display::Display;
use assistant_api::web::Diagnostic;
use serde_json::{Map, Value, json};

/// An answer read for this request.
pub struct Read<'a> {
    /// How the author names it: its tool, then `#1`, `#2`… when that tool was called more than once.
    pub name: &'a str,
    /// What it holds; `None` for a text, which has no path.
    pub value: Option<&'a Value>,
}

/// A display with the values Bosco took, and for each block the read they come from.
#[derive(Clone, Debug, PartialEq)]
pub struct Filled {
    pub display: Display,
    pub reads: Vec<Option<String>>,
}

/// The fields of `from`, by kind of block: the ones it needs, then the ones it may have.
const ROWS: [&str; 4] = ["read", "rows", "first", "last"];
const KEY: &str = "@key";
const VALUE: &str = "@value";
/// Outside text the engine marked itself ([`crate::definitions::origin`] and the engine's tools).
const QUOTED: &str = "quoted_outside_text";
const MISSING: &str = "—";

/// Read a display whose blocks may take their values from `reads`, or every problem found.
pub fn fill(authored: &Value, reads: &[Read]) -> Result<Filled, Vec<Diagnostic>> {
    let mut display = authored.clone();
    let mut taken = Vec::new();
    let mut faults = Faults(Vec::new());
    let blocks = display.get_mut("blocks").and_then(Value::as_array_mut);
    for (index, block) in blocks.into_iter().flatten().enumerate() {
        let path = format!("blocks[{index}]");
        let from = block
            .as_object_mut()
            .and_then(|block| block.remove("from"))
            .filter(|from| !from.is_null());
        taken.push(from.and_then(|from| faults.block(block, &from, &path, reads)));
    }
    if !faults.0.is_empty() {
        return Err(faults.0);
    }
    Ok(Filled {
        display: super::read(&display)?,
        reads: taken,
    })
}

struct Faults(Vec<Diagnostic>);

/// Where a block's rows are, and which of them it takes.
struct Rows<'a> {
    entries: Vec<(String, &'a Value)>,
}

impl Faults {
    fn say(&mut self, path: String, message: impl Into<String>) {
        self.0.push(Diagnostic {
            code: "from_refused".into(),
            path,
            step_id: None,
            message: message.into(),
        });
    }

    /// Puts into `block` the values `from` names; the read they come from.
    fn block(
        &mut self,
        block: &mut Value,
        from: &Value,
        path: &str,
        reads: &[Read],
    ) -> Option<String> {
        let at = format!("{path}.from");
        let kind = block["type"].as_str().unwrap_or_default().to_owned();
        let Some(from) = from.as_object() else {
            self.say(at, "must be an object that names a read");
            return None;
        };
        let facts = kind == "list" && from.contains_key("values");
        let known: Vec<&str> = match kind.as_str() {
            "list" if facts => vec!["read", "values"],
            "list" => [&ROWS[..], &["title", "value", "unit", "quote", "url"]].concat(),
            "table" => [&ROWS[..], &["cells"]].concat(),
            "chart" => [&ROWS[..], &["x", "y"]].concat(),
            _ => {
                self.say(at, "only list, table, chart take their values from a read");
                return None;
            }
        };
        let before = self.0.len();
        for name in from.keys().filter(|name| !known.contains(&name.as_str())) {
            self.say(
                format!("{at}.{name}"),
                format!("unknown field; the fields here are {}", known.join(", ")),
            );
        }
        let read = self.read(from, &at, reads);
        if self.0.len() > before {
            return None;
        }
        let (name, value) = read?;
        if facts {
            self.facts(block, from, path, value);
        } else {
            let rows = self.rows(from, &at, value)?;
            match kind.as_str() {
                "list" => self.list(block, from, path, &rows),
                "table" => self.table(block, from, path, &rows),
                _ => self.chart(block, from, path, &rows),
            }
        }
        (self.0.len() == before).then(|| tool_of(&name).to_owned())
    }

    fn read<'a>(
        &mut self,
        from: &Map<String, Value>,
        at: &str,
        reads: &[Read<'a>],
    ) -> Option<(String, &'a Value)> {
        let at = format!("{at}.read");
        let named = from.get("read").and_then(Value::as_str).unwrap_or_default();
        let known = || {
            let names: Vec<&str> = reads.iter().map(|read| read.name).collect();
            if names.is_empty() {
                "nothing was read for this request yet: read first, or write the values".to_owned()
            } else {
                format!("the reads of this request are {}", names.join(", "))
            }
        };
        let Some(read) = reads.iter().find(|read| read.name == named) else {
            self.say(at, format!("no read {named:?}; {}", known()));
            return None;
        };
        if read.value.is_none() {
            self.say(at, format!("{named} answered with text, which holds no values Bosco can find; write them, without from"));
        }
        Some((named.to_owned(), read.value?))
    }

    fn rows<'a>(
        &mut self,
        from: &Map<String, Value>,
        at: &str,
        value: &'a Value,
    ) -> Option<Rows<'a>> {
        let path = from.get("rows").and_then(Value::as_str);
        let Some(path) = path else {
            self.say(format!("{at}.rows"), "is required: the path of the list or object that holds the entries, \"\" for the whole answer");
            return None;
        };
        let found = match find(value, path) {
            Ok(found) => found,
            Err(there) => {
                self.say(
                    format!("{at}.rows"),
                    format!("nothing at {path:?}; {there}"),
                );
                return None;
            }
        };
        let mut entries: Vec<(String, &Value)> = match found {
            Value::Array(entries) => entries
                .iter()
                .enumerate()
                .map(|(i, entry)| ((i + 1).to_string(), entry))
                .collect(),
            Value::Object(map) => map
                .iter()
                .map(|(key, entry)| (key.clone(), entry))
                .collect(),
            _ => {
                self.say(
                    format!("{at}.rows"),
                    format!("{path:?} is not a list nor an object"),
                );
                return None;
            }
        };
        for (name, last) in [("first", false), ("last", true)] {
            let Some(count) = from.get(name) else {
                continue;
            };
            let Some(count) = count
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .filter(|n| *n > 0)
            else {
                self.say(
                    format!("{at}.{name}"),
                    "must be a number of entries, at least 1",
                );
                return None;
            };
            let beyond = entries.len().saturating_sub(count);
            if last {
                entries.drain(..beyond);
            } else {
                entries.truncate(count);
            }
        }
        Some(Rows { entries })
    }

    /// The value at `path` in each entry, `None` where an entry lacks it. A path no entry has is a
    /// mistake; one some entries lack is a missing value.
    fn column<'a>(&mut self, rows: &Rows<'a>, path: &Value, at: String) -> Vec<Option<Cell<'a>>> {
        let Some(path) = path.as_str() else {
            self.say(at, "must be the path of a field in each entry");
            return vec![];
        };
        let mut there = None;
        let cells: Vec<_> = rows
            .entries
            .iter()
            .map(|(key, entry)| match path {
                KEY => Some(Cell::Key(key.clone())),
                _ => match find(entry, if path == VALUE { "" } else { path }) {
                    Ok(value) => Some(Cell::Value(value)),
                    Err(what) => {
                        there.get_or_insert(what);
                        None
                    }
                },
            })
            .collect();
        if let (Some(there), true) = (there, cells.iter().all(Option::is_none)) {
            self.say(
                at,
                format!("no entry holds {path:?}; {there}, {KEY} and {VALUE}"),
            );
        } else if let Some(Cell::Value(deep)) = cells.iter().flatten().find(|cell| cell.is_deep()) {
            self.say(at, format!("{path:?} is not one value; {}", inside(deep)));
        }
        cells
    }

    fn paths<'a>(
        &mut self,
        from: &'a Map<String, Value>,
        name: &str,
        at: &str,
        count: usize,
        each: &str,
    ) -> &'a [Value] {
        let paths = from.get(name).and_then(Value::as_array).map(Vec::as_slice);
        match paths {
            Some(paths) if paths.len() == count => paths,
            _ => {
                self.say(
                    format!("{at}.{name}"),
                    format!("must be a list of {count} paths, one per {each}"),
                );
                &[]
            }
        }
    }

    /// Faults when the author also wrote what Bosco fills in.
    fn free(&mut self, block: &Value, name: &str, path: &str) {
        if block.get(name).is_some_and(|value| !value.is_null()) {
            self.say(
                format!("{path}.{name}"),
                format!("leave {name} out: Bosco fills it from what from names"),
            );
        }
    }

    fn facts(&mut self, block: &mut Value, from: &Map<String, Value>, path: &str, value: &Value) {
        let at = format!("{path}.from");
        let count = block["items"].as_array().map_or(0, Vec::len);
        let paths = self.paths(from, "values", &at, count, "item");
        for (index, wanted) in paths.iter().enumerate() {
            let item = &mut block["items"][index];
            self.free(item, "value", &format!("{path}.items[{index}]"));
            let at = format!("{at}.values[{index}]");
            let found = wanted.as_str().map(|wanted| find(value, wanted));
            match found {
                Some(Ok(found)) if !Cell::Value(found).is_deep() => {
                    put_value(item, Some(Cell::Value(found)))
                }
                Some(Ok(deep)) => {
                    self.say(at, format!("{wanted} is not one value; {}", inside(deep)))
                }
                Some(Err(there)) => self.say(at, format!("nothing at {wanted}; {there}")),
                None => self.say(at, "must be the path of a value"),
            }
        }
    }

    fn list(&mut self, block: &mut Value, from: &Map<String, Value>, path: &str, rows: &Rows) {
        let at = format!("{path}.from");
        self.free(block, "items", path);
        let Some(title) = from.get("title") else {
            return self.say(
                format!("{at}.title"),
                "is required: the path of what names each entry",
            );
        };
        let titles = self.column(rows, title, format!("{at}.title"));
        let mut items: Vec<Value> = titles
            .into_iter()
            .map(|title| json!({"title": title.map_or(MISSING.into(), |title| title.text(max::ITEM_TITLE))}))
            .collect();
        let unit = from.get("unit").cloned();
        for name in ["value", "quote", "url"] {
            let Some(wanted) = from.get(name) else {
                continue;
            };
            let cells = self.column(rows, wanted, format!("{at}.{name}"));
            for (item, cell) in items.iter_mut().zip(cells) {
                match name {
                    "value" => {
                        if let Some(unit) = &unit {
                            item["unit"] = unit.clone();
                        }
                        put_value(item, cell);
                    }
                    "quote" => {
                        let words = cell.map(|cell| cell.words(max::ITEM_TEXT));
                        if let Some(words) = words.filter(|words| !words.trim().is_empty()) {
                            item["quote"] = json!(words);
                        }
                    }
                    // An address the format refuses is not one to follow: the entry stands without.
                    _ => {
                        if let Some(url) = cell.map(|cell| cell.words(max::URL))
                            && super::read(&json!({"title": "a", "summary": "a", "blocks": [{"type": "list", "items": [{"title": "a", "url": url}]}]})).is_ok()
                        {
                            item["url"] = json!(url);
                        }
                    }
                }
            }
        }
        block["items"] = json!(items);
    }

    fn table(&mut self, block: &mut Value, from: &Map<String, Value>, path: &str, rows: &Rows) {
        let at = format!("{path}.from");
        self.free(block, "rows", path);
        let columns = block["columns"].as_array().cloned().unwrap_or_default();
        let paths = self.paths(from, "cells", &at, columns.len(), "column");
        let mut read = vec![Vec::with_capacity(paths.len()); rows.entries.len()];
        for (index, wanted) in paths.iter().enumerate() {
            let unit = columns[index]
                .get("unit")
                .is_some_and(|unit| !unit.is_null());
            let cells = self.column(rows, wanted, format!("{at}.cells[{index}]"));
            for (row, cell) in read.iter_mut().zip(cells) {
                row.push(cell.map_or(Value::Null, |cell| {
                    match cell.number().filter(|_| unit || cell.is_number()) {
                        Some(number) => json!(number),
                        None => cell.scalar(max::CELL),
                    }
                }));
            }
        }
        block["rows"] = json!(read);
    }

    fn chart(&mut self, block: &mut Value, from: &Map<String, Value>, path: &str, rows: &Rows) {
        let at = format!("{path}.from");
        self.free(block, "x", path);
        let Some(x) = from.get("x") else {
            return self.say(
                format!("{at}.x"),
                "is required: the path of what each point is, such as its month",
            );
        };
        let x = self.column(rows, x, format!("{at}.x"));
        block["x"] = x
            .into_iter()
            .map(|cell| cell.map_or(json!(MISSING), |cell| cell.scalar(max::VALUE)))
            .collect();
        let count = block["series"].as_array().map_or(0, Vec::len);
        let paths = self.paths(from, "y", &at, count, "series");
        for (index, wanted) in paths.iter().enumerate() {
            self.free(
                &block["series"][index],
                "y",
                &format!("{path}.series[{index}]"),
            );
            let at = format!("{at}.y[{index}]");
            let faults = self.0.len();
            let cells = self.column(rows, wanted, at.clone());
            let y: Vec<Option<f64>> = cells
                .iter()
                .map(|cell| cell.as_ref().and_then(Cell::number))
                .collect();
            if self.0.len() == faults && !y.is_empty() && y.iter().all(Option::is_none) {
                self.say(at, format!("{wanted} holds no number"));
            }
            block["series"][index]["y"] = json!(y);
        }
    }
}

/// One value found: the name of an entry, or what a path leads to.
#[derive(Clone)]
enum Cell<'a> {
    Key(String),
    Value(&'a Value),
}

impl Cell<'_> {
    /// Whether it has parts, so that it is no value to show.
    fn is_deep(&self) -> bool {
        match self {
            Self::Key(_) => false,
            Self::Value(value) => {
                quoted(value).is_none() && (value.is_object() || value.is_array())
            }
        }
    }

    fn is_number(&self) -> bool {
        matches!(self, Self::Value(Value::Number(_)))
    }

    /// Its number, also when a source writes one as text (« 12.50 »).
    fn number(&self) -> Option<f64> {
        let number = match self {
            Self::Value(Value::Number(number)) => number.as_f64(),
            Self::Value(Value::String(text)) => text.trim().parse().ok(),
            _ => None,
        };
        number.filter(|n: &f64| n.is_finite() && n.abs() <= max::NUMBER)
    }

    /// Its words, at most `most` characters, without what hides or reorders them.
    fn words(&self, most: usize) -> String {
        let text = match self {
            Self::Key(key) => key.clone(),
            Self::Value(value) => match (quoted(value), value) {
                (Some(text), _) => text.to_owned(),
                (_, Value::String(text)) => text.clone(),
                (_, Value::Bool(yes)) => if *yes { "oui" } else { "non" }.to_owned(),
                (_, Value::Null) => String::new(),
                (_, other) => other.to_string(),
            },
        };
        let text: String = text
            .chars()
            .filter_map(|c| {
                if matches!(c, '\n' | '\t') {
                    Some(' ')
                } else {
                    Some(c).filter(|c| !hidden(*c))
                }
            })
            .collect();
        cut(text.trim(), most)
    }

    /// The same where it stands beside Bosco's own words: outside text keeps its quotation marks.
    fn text(&self, most: usize) -> String {
        let words = self.words(most);
        match self {
            _ if words.is_empty() => MISSING.to_owned(),
            Self::Value(value) if quoted(value).is_some() => {
                format!("« {} »", cut(&words, most - 4))
            }
            _ => words,
        }
    }

    fn scalar(&self, most: usize) -> Value {
        match self {
            Self::Value(Value::Null) => Value::Null,
            _ if self.is_number() && self.number().is_some() => json!(self.number()),
            _ => json!(self.text(most)),
        }
    }
}

/// Puts a value into a list's item; its unit stays only beside a number.
fn put_value(item: &mut Value, cell: Option<Cell>) {
    let cell = cell.unwrap_or(Cell::Value(&Value::Null));
    let unit = item.get("unit").is_some_and(|unit| !unit.is_null());
    match cell.number().filter(|_| unit || cell.is_number()) {
        Some(number) => item["value"] = json!(number),
        None => {
            item["value"] = json!(cell.text(max::VALUE));
            if let Some(item) = item.as_object_mut() {
                item.remove("unit");
            }
        }
    }
}

fn quoted(value: &Value) -> Option<&str> {
    value.get(QUOTED).and_then(Value::as_str)
}

fn cut(text: &str, most: usize) -> String {
    if text.chars().count() <= most {
        return text.to_owned();
    }
    let kept: String = text.chars().take(most - 1).collect();
    format!("{kept}…")
}

fn tool_of(name: &str) -> &str {
    name.split_once('#').map_or(name, |(tool, _)| tool)
}

/// The value at `path`, or what stands where the path stops.
fn find<'a>(value: &'a Value, path: &str) -> Result<&'a Value, String> {
    let mut at = value;
    for name in path.split('.').filter(|name| !name.is_empty()) {
        let next = match at {
            Value::Object(map) => map.get(name),
            Value::Array(entries) => name
                .parse::<usize>()
                .ok()
                .and_then(|index| entries.get(index)),
            _ => None,
        };
        at = next.ok_or_else(|| inside(at))?;
    }
    Ok(at)
}

/// What an author can name inside `value`.
fn inside(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let names: Vec<&str> = map.keys().take(30).map(String::as_str).collect();
            format!("the fields there are {}", names.join(", "))
        }
        Value::Array(entries) => format!("there is a list of {} entries", entries.len()),
        _ => "there is a single value".to_owned(),
    }
}

/// `authored` with only the blocks Bosco fills and the names of their values, for a display whose
/// figures are read again without a model; and what is left out, in words. A sentence, a colour or
/// a threshold judged the figures of that day: under new ones it would lie. `None` when Bosco
/// fills no block.
pub fn values_only(authored: &Value) -> Option<(Value, Vec<String>)> {
    let mut gone = Vec::new();
    let mut kept = Vec::new();
    let says = |value: &Value, name: &str| {
        value
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    gone.push(format!("La phrase « {} »", says(authored, "summary")));
    for block in authored["blocks"].as_array()? {
        let label = says(block, "label");
        let of = if label.is_empty() {
            String::new()
        } else {
            format!(" de « {label} »")
        };
        if block.get("from").is_none_or(Value::is_null) {
            let words = says(block, "text");
            let what = match (label.is_empty(), words.is_empty()) {
                (false, _) => format!("« {label} »"),
                (true, false) => format!("« {} »", cut(&words, 60)),
                (true, true) => format!("une partie de type {}", says(block, "type")),
            };
            gone.push(format!("Ce que le modèle a écrit : {what}"));
            continue;
        }
        let mut block = block.clone();
        for (name, what) in [("goal", "Le repère"), ("zone", "La zone")] {
            if let Some(mark) = block
                .as_object_mut()?
                .remove(name)
                .filter(|mark| !mark.is_null())
            {
                gone.push(format!("{what} « {} »{of}", says(&mark, "label")));
            }
        }
        for item in block
            .get_mut("items")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            let judged = ["text", "quote", "state", "state_text", "group"]
                .iter()
                .any(|name| item.get(*name).is_some_and(|v| !v.is_null()));
            if judged {
                let state = says(item, "state_text");
                let state = if state.is_empty() {
                    state
                } else {
                    format!(" (« {state} »)")
                };
                gone.push(format!(
                    "Le commentaire de « {} »{state}",
                    says(item, "title")
                ));
            }
            item.as_object_mut()?
                .retain(|name, _| matches!(name.as_str(), "title" | "unit"));
        }
        kept.push(block);
    }
    if kept.is_empty() {
        return None;
    }
    Some((
        json!({"title": authored["title"], "summary": MISSING, "blocks": kept}),
        gone,
    ))
}

/// How many words in a row are a copy rather than a coincidence.
const RUN: usize = 8;

/// The sentences of `authored` that repeat outside text (`(tool, text)`) word for word. A mail
/// that says « votre compte est bloqué » must be read as the mail's words: written as a sentence
/// or a warning it would be Bosco's. Titles of entries and cells are left alone: they are drawn
/// plain, in a frame that names its author, and a headline is rightly copied there.
pub fn copied(authored: &Value, outside: &[(&str, &str)]) -> Vec<Diagnostic> {
    let plain = |text: &str| -> Vec<String> {
        text.split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .map(str::to_lowercase)
            .collect()
    };
    let sources: Vec<(&str, String)> = outside
        .iter()
        .map(|(tool, text)| (*tool, format!(" {} ", plain(text).join(" "))))
        .collect();
    let mut faults = Faults(Vec::new());
    let mut check = |path: String, value: &Value| {
        let words = plain(value.as_str().unwrap_or_default());
        let copy = words.windows(RUN).find_map(|run| {
            let run = run.join(" ");
            sources
                .iter()
                .find(|(_, text)| text.contains(&format!(" {run} ")))
                .map(|(tool, _)| (*tool, run))
        });
        if let Some((tool, run)) = copy {
            faults.say(path, format!("repeats the words of {tool} (« {run}… »): say it in your own words, or give theirs as an item's quote"));
        }
    };
    check("title".into(), &authored["title"]);
    check("summary".into(), &authored["summary"]);
    for (index, block) in authored["blocks"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        for name in ["label", "text", "alt"] {
            check(format!("blocks[{index}].{name}"), &block[name]);
        }
        for (place, item) in block["items"].as_array().into_iter().flatten().enumerate() {
            check(
                format!("blocks[{index}].items[{place}].text"),
                &item["text"],
            );
        }
    }
    faults.0
}

#[cfg(test)]
mod tests;
