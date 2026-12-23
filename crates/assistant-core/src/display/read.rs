//! From JSON to a [`Display`], refusing what the format does not hold. Every problem is told, each
//! with its path, because an author corrects one answer, not one field at a time.

use super::words::hidden;
use super::{drawing, limits as max};
use assistant_api::display::{
    Block, Chart, ChartKind, Column, Display, Drawing, Goal, Item, List, Scalar, Series, State,
    Table, Text, Tone, Zone,
};
use assistant_api::web::Diagnostic;
use serde_json::{Map, Value};
use url::Url;

/// The most problems told for one display; the first ones are enough to correct it.
const PROBLEMS: usize = 20;

/// The words an author may write, in the order the messages and the schema give them.
pub(super) const BLOCKS: [&str; 5] = ["text", "list", "table", "chart", "drawing"];
pub(super) const TONES: [(&str, Tone); 1] = [("warning", Tone::Warning)];
pub(super) const KINDS: [(&str, ChartKind); 2] =
    [("bar", ChartKind::Bar), ("line", ChartKind::Line)];
pub(super) const STATES: [(&str, State); 5] = [
    ("ok", State::Ok),
    ("warn", State::Warn),
    ("bad", State::Bad),
    ("info", State::Info),
    ("off", State::Off),
];
/// How a picture Bosco holds is named.
pub(super) const MEDIA: &str = "media:";

/// Read a display an author wrote, or every problem found in it.
pub fn read(value: &Value) -> Result<Display, Vec<Diagnostic>> {
    let mut problems = Problems(Vec::new());
    let display = problems.display(value);
    match display {
        Some(display) if problems.0.is_empty() => Ok(display),
        _ => {
            problems.0.truncate(PROBLEMS);
            Err(problems.0)
        }
    }
}

struct Problems(Vec<Diagnostic>);

/// One JSON object being read: its fields and where it stands.
struct Fields<'a> {
    map: &'a Map<String, Value>,
    path: String,
}

impl<'a> Fields<'a> {
    /// The field `name`; one written as `null` is absent. Of sixty displays written by three
    /// models on 2026-12-23, four gave a missing value that way.
    fn get(&self, name: &str) -> Option<&'a Value> {
        self.map.get(name).filter(|value| !value.is_null())
    }

    fn at(&self, name: &str) -> String {
        if self.path.is_empty() {
            name.to_owned()
        } else {
            format!("{}.{name}", self.path)
        }
    }
}

fn names<T>(words: &[(&str, T)]) -> String {
    words
        .iter()
        .map(|(name, _)| *name)
        .collect::<Vec<_>>()
        .join(", ")
}

impl Problems {
    fn say(&mut self, code: &str, path: impl Into<String>, message: impl Into<String>) {
        self.0.push(Diagnostic {
            code: code.to_owned(),
            path: path.into(),
            step_id: None,
            message: message.into(),
        });
    }

