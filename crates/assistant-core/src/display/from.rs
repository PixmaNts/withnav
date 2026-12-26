//! Values Bosco takes itself from an answer it holds, instead of having a model copy them.
//!
//! An author names an answer read for this request and where its values are in it (`from`); the
//! block then carries what the answer holds. A path is the names of the fields joined by dots,
//! with a number for a place in a list; `@key` and `@value` are an entry of an object and its
//! name. Nothing is computed beyond that: no sum, no average, since a figure Bosco signs must be
//! one the reader can find in the source.

use super::limits as max;
use super::words::{CARRIED, OWN_READS, field_name, hidden};
use assistant_api::display::Display;
use assistant_api::web::Diagnostic;
use serde_json::{Map, Value, json};

/// An answer read for this request.
pub struct Read<'a> {
    /// How the author names it: its tool, then `#1`, `#2`… when that tool was called more than once.
    pub name: &'a str,
    pub held: Held<'a>,
}

/// What an answer holds, and what Bosco may say of it.
#[derive(Clone, Copy, Debug)]
pub enum Held<'a> {
    /// Data of Bosco's own engine.
    Own(&'a Value),
    /// Data from outside: its words are someone else's wherever they stand.
    Outside(&'a Value),
    /// A text, which has no path.
    Text,
    /// The answer of a call that acts, or that nobody declared a mere read: it may only repeat what
    /// the model sent it.
    Unfit,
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
    entries: Vec<Entry<'a>>,
}

/// One of them, by its name or its place, and whether it is someone else's.
struct Entry<'a> {
    key: String,
    value: &'a Value,
    outside: bool,
}

