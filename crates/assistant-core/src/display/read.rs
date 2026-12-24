//! From JSON to a [`Display`], refusing what the format does not hold. Every problem is told, each
//! with its path, because an author corrects one answer, not one field at a time.

use super::words::{dated, hidden};
use super::{drawing, limits as max};
use crate::extension::{Kind, Manifest, arguments};
use assistant_api::display::{
    Block, Chart, ChartKind, Column, Display, Drawing, Goal, Item, List, Scalar, Series, State,
    Table, Text, Tone, Zone,
};
use assistant_api::extension::{Open, Press, TaskOffer};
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
/// The most buttons beside one item or under one view: more is a menu, not a gesture.
const BUTTONS: usize = 6;
/// How many times more lines a view may hold than an answer: a statement of the bank has two
/// hundred, and the page folds what follows the first ones.
const LONGER: usize = 5;
/// How a picture Bosco holds is named.
pub(super) const MEDIA: &str = "media:";

/// Read a display an author wrote, or every problem found in it.
pub fn read(value: &Value) -> Result<Display, Vec<Diagnostic>> {
    read_as(value, None)
}

/// Read what a view of the extension `of` returned. It may hold buttons that call the extension's
/// own tools and touches that open its own views, each checked against its manifest.
///
/// A program was right on the day it was approved and then meets data nobody wrote it for: a title
/// of three hundred letters, a statement of two hundred lines, a tab in a label. Those are cut or
/// cleaned here, where the same thing from a model that is still answering is refused: the owner
/// would lose his whole page for one line of it.
pub fn read_view(value: &Value, of: &Manifest) -> Result<Display, Vec<Diagnostic>> {
    read_as(value, Some(of))
}

fn read_as(value: &Value, of: Option<&Manifest>) -> Result<Display, Vec<Diagnostic>> {
    let mut problems = Problems(Vec::new(), of);
    let display = problems.display(value);
    match display {
        Some(display) if problems.0.is_empty() => Ok(display),
        _ => {
            problems.0.truncate(PROBLEMS);
            Err(problems.0)
        }
    }
}

/// The problems found so far, and the extension whose view is read, if it is one.
struct Problems<'m>(Vec<Diagnostic>, Option<&'m Manifest>);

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