    /// The object at `path`, with a problem for each field outside `known`.
    fn object<'a>(&mut self, value: &'a Value, path: String, known: &[&str]) -> Option<Fields<'a>> {
        let Some(map) = value.as_object() else {
            self.say("wrong_type", path, "must be an object");
            return None;
        };
        let fields = Fields { map, path };
        for name in map.keys().filter(|name| !known.contains(&name.as_str())) {
            self.say(
                "unknown_field",
                fields.at(name),
                format!("unknown field; the fields here are {}", known.join(", ")),
            );
        }
        Some(fields)
    }

    fn required<'a>(&mut self, fields: &Fields<'a>, name: &str) -> Option<&'a Value> {
        let value = fields.get(name);
        if value.is_none() {
            self.say("missing", fields.at(name), "is required");
        }
        value
    }

    /// Text of 1 to `most` characters. Line breaks only where `lines` allows them, and no
    /// character that hides or reorders the others: a title written backwards reads as another.
    fn string(&mut self, value: &Value, path: String, most: usize, lines: bool) -> Option<String> {
        let Some(text) = value.as_str() else {
            self.say("wrong_type", path, "must be text");
            return None;
        };
        if text.trim().is_empty() {
            self.say(
                "empty",
                path,
                "must not be empty; leave out an optional field instead",
            );
            return None;
        }
        let length = text.chars().count();
        if length > most {
            self.say(
                "too_long",
                path,
                format!("is {length} characters long; at most {most}"),
            );
            return None;
        }
        if text.chars().any(|c| hidden(c) && !(lines && c == '\n')) {
            let allowed = if lines {
                "line breaks are the only ones allowed"
            } else {
                "write it on one line"
            };
            self.say(
                "control_character",
                path,
                format!("holds a control character; {allowed}"),
            );
            return None;
        }
        Some(text.to_owned())
    }

    fn need(&mut self, fields: &Fields, name: &str, most: usize, lines: bool) -> Option<String> {
        let value = self.required(fields, name)?;
        self.string(value, fields.at(name), most, lines)
    }

    /// An optional text: `None` when it is absent, and when it is wrong, which is then told.
    fn may(&mut self, fields: &Fields, name: &str, most: usize, lines: bool) -> Option<String> {
        let value = fields.get(name)?;
        self.string(value, fields.at(name), most, lines)
    }

    fn word<T: Copy>(&mut self, value: &Value, path: String, words: &[(&str, T)]) -> Option<T> {
        let found = value
            .as_str()
            .and_then(|text| words.iter().find(|(name, _)| *name == text));
        if found.is_none() {
            self.say(
                "wrong_value",
                path,
                format!("must be one of {}", names(words)),
            );
        }
        found.map(|(_, word)| *word)
    }

    /// A whole web address. One with a name before its host is refused: it reads as that name's
    /// site (`https://banque.fr@pirate.test`) and leads to the other.
    fn address(&mut self, value: &Value, path: String) -> Option<String> {
        let text = self.string(value, path.clone(), max::URL, false)?;
        let web = ["http://", "https://"].iter().any(|scheme| {
            text.get(..scheme.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
        });
        let address = Url::parse(&text)
            .ok()
            .filter(|address| web && address.has_host() && !text.contains(char::is_whitespace));
        let Some(address) = address else {
            self.say(
                "address_refused",
                path,
                "must be a whole address starting with http:// or https://",
            );
            return None;
        };
        if !address.username().is_empty() || address.password().is_some() {
            self.say(
                "address_refused",
                path,
                "must not hold a name or password before its site",
            );
            return None;
        }
        Some(text)
    }

    fn number(&mut self, value: &Value, path: String) -> Option<f64> {
        let Some(number) = value.as_f64() else {
            self.say(
                "wrong_type",
                path,
                "must be a number, written without quotes or unit",
            );
            return None;
        };
        if !number.is_finite() || number.abs() > max::NUMBER {
            self.say(
                "out_of_range",
                path,
                format!("must be between -{0:e} and {0:e}", max::NUMBER),
            );
            return None;
        }
        Some(number)
    }

    fn scalar(&mut self, value: &Value, path: String, most: usize) -> Option<Scalar> {
        match value {
            Value::Number(_) => self.number(value, path).map(Scalar::Number),
            Value::String(_) => self.string(value, path, most, false).map(Scalar::Text),
            _ => {
                self.say("wrong_type", path, "must be a number or text");
                None
            }
        }
    }

    /// The entries of the list `name`, `least` to `most` of them.
    fn entries<'a>(
        &mut self,
        fields: &Fields<'a>,
        name: &str,
        least: usize,
        most: usize,
    ) -> Option<&'a [Value]> {
        let value = self.required(fields, name)?;
        let Some(entries) = value.as_array() else {
            self.say("wrong_type", fields.at(name), "must be a list");
            return None;
        };
        if !(least..=most).contains(&entries.len()) {
            self.say(
                "wrong_length",
                fields.at(name),
                format!(
                    "holds {} entries; {least} to {most} are allowed",
                    entries.len()
                ),
            );
            return None;
        }
        Some(entries)
    }

    fn display(&mut self, value: &Value) -> Option<Display> {
        let fields = self.object(value, String::new(), &["title", "summary", "blocks"])?;
        let title = self.need(&fields, "title", max::TITLE, false);
        let summary = self.need(&fields, "summary", max::SUMMARY, false);
        let blocks = self.entries(&fields, "blocks", 1, max::BLOCKS)?;
        let blocks: Vec<Option<Block>> = blocks
            .iter()
            .enumerate()
            .map(|(at, block)| self.block(block, format!("blocks[{at}]")))
            .collect();
        Some(Display {
            title: title?,
            summary: summary?,
            blocks: blocks.into_iter().collect::<Option<_>>()?,
        })
    }

    fn block(&mut self, value: &Value, path: String) -> Option<Block> {
        let kind = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match kind {
            "text" => {
                let fields = self.object(value, path, &["type", "label", "text", "tone"])?;
                let label = self.may(&fields, "label", max::LABEL, false);
                let tone = fields
                    .get("tone")
                    .and_then(|tone| self.word(tone, fields.at("tone"), &TONES));
                let text = self.need(&fields, "text", max::TEXT, true)?;
                Some(Block::Text(Text { label, text, tone }))
            }
            "list" => self.list(value, path).map(Block::List),
            "table" => self.table(value, path).map(Block::Table),
            "chart" => self.chart(value, path).map(Block::Chart),
            "drawing" => {
                let fields = self.object(value, path, &["type", "label", "svg", "alt"])?;
                let label = self.may(&fields, "label", max::LABEL, false);
                let alt = self.need(&fields, "alt", max::ALT, false);
                let svg = self.required(&fields, "svg")?;
                let Some(svg) = svg.as_str() else {
                    self.say("wrong_type", fields.at("svg"), "must be text");
                    return None;
                };
                for problem in drawing::problems(svg) {
                    self.say("drawing_refused", fields.at("svg"), problem);
                }
                Some(Block::Drawing(Drawing {
                    label,
                    svg: svg.to_owned(),
                    alt: alt?,
                }))
            }
            _ => {
                self.say(
                    "unknown_block",
                    format!("{path}.type"),
                    format!("must be one of {}", BLOCKS.join(", ")),
                );
                None
            }
        }
    }

    fn list(&mut self, value: &Value, path: String) -> Option<List> {
        let fields = self.object(value, path, &["type", "label", "numbered", "items"])?;
        let label = self.may(&fields, "label", max::LABEL, false);
        let numbered = match fields.get("numbered") {
            None => false,
            Some(Value::Bool(numbered)) => *numbered,
            Some(_) => {
                self.say("wrong_type", fields.at("numbered"), "must be true or false");
                false
            }
        };
        // An empty list is an answer (« rien aujourd'hui »); the page and the text say so.
        let entries = self.entries(&fields, "items", 0, max::ITEMS)?;
        let at = fields.at("items");
        let mut items: Vec<Item> = Vec::with_capacity(entries.len());
        for (index, entry) in entries.iter().enumerate() {
            let path = format!("{at}[{index}]");
            let Some(item) = self.item(entry, path.clone()) else {
                continue;
            };
            let resumed = item.group.is_some()
                && items.last().is_some_and(|last| last.group != item.group)
                && items.iter().any(|before| before.group == item.group);
            if resumed {
                self.say(
                    "group_split",
                    format!("{path}.group"),
                    "this group was already closed by another; put its items together",
                );
            }
            items.push(item);
        }
        Some(List {
            label,
            numbered,
            items,
        })
    }

    fn item(&mut self, value: &Value, path: String) -> Option<Item> {
        let fields = self.object(
            value,
            path,
            &[
                "title",
                "text",
                "quote",
                "value",
                "unit",
                "state",
                "state_text",
                "image",
                "url",
                "group",
            ],
        )?;
        let title = self.need(&fields, "title", max::ITEM_TITLE, false);
        let text = self.may(&fields, "text", max::ITEM_TEXT, true);
        let quote = self.may(&fields, "quote", max::ITEM_TEXT, true);
        let amount = fields
            .get("value")
            .and_then(|value| self.scalar(value, fields.at("value"), max::VALUE));
        let unit = self.may(&fields, "unit", max::UNIT, false);
        if unit.is_some() && !fields.get("value").is_some_and(Value::is_number) {
            self.say(
                "unit_without_number",
                fields.at("unit"),
                "goes with a number: write \"value\": 8.9, \"unit\": \"kg\"",
            );
        }
        let state = fields
            .get("state")
            .and_then(|state| self.word(state, fields.at("state"), &STATES));
        let state_text = self.may(&fields, "state_text", max::VALUE, false);
        if state_text.is_some() && fields.get("state").is_none() {
            self.say(
                "state_missing",
                fields.at("state_text"),
                format!("needs a state beside it: {}", names(&STATES)),
            );
        }
        let image = self.may(&fields, "image", max::VALUE, false);
        if let Some(image) = &image
            && !image.strip_prefix(MEDIA).is_some_and(|name| {
                !name.is_empty()
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            })
        {
            self.say(
                "image_unknown",
                fields.at("image"),
                "must be a picture named in the data you read (media:…), never an address",
            );
        }
        let url = fields
            .get("url")
            .and_then(|url| self.address(url, fields.at("url")));
        let group = self.may(&fields, "group", max::LABEL, false);
        Some(Item {
            title: title?,
            text,
            quote,
            value: amount,
            unit,
            state,
            state_text,
            image,
            url,
            group,
        })
    }

    fn table(&mut self, value: &Value, path: String) -> Option<Table> {
        let fields = self.object(value, path, &["type", "label", "columns", "rows"])?;
        let label = self.may(&fields, "label", max::LABEL, false);
        let entries = self.entries(&fields, "columns", 2, max::COLUMNS)?;
        let rows = self.entries(&fields, "rows", 0, max::ROWS)?;
        let mut columns = Vec::with_capacity(entries.len());
        for (index, entry) in entries.iter().enumerate() {
            let at = format!("{}[{index}]", fields.at("columns"));
            let Some(column) = self.object(entry, at, &["label", "unit"]) else {
                continue;
            };
            // The first column may have no name: its cells name the rows.
            let unnamed = index == 0 && column.get("label").is_some_and(|l| l == "");
            let label = if unnamed {
                Some(String::new())
            } else {
                self.need(&column, "label", max::VALUE, false)
            };
            let unit = self.may(&column, "unit", max::UNIT, false);
            columns.push(Column {
                label: label.unwrap_or_default(),
                unit,
            });
        }
        let mut read = Vec::with_capacity(rows.len());
        for (index, row) in rows.iter().enumerate() {
            let at = format!("{}[{index}]", fields.at("rows"));
            match row.as_array() {
                Some(cells) if cells.len() == entries.len() => {
                    let cells = cells.iter().enumerate().map(|(column, cell)| match cell {
                        Value::Null => None,
                        cell => self.scalar(cell, format!("{at}[{column}]"), max::CELL),
                    });
                    read.push(cells.collect());
                }
                _ => self.say(
                    "wrong_length",
                    at,
                    format!(
                        "must be a list of {} cells, one per column; null when missing",
                        entries.len()
                    ),
                ),
            }
        }
        Some(Table {
            label,
            columns,
            rows: read,
        })
    }

    fn chart(&mut self, value: &Value, path: String) -> Option<Chart> {
        let fields = self.object(
            value,
            path,
            &[
                "type", "label", "kind", "unit", "x", "series", "goal", "zone",
            ],
        )?;
        let label = self.may(&fields, "label", max::LABEL, false);
        let kind = self.required(&fields, "kind")?;
        let kind = self.word(kind, fields.at("kind"), &KINDS)?;
        let unit = self.may(&fields, "unit", max::UNIT, false);
        let (least, most) = match kind {
            ChartKind::Bar => (1, max::BARS),
            ChartKind::Line => (2, max::POINTS),
        };
        let entries = self.entries(&fields, "x", least, most)?;
        let mut x = Vec::with_capacity(entries.len());
        for (index, entry) in entries.iter().enumerate() {
            x.extend(self.scalar(entry, format!("{}[{index}]", fields.at("x")), max::VALUE));
        }
        let mut series = Vec::new();
        for (index, entry) in self
            .entries(&fields, "series", 1, max::SERIES)?
            .iter()
            .enumerate()
        {
            let at = format!("{}[{index}]", fields.at("series"));
            series.extend(self.series(entry, at, entries.len()));
        }
        let goal = fields.get("goal").and_then(|goal| {
            let goal = self.object(goal, fields.at("goal"), &["value", "label"])?;
            let label = self.need(&goal, "label", max::VALUE, false);
            let value = self.required(&goal, "value")?;
            Some(Goal {
                value: self.number(value, goal.at("value"))?,
                label: label?,
            })
        });
        let zone = fields
            .get("zone")
            .and_then(|zone| self.zone(zone, fields.at("zone")));
        Some(Chart {
            label,
            kind,
            unit,
            x,
            series,
            goal,
            zone,
        })
    }

    fn series(&mut self, value: &Value, path: String, points: usize) -> Option<Series> {
        let fields = self.object(value, path, &["name", "y"])?;
        let name = self.need(&fields, "name", max::VALUE, false);
        let entries = self.required(&fields, "y")?;
        let at = fields.at("y");
        let Some(entries) = entries.as_array().filter(|y| y.len() == points) else {
            self.say(
                "wrong_length",
                at,
                format!("must be a list of {points} values, one per x; null when missing"),
            );
            return None;
        };
        if entries.iter().all(Value::is_null) {
            self.say("empty", at, "holds no value; leave this series out");
            return None;
        }
        let y = entries
            .iter()
            .enumerate()
            .map(|(index, value)| match value {
                Value::Null => None,
                value => self.number(value, format!("{at}[{index}]")),
            });
        let y = y.collect();
        Some(Series { name: name?, y })
    }

    fn zone(&mut self, value: &Value, path: String) -> Option<Zone> {
        let zone = self.object(value, path, &["from", "to", "label", "state"])?;
        let label = self.need(&zone, "label", max::VALUE, false);
        let mut end = |name: &str| {
            let value = zone.get(name)?;
            self.number(value, zone.at(name))
        };
        let (from, to) = (end("from"), end("to"));
        let empty = zone.get("from").is_none() && zone.get("to").is_none();
        if empty || from.zip(to).is_some_and(|(from, to)| from >= to) {
            self.say(
                "wrong_value",
                zone.path.clone(),
                "needs from, to or both, on the scale of the values, from below to",
            );
        }
        let state = zone
            .get("state")
            .and_then(|state| self.word(state, zone.at("state"), &STATES));
        Some(Zone {
            from,
            to,
            label: label?,
            state,
        })
    }
}