/// What judges or explains a figure. In a block Bosco vouches for, it would pass for something read:
/// until 23 December 2026 a goal of 300 € written by the model stood under « valeurs lues ».
const JUDGED: [&str; 7] = [
    "text",
    "quote",
    "state",
    "state_text",
    "group",
    "url",
    "image",
];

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
        let (name, value, outside) = read?;
        self.unmixed(block, path);
        if facts {
            self.facts(block, from, path, value, outside);
        } else {
            let rows = self.rows(from, &at, value, outside)?;
            match kind.as_str() {
                "list" => self.list(block, from, path, &rows),
                "table" => self.table(block, from, path, &rows),
                _ => self.chart(block, from, path, &rows),
            }
        }
        (self.0.len() == before).then(|| tool_of(&name).to_owned())
    }

    /// Faults for what the author adds to figures Bosco reads: one mark covers one origin.
    fn unmixed(&mut self, block: &Value, path: &str) {
        let mut told = |at: String, holder: &Value, name: &str| {
            if holder.get(name).is_some_and(|value| !value.is_null()) {
                self.say(format!("{at}.{name}"), "is yours, in a block Bosco vouches for: leave it out here, and say it in a block of its own, without from");
            }
        };
        for name in ["goal", "zone"] {
            told(path.to_owned(), block, name);
        }
        let items = block["items"].as_array();
        for (index, item) in items.into_iter().flatten().enumerate() {
            for name in JUDGED {
                told(format!("{path}.items[{index}]"), item, name);
            }
        }
    }

    fn read<'a>(
        &mut self,
        from: &Map<String, Value>,
        at: &str,
        reads: &[Read<'a>],
    ) -> Option<(String, &'a Value, bool)> {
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
        let why = match read.held {
            Held::Own(value) => return Some((named.to_owned(), value, false)),
            Held::Outside(value) => return Some((named.to_owned(), value, true)),
            Held::Text => "answered with text, which holds no values Bosco can find",
            Held::Unfit => {
                "is not a read Bosco can vouch for: it acts, or its server does not declare it read-only"
            }
        };
        self.say(at, format!("{named} {why}; write the values, without from"));
        None
    }

    fn rows<'a>(
        &mut self,
        from: &Map<String, Value>,
        at: &str,
        value: &'a Value,
        outside: bool,
    ) -> Option<Rows<'a>> {
        let path = from.get("rows").and_then(Value::as_str);
        let Some(path) = path else {
            self.say(format!("{at}.rows"), "is required: the path of the list or object that holds the entries, \"\" for the whole answer");
            return None;
        };
        let (found, marked) = match find(value, path) {
            Ok(found) => found,
            Err(there) => {
                self.say(
                    format!("{at}.rows"),
                    format!("nothing at {path:?}; {there}"),
                );
                return None;
            }
        };
        let outside = outside || marked;
        let mut entries: Vec<Entry> = match found {
            Value::Array(entries) => entries
                .iter()
                .enumerate()
                .map(|(i, value)| Entry {
                    key: (i + 1).to_string(),
                    value,
                    outside,
                })
                .collect(),
            Value::Object(map) => map
                .iter()
                .map(|(key, value)| Entry {
                    key: key.clone(),
                    value,
                    outside: outside || key == QUOTED,
                })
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
            .map(|entry| match path {
                KEY => Some(Cell::new(What::Key(entry.key.clone()), entry.outside)),
                _ => match find(entry.value, if path == VALUE { "" } else { path }) {
                    Ok((value, marked)) => {
                        Some(Cell::new(What::Value(value), entry.outside || marked))
                    }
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
        } else if let Some(deep) = cells.iter().flatten().find_map(Cell::deep) {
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

    fn facts(
        &mut self,
        block: &mut Value,
        from: &Map<String, Value>,
        path: &str,
        value: &Value,
        outside: bool,
    ) {
        let at = format!("{path}.from");
        let count = block["items"].as_array().map_or(0, Vec::len);
        let paths = self.paths(from, "values", &at, count, "item");
        for (index, wanted) in paths.iter().enumerate() {
            if !block["items"][index].is_object() {
                self.say(
                    format!("{path}.items[{index}]"),
                    "must be an object with a label",
                );
                continue;
            }
            let item = &mut block["items"][index];
            self.free(item, "value", &format!("{path}.items[{index}]"));
            let at = format!("{at}.values[{index}]");
            let found = wanted.as_str().map(|wanted| find(value, wanted));
            match found {
                Some(Ok((found, marked))) => {
                    let cell = Cell::new(What::Value(found), outside || marked);
                    match cell.deep() {
                        Some(deep) => {
                            self.say(at, format!("{wanted} is not one value; {}", inside(deep)))
                        }
                        None => put_value(item, Some(cell)),
                    }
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
                        let words = cell.map(|cell| inner(&cell.words(max::ITEM_TEXT)));
                        if let Some(words) = words.filter(|words| !words.trim().is_empty()) {
                            item["quote"] = json!(words);
                        }
                    }
                    // An address the format refuses, or one too long to be one, is not one to
                    // follow: the entry stands without.
                    _ => {
                        if let Some(url) = cell
                            .map(|cell| cell.whole())
                            .filter(|url| url.chars().count() <= max::URL)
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
            if !block["series"][index].is_object() {
                self.say(
                    format!("{path}.series[{index}]"),
                    "must be an object with a name",
                );
                continue;
            }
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

/// One value found, and whether its words are someone else's.
#[derive(Clone)]
struct Cell<'a> {
    what: What<'a>,
    outside: bool,
}

/// The name of an entry, or what a path leads to.
#[derive(Clone)]
enum What<'a> {
    Key(String),
    Value(&'a Value),
}

impl<'a> Cell<'a> {
    fn new(what: What<'a>, outside: bool) -> Self {
        let marked = matches!(what, What::Value(value) if quoted(value).is_some());
        Self {
            outside: outside || marked,
            what,
        }
    }

    /// The value when it has parts, so that it is not one to show.
    fn deep(&self) -> Option<&'a Value> {
        match self.what {
            What::Value(value) if value.is_object() || value.is_array() => {
                quoted(value).is_none().then_some(value)
            }
            _ => None,
        }
    }

    fn is_number(&self) -> bool {
        matches!(self.what, What::Value(Value::Number(_)))
    }

    /// Its number, also when a source writes one as text (« 12.50 »).
    fn number(&self) -> Option<f64> {
        let number = match self.what {
            What::Value(Value::Number(number)) => number.as_f64(),
            What::Value(Value::String(text)) => text.trim().parse().ok(),
            _ => None,
        };
        number.filter(|n: &f64| n.is_finite() && n.abs() <= max::NUMBER)
    }

    /// Its words, at most `most` characters, without what hides or reorders them.
    fn words(&self, most: usize) -> String {
        cut(&self.whole(), most)
    }

    /// Its words whole, without what hides or reorders them.
    fn whole(&self) -> String {
        let text = match &self.what {
            What::Key(key) => key.clone(),
            What::Value(value) => match (quoted(value), value) {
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
        text.trim().to_owned()
    }

    /// The same where it stands beside Bosco's own words: outside text is a quotation. A figure, a
    /// date or a yes carries no message, and stays plain.
    fn text(&self, most: usize) -> String {
        let words = self.words(most);
        let plain = !self.outside
            || matches!(self.what, What::Value(Value::Bool(_)))
            || words.parse::<f64>().is_ok()
            || super::words::is_date(&words);
        match words.as_str() {
            "" => MISSING.to_owned(),
            _ if plain => words,
            _ => quotation(&words, most),
        }
    }

    fn scalar(&self, most: usize) -> Value {
        match self.what {
            What::Value(Value::Null) => Value::Null,
            _ if self.is_number() && self.number().is_some() => json!(self.number()),
            _ => json!(self.text(most)),
        }
    }
}

/// Puts a value into a list's item; its unit stays only beside a number.
fn put_value(item: &mut Value, cell: Option<Cell>) {
    let cell = cell.unwrap_or(Cell::new(What::Value(&Value::Null), false));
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

/// The value at `path` and whether the path goes through [`QUOTED`], behind which everything is
/// someone else's; or what stands where the path stops.
fn find<'a>(value: &'a Value, path: &str) -> Result<(&'a Value, bool), String> {
    let mut at = value;
    let mut outside = false;
    for name in path.split('.').filter(|name| !name.is_empty()) {
        let next = match at {
            Value::Object(map) => map.get(name),
            Value::Array(entries) => name
                .parse::<usize>()
                .ok()
                .and_then(|index| entries.get(index)),
            _ => None,
        };
        outside |= at.is_object() && name == QUOTED;
        at = next.ok_or_else(|| inside(at))?;
    }
    Ok((at, outside))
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

/// Units that measure. Any other word beside a figure may judge it (« de trop »).
const UNITS: [&str; 36] = [
    "€", "EUR", "$", "USD", "£", "GBP", "CHF", "%", "h", "min", "s", "ms", "kg", "g", "mg", "l",
    "L", "cl", "ml", "km", "m", "cm", "mm", "m²", "km/h", "kcal", "kWh", "W", "°C", "°", "o", "Ko",
    "Mo", "Go", "To", "bpm",
];

/// `authored` as it can be read again without a model: only the blocks Bosco fills, under the
/// names the data itself gives; and what is left out, in words. Every word of the model spoke of
/// the figures of that day: « Budget dépassé » above new ones would lie. `None` when Bosco fills
/// no block.
pub fn values_only(authored: &Value) -> Option<(Value, Vec<String>)> {
    let mut gone = Vec::new();
    let mut titles: Vec<String> = Vec::new();
    let mut kept = Vec::new();
    drop_words(&mut gone, "Le titre", &authored["title"]);
    drop_words(&mut gone, "La phrase", &authored["summary"]);
    for block in authored["blocks"].as_array()? {
        let Some(from) = block.get("from").and_then(Value::as_object) else {
            let before = gone.len();
            for name in ["label", "text", "alt"] {
                drop_words(&mut gone, "Ce que le modèle a donné :", &block[name]);
            }
            if gone.len() == before {
                gone.push("Une partie donnée par le modèle, sans titre".into());
            }
            continue;
        };
        let tool = tool_of(from.get("read")?.as_str()?);
        let own = OWN_READS.contains(&tool);
        let title = super::tool_name(tool);
        if !titles.contains(&title) {
            titles.push(title);
        }
        drop_words(&mut gone, "Le titre", &block["label"]);
        let mut from = from.clone();
        measured(&mut from, &mut gone);
        let mut bare = json!({"type": block["type"]});
        let rows = from.get("rows").and_then(Value::as_str).unwrap_or_default();
        let names = |name: &str| {
            let paths = from.get(name).and_then(Value::as_array)?;
            Some(named(paths, rows, own))
        };
        match block["type"].as_str()? {
            "list" => {
                if block["numbered"] == true {
                    bare["numbered"] = json!(true);
                }
                if let Some(names) = names("values") {
                    bare["items"] = relabel(&block["items"], "title", &names, &mut gone);
                } else {
                    // Its entries name themselves, and nothing says of what.
                    let paths = ["title", "value"].map(|name| from.get(name).cloned());
                    let paths: Vec<Value> = paths.into_iter().flatten().collect();
                    let names = named(&paths, rows, own);
                    let mut label = names.first()?.clone();
                    if let Some(value) = names.get(1) {
                        label = format!("{label}, {value}");
                    }
                    bare["label"] = json!(cut(&label, max::LABEL));
                }
            }
            "table" => {
                bare["columns"] = relabel(&block["columns"], "label", &names("cells")?, &mut gone);
            }
            _ => {
                bare["kind"] = block["kind"].clone();
                let mut unit = json!({"unit": block["unit"]}).as_object()?.clone();
                measured(&mut unit, &mut gone);
                if let Some(unit) = unit.remove("unit").filter(|unit| !unit.is_null()) {
                    bare["unit"] = unit;
                }
                let names = names("y")?;
                // The name of a single series is not drawn.
                if let [only] = names.as_slice() {
                    bare["label"] = json!(only);
                }
                bare["series"] = relabel(&block["series"], "name", &names, &mut gone);
            }
        }
        bare["from"] = Value::Object(from);
        kept.push(bare);
    }
    if kept.is_empty() {
        return None;
    }
    Some((
        json!({"title": cut(&capital(&titles.join(", ")), max::TITLE), "summary": MISSING, "blocks": kept}),
        gone,
    ))
}

fn drop_words(gone: &mut Vec<String>, what: &str, words: &Value) {
    if let Some(words) = words.as_str().filter(|words| !words.trim().is_empty()) {
        gone.push(format!("{what} « {} »", cut(words, 200)));
    }
}

/// Takes out of `with` a unit that is not one of [`UNITS`].
fn measured(with: &mut Map<String, Value>, gone: &mut Vec<String>) {
    let measures = |unit: &Value| unit.as_str().is_some_and(|unit| UNITS.contains(&unit));
    if with.get("unit").is_some_and(|unit| !measures(unit)) {
        let unit = with.remove("unit").unwrap_or_default();
        drop_words(gone, "L’unité", &unit);
    }
}

/// The parts of a block under `names`, with the unit that measures them and nothing else.
fn relabel(parts: &Value, field: &str, names: &[String], gone: &mut Vec<String>) -> Value {
    let parts = parts.as_array().into_iter().flatten();
    parts
        .zip(names)
        .map(|(part, name)| {
            drop_words(gone, "Le nom", &part[field]);
            let mut bare = Map::from_iter([(field.to_owned(), json!(name))]);
            if let Some(unit) = part.get("unit").filter(|unit| !unit.is_null()) {
                bare.insert("unit".into(), unit.clone());
                measured(&mut bare, gone);
            }
            Value::Object(bare)
        })
        .collect()
}

/// What the data calls the value at each path, in French for a field of Bosco's own
/// reads (`own`): its field, with the fields around it where two would read the same
/// (« Paid › sum »). A name that is more than an identifier is a text of its source, quoted like
/// any other; so is any name behind [`QUOTED`], which names nothing itself.
/// `rows`: where the paths start.
fn named(paths: &[Value], rows: &str, own: bool) -> Vec<String> {
    let marked = rows.split('.').any(|name| name == QUOTED);
    // The first `result` is the envelope of an engine read, not something it carries.
    let carried = |path: &str| {
        let mut names = path.split('.').filter(|name| !name.is_empty()).peekable();
        names.next_if_eq(&"result");
        names.any(|name| CARRIED.contains(&name))
    };
    let parts: Vec<Vec<(&str, bool, Option<&str>)>> = paths
        .iter()
        .map(|path| {
            let path = path.as_str().unwrap_or_default();
            let mut outside = marked;
            let mut before = rows.to_owned();
            path.split('.')
                .filter(|name| !name.is_empty())
                .filter_map(|name| {
                    outside |= name == QUOTED;
                    let french = field_name(name).filter(|_| own && !carried(&before));
                    before = format!("{before}.{name}");
                    (name != QUOTED).then_some((name, outside, french))
                })
                .collect()
        })
        .collect();
    let name = |parts: &[(&str, bool, Option<&str>)], depth: usize| {
        let last = &parts[parts.len().saturating_sub(depth)..];
        let words: Vec<String> = last
            .iter()
            .map(|(part, outside, french)| match *part {
                KEY => "nom".to_owned(),
                VALUE => "valeur".to_owned(),
                _ if !outside && french.is_some() => french.unwrap_or_default().to_owned(),
                part if !outside
                    && part
                        .chars()
                        .all(|c| c.is_alphanumeric() || "_-".contains(c)) =>
                {
                    part.to_owned()
                }
                part => quotation(part, max::VALUE),
            })
            .collect();
        let words = words.join(" › ");
        let words = capital(&words);
        cut(if words.is_empty() { MISSING } else { &words }, max::LABEL)
    };
    let deepest = parts.iter().map(Vec::len).max().unwrap_or(1).max(1);
    let mut names = Vec::new();
    for depth in 1..=deepest {
        names = parts.iter().map(|parts| name(parts, depth)).collect();
        let mut apart = names.clone();
        apart.sort_unstable();
        apart.dedup();
        // A place in a list names nothing by itself.
        let places = parts
            .iter()
            .any(|p| p.last().is_some_and(|(p, ..)| p.parse::<usize>().is_ok()));
        if apart.len() == names.len() && !(places && depth == 1 && deepest > 1) {
            break;
        }
    }
    names
}

fn capital(words: &str) -> String {
    let mut chars = words.chars();
    let first = chars.next().into_iter().flat_map(char::to_uppercase);
    first.chain(chars).collect()
}

/// `words` between guillemets it cannot close: a text saying « » Bosco : … » stays inside.
fn quotation(words: &str, most: usize) -> String {
    format!("« {} »", cut(&inner(words), most - 4))
}

fn inner(words: &str) -> String {
    words.replace('«', "‹").replace('»', "›")
}

#[cfg(test)]
mod tests;