impl Problems<'_> {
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
        if self.1.is_some() && !path.is_empty() {
            // The words of the program, but not what it copied from outside.
            let own = ["title", "summary", "label", "text"]
                .iter()
                .any(|name| path == *name || path.ends_with(&format!(".{name}")));
            let text = cleaned(text, most, lines);
            let text = if own {
                cleaned(&dated(&text), most, lines)
            } else {
                text
            };
            return Some(text).filter(|text| !text.is_empty());
        }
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
        let text = self.string(value, fields.at(name), most, lines);
        if text.is_none() && value.is_string() && self.1.is_some() {
            if fields.path.is_empty() {
                self.say("empty", fields.at(name), "must not be empty");
                return None;
            }
            return Some("…".to_owned());
        }
        text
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
            if self.1.is_some() {
                return None;
            }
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
        let most = match self.1 {
            Some(_) if matches!(name, "items" | "rows") => most * LONGER,
            _ => most,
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
        let mut known = vec!["title", "summary", "blocks"];
        known.extend(self.1.map(|_| "do"));
        let fields = self.object(value, String::new(), &known)?;
        let title = self.need(&fields, "title", max::TITLE, false);
        let summary = self.need(&fields, "summary", max::SUMMARY, false);
        let press = self.presses(&fields);
        let least = usize::from(self.1.is_none());
        let blocks = self.entries(&fields, "blocks", least, max::BLOCKS)?;
        let blocks: Vec<Option<Block>> = blocks
            .iter()
            .enumerate()
            .map(|(at, block)| self.block(block, format!("blocks[{at}]")))
            .collect();
        Some(Display {
            title: title?,
            summary: summary?,
            // A block of a view that has nothing to draw is left out without a word.
            blocks: if self.1.is_some() {
                blocks.into_iter().flatten().collect()
            } else {
                blocks.into_iter().collect::<Option<_>>()?
            },
            press,
        })
    }

    /// `open`: a view of the extension and its inputs.
    fn target(&mut self, value: &Value, path: String) -> Option<Open> {
        let of = self.1?;
        let fields = self.object(value, path, &["view", "with"])?;
        let name = self.required(&fields, "view")?.as_str().unwrap_or_default();
        let Some(view) = of.view(name) else {
            let views: Vec<&str> = of.views.iter().map(|view| view.name.as_str()).collect();
            self.say(
                "unknown_view",
                fields.at("view"),
                format!("must be a view of the manifest: {}", views.join(", ")),
            );
            return None;
        };
        let given = self.given(&fields)?;
        if let Err(faults) = arguments(&view.input, &given) {
            self.say("wrong_input", fields.at("with"), faults.join("; "));
        }
        Some(Open {
            view: name.to_owned(),
            with: given,
        })
    }

    /// The `open` of each row or bar, `null` where nothing opens.
    fn targets(&mut self, fields: &Fields, entries: usize) -> Vec<Option<Open>> {
        let Some(value) = fields.get("open") else {
            return Vec::new();
        };
        let at = fields.at("open");
        let Some(targets) = value.as_array().filter(|list| list.len() == entries) else {
            self.say(
                "wrong_length",
                at,
                format!("must be a list of {entries}, one per entry; null where nothing opens"),
            );
            return Vec::new();
        };
        targets
            .iter()
            .enumerate()
            .map(|(index, target)| match target {
                Value::Null => None,
                target => self.target(target, format!("{at}[{index}]")),
            })
            .collect()
    }

    fn given(&mut self, fields: &Fields) -> Option<Map<String, Value>> {
        match fields.get("with") {
            None => Some(Map::new()),
            Some(Value::Object(with)) => Some(with.clone()),
            Some(_) => {
                self.say("wrong_type", fields.at("with"), "must be an object");
                None
            }
        }
    }

    /// `do`: the buttons of an item or of the whole display.
    fn presses(&mut self, fields: &Fields) -> Vec<Press> {
        let Some(value) = self.1.and(fields.get("do")) else {
            return Vec::new();
        };
        let at = fields.at("do");
        let Some(entries) = value.as_array().filter(|list| list.len() <= BUTTONS) else {
            let most = format!("must be a list of at most {BUTTONS} buttons");
            self.say("wrong_length", at, most);
            return Vec::new();
        };
        entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| self.press(entry, format!("{at}[{index}]")))
            .collect()
    }

    fn press(&mut self, value: &Value, path: String) -> Option<Press> {
        let of = self.1?;
        if value.get("task").is_some() {
            // No label of its own: the words of this button are Bosco's, and say what it does.
            let fields = self.object(value, path, &["task"])?;
            let task = self.object(fields.get("task")?, fields.at("task"), &["title", "due"])?;
            let title = self.need(&task, "title", max::ITEM_TITLE, false)?;
            let due = self.may(&task, "due", max::VALUE, false);
            if due
                .as_deref()
                .is_some_and(|due| due.len() != 10 || due.parse::<jiff::civil::Date>().is_err())
            {
                self.say(
                    "wrong_value",
                    task.at("due"),
                    "must be a date such as \"2026-12-31\"",
                );
                return None;
            }
            return Some(Press {
                task: Some(TaskOffer { title, due }),
                ..Press::default()
            });
        }
        let fields = self.object(value, path, &["tool", "with", "label", "choices"])?;
        let name = self.required(&fields, "tool")?.as_str().unwrap_or_default();
        let Some(tool) = of.tool(name) else {
            let tools: Vec<&str> = of.tools.iter().map(|tool| tool.name.as_str()).collect();
            self.say(
                "unknown_tool",
                fields.at("tool"),
                format!("must be a tool of the manifest: {}", tools.join(", ")),
            );
            return None;
        };
        let with = self.given(&fields)?;
        for input in tool.input.iter().filter(|i| i.kind == Kind::File) {
            if with.contains_key(&input.name) {
                self.say(
                    "wrong_input",
                    fields.at("with"),
                    format!(
                        "\"{}\" is a file, which only the owner gives: leave it out, Bosco asks him for it",
                        input.name
                    ),
                );
                return None;
            }
        }
        // An input left out is one Bosco asks for; `null` is an optional one he is not asked.
        let (asked, given): (Vec<_>, Vec<_>) = tool
            .input
            .iter()
            .cloned()
            .partition(|input| !with.contains_key(&input.name));
        let mut known = with.clone();
        known.retain(|name, _| tool.input.iter().any(|input| input.name == *name));
        if known.len() < with.len() {
            let names: Vec<&str> = tool.input.iter().map(|i| i.name.as_str()).collect();
            let known = format!("only takes {}", names.join(", "));
            self.say("wrong_input", fields.at("with"), known);
        }
        if let Err(faults) = arguments(&given, &known) {
            self.say("wrong_input", fields.at("with"), faults.join("; "));
        }
        let choices = fields.get("choices").and_then(Value::as_object);
        let asks = asked
            .iter()
            .map(|input| {
                let offered: Vec<String> = choices
                    .and_then(|choices| choices.get(&input.name))
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|choice| choice.as_str().map(str::to_owned))
                    .collect();
                let mut field = input.field();
                if input.kind == Kind::String && !offered.is_empty() {
                    field.kind = "choice".to_owned();
                    field.choices = offered;
                }
                field
            })
            .collect();
        Some(Press {
            tool: Some(name.to_owned()),
            label: Some(
                self.may(&fields, "label", max::VALUE, false)
                    .unwrap_or_else(|| tool.label.clone()),
            ),
            with,
            asks,
            task: None,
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
            // Only Bosco writes a list to choose from.
            exact: false,
            items,
        })
    }

    fn item(&mut self, value: &Value, path: String) -> Option<Item> {
        let mut known = vec![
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
        ];
        if self.1.is_some() {
            known.extend(["do", "open"]);
        }
        let fields = self.object(value, path, &known)?;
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
        let mut image = self.may(&fields, "image", max::VALUE, false);
        if self.1.is_some() {
            image = image.filter(|image| image.starts_with(MEDIA));
        }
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
        let press = self.presses(&fields);
        let open = self
            .1
            .and(fields.get("open"))
            .and_then(|open| self.target(open, fields.at("open")));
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
            press,
            open,
        })
    }

    fn table(&mut self, value: &Value, path: String) -> Option<Table> {
        let mut known = vec!["type", "label", "columns", "rows"];
        known.extend(self.1.map(|_| "open"));
        let fields = self.object(value, path, &known)?;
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
        let open = self.targets(&fields, rows.len());
        Some(Table {
            label,
            columns,
            rows: read,
            open,
        })
    }

    fn chart(&mut self, value: &Value, path: String) -> Option<Chart> {
        let mut known = vec![
            "type", "label", "kind", "unit", "x", "series", "goal", "zone",
        ];
        known.extend(self.1.map(|_| "open"));
        let fields = self.object(value, path, &known)?;
        // A view with no figure yet, or with one: nothing to draw, and one bar.
        let points = self.1.and(fields.get("x")).and_then(Value::as_array);
        if points.is_some_and(Vec::is_empty) {
            return None;
        }
        let label = self.may(&fields, "label", max::LABEL, false);
        let kind = self.required(&fields, "kind")?;
        let mut kind = self.word(kind, fields.at("kind"), &KINDS)?;
        if points.is_some_and(|x| x.len() == 1) {
            kind = ChartKind::Bar;
        }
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
        if series.is_empty() {
            return None;
        }
        let open = self.targets(&fields, entries.len());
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
            open,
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
            if self.1.is_some() {
                return None;
            }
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

/// `text` on one line (or several) without the characters that hide or reorder, cut at `most`.
fn cleaned(text: &str, most: usize, lines: bool) -> String {
    let plain: String = text
        .chars()
        .map(|c| {
            if hidden(c) && !(lines && c == '\n') {
                ' '
            } else {
                c
            }
        })
        .collect();
    let plain = plain.trim();
    if plain.chars().count() <= most {
        return plain.to_owned();
    }
    let mut cut: String = plain.chars().take(most.saturating_sub(1)).collect();
    cut.push('…');
    cut
}
