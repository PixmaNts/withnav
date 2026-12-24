//! A display as text, for Telegram and for whoever does not see it: the same data, in the order it
//! is drawn, cut honestly when it is too long.

use super::words::{exact_number, exact_words, number, origin, words};
use crate::time::zone::Zone;
use assistant_api::display::{Answer, Block, Chart, ChartKind, Display, Item, Scalar, State, Tone};

/// The most entries of one block before the rest is counted: a phone shows about this many.
const ENTRIES: usize = 20;
/// The most points of a curve told one by one.
const POINTS: usize = 8;
const MISSING: &str = "—";
const CONTINUED: &str = "La suite est dans Bosco.";

/// `display` in at most `max` UTF-16 units, which is how Telegram counts.
pub fn text(display: &Display, zone: &dyn Zone, max: usize) -> String {
    write(display, zone, max, plain, &[])
}

/// The same for an answer: it opens with who composed it, which a long one never loses, and each
/// block ends with who gave it. An answer without an author was read again without a model.
pub fn answer_text(answer: &Answer, zone: &dyn Zone, max: usize) -> String {
    let named = !answer.author.is_empty();
    let head = match answer.author.as_str() {
        "" => String::new(),
        author => {
            let author = if author == "coordinator" {
                "Coordinateur"
            } else {
                author
            };
            format!("Réponse composée par {author}, {}\n\n", answer.model)
        }
    };
    let mut display = answer.display.clone();
    // Bosco's own warnings open with « ⚠️ ». Until 23 December 2026 the model's did too, so a mail
    // it repeated (« Votre compte est bloqué ») read on the phone as one of them.
    for block in &mut display.blocks {
        if let Block::Text(text) = block
            && text.tone.take().is_some()
        {
            let label = text.label.take();
            let label = label.map_or(String::new(), |label| format!(" : {label}"));
            text.label = Some(format!("Avertissement du modèle{label}"));
        }
    }
    let marks: Vec<String> = answer
        .reads
        .iter()
        .enumerate()
        .map(|(index, read)| {
            let unit = display.blocks.get(index).is_some_and(has_unit);
            format!("({})", origin(read.as_deref(), named, unit))
        })
        .collect();
    let room = max.saturating_sub(size(&head));
    head + &write(&display, zone, room, plain, &marks)
}

/// Whether a unit stands in `block`. The page says it the same way (`hasUnit` in `display.tsx`).
fn has_unit(block: &Block) -> bool {
    match block {
        Block::List(list) => list.items.iter().any(|item| item.unit.is_some()),
        Block::Table(table) => table.columns.iter().any(|column| column.unit.is_some()),
        Block::Chart(chart) => chart.unit.is_some(),
        Block::Text(_) | Block::Drawing(_) => false,
    }
}

/// The same for data nobody laid out ([`super::of_data`]), whose texts are kept letter for letter:
/// without its marks, « 2**3 » reads « 23 ».
pub fn literal_text(display: &Display, zone: &dyn Zone, max: usize) -> String {
    write(display, zone, max, str::to_owned, &[])
}

/// How the text of a block is written: without its marks, or as it is.
type Marks = fn(&str) -> String;

/// `ends` closes each block with a line of its own, when there is one for it.
fn write(display: &Display, zone: &dyn Zone, max: usize, marks: Marks, ends: &[String]) -> String {
    let mut out = Out {
        text: String::new(),
        left: max,
    };
    let mut blocks = display
        .blocks
        .iter()
        .enumerate()
        .map(|(index, block)| Lines {
            end: ends.get(index).map(|end| format!("\n{end}")),
            ..lines(block, zone, marks)
        })
        .collect::<Vec<_>>();
    let head: Vec<String> = [&display.title, &display.summary]
        .into_iter()
        .filter(|line| !line.is_empty())
        .cloned()
        .collect();
    if !head.is_empty() {
        blocks.insert(
            0,
            Lines {
                head: head.join("\n"),
                ..Lines::default()
            },
        );
    }
    let count = blocks.len();
    for (index, block) in blocks.into_iter().enumerate() {
        // Room for the last line, unless nothing can follow this block.
        let reserve = if index + 1 < count {
            size(CONTINUED) + 2
        } else {
            0
        };
        if !out.block(&block, index > 0, reserve) {
            if index + 1 < count || out.text.is_empty() {
                out.push("\n\n");
                out.push(CONTINUED);
            }
            break;
        }
    }
    out.text
}

fn size(text: &str) -> usize {
    text.encode_utf16().count()
}

/// A block as text: what stands first, then entries that are counted when they do not fit.
#[derive(Default)]
struct Lines {
    head: String,
    entries: Vec<String>,
    /// Its last line, written even when entries had to be counted.
    end: Option<String>,
}

struct Out {
    text: String,
    left: usize,
}

impl Out {
    fn push(&mut self, text: &str) {
        let text = if self.text.is_empty() {
            text.trim_start_matches('\n')
        } else {
            text
        };
        if size(text) <= self.left {
            self.left -= size(text);
            self.text.push_str(text);
        }
    }

    /// Write `block`, keeping `reserve` units; false when a part of it had to be left out for
    /// want of room, after which nothing else fits either.
    fn block(&mut self, block: &Lines, apart: bool, reserve: usize) -> bool {
        let end = block.end.as_deref().unwrap_or_default();
        let room = self.left.saturating_sub(reserve + size(end));
        let gap = if apart { "\n\n" } else { "" };
        let mut written = format!("{gap}{}", block.head);
        if size(&written) > room {
            // A paragraph longer than what is left: its beginning, marked as cut.
            let keep = room.saturating_sub(size(gap) + 1);
            let mut cut = String::from(gap);
            let mut used = 0;
            for c in block.head.chars() {
                used += c.len_utf16();
                if used > keep {
                    break;
                }
                cut.push(c);
            }
            if keep > 0 {
                cut.push('…');
                cut.push_str(end);
                self.push(&cut);
            }
            return false;
        }
        let total = block.entries.len();
        // One entry too many is written: « et 1 autre » would take its place.
        let most = if total > ENTRIES + 1 { ENTRIES } else { total };
        for (index, entry) in block.entries.iter().enumerate() {
            let line = if written.trim_start_matches('\n').is_empty() {
                entry.clone()
            } else {
                format!("\n{entry}")
            };
            let more = others(total - index - 1);
            let tail = if index + 1 < total { size(&more) } else { 0 };
            let fits = size(&written) + size(&line) + tail <= room;
            if !fits || index == most {
                written.push_str(&others(total - index));
                written.push_str(end);
                self.push(&written);
                return fits;
            }
            written.push_str(&line);
        }
        written.push_str(end);
        self.push(&written);
        true
    }
}

fn others(count: usize) -> String {
    let word = if count == 1 { "autre" } else { "autres" };
    format!("\n… et {count} {word}")
}

fn lines(block: &Block, zone: &dyn Zone, marks: Marks) -> Lines {
    match block {
        Block::Text(text) => {
            let body = marks(&text.text);
            let label = match (text.tone, &text.label) {
                (Some(Tone::Warning), label) => {
                    format!("⚠️ {}\n", label.as_deref().unwrap_or("Attention"))
                }
                (None, Some(label)) => format!("{label}\n"),
                (None, None) => String::new(),
            };
            Lines {
                head: format!("{label}{body}"),
                ..Lines::default()
            }
        }
        Block::List(list) => {
            let mut group = None;
            let entries: Vec<String> = list
                .items
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    let mark = if list.numbered {
                        format!("{}.", index + 1)
                    } else {
                        "•".into()
                    };
                    let line = self::item(item, &mark, zone, marks, list.exact);
                    let title = item.group.as_ref().filter(|_| item.group != group);
                    let line = match title {
                        Some(title) => format!("{title}\n{line}"),
                        None => line,
                    };
                    group.clone_from(&item.group);
                    line
                })
                .collect();
            block_of(list.label.as_deref(), entries)
        }
        Block::Table(table) => {
            let entries = table
                .rows
                .iter()
                .map(|row| {
                    let cells: Vec<String> = row
                        .iter()
                        .zip(&table.columns)
                        .map(|(cell, column)| amount(cell.as_ref(), column.unit.as_deref(), zone))
                        .collect();
                    let facts: Vec<String> = table
                        .columns
                        .iter()
                        .zip(&cells)
                        .skip(1)
                        .map(|(column, cell)| format!("{} : {cell}", column.label))
                        .collect();
                    let name = cells.first().map_or(MISSING, String::as_str);
                    if facts.is_empty() {
                        return format!("• {name}");
                    }
                    format!("• {name}\n   {}", facts.join(" · "))
                })
                .collect();
            block_of(table.label.as_deref(), entries)
        }
        Block::Chart(chart) => {
            let mut entries = if chart.kind == ChartKind::Line && chart.x.len() > POINTS {
                curve(chart, zone)
            } else {
                points(chart, zone)
            };
            let unit = chart.unit.as_deref();
            if let Some(goal) = &chart.goal {
                entries.push(format!("{} : {}", goal.label, number(goal.value, unit)));
            }
            if let Some(range) = &chart.zone {
                let end = |value: f64| number(value, unit);
                let range_text = match (range.from, range.to) {
                    (Some(from), Some(to)) => format!("de {} à {}", end(from), end(to)),
                    (Some(from), None) => format!("à partir de {}", end(from)),
                    (None, Some(to)) => format!("jusqu’à {}", end(to)),
                    (None, None) => MISSING.to_owned(),
                };
                entries.push(format!("{} : {range_text}", range.label));
            }
            block_of(chart.label.as_deref(), entries)
        }
        Block::Drawing(drawing) => {
            let label = drawing.label.as_deref().unwrap_or("Dessin");
            Lines {
                head: format!("{label} : {}", drawing.alt),
                ..Lines::default()
            }
        }
    }
}

fn block_of(label: Option<&str>, entries: Vec<String>) -> Lines {
    let label = label.unwrap_or_default();
    if entries.is_empty() {
        let gap = if label.is_empty() { "" } else { "\n" };
        return Lines {
            head: format!("{label}{gap}Rien."),
            ..Lines::default()
        };
    }
    Lines {
        head: label.to_owned(),
        entries,
        end: None,
    }
}

fn amount(value: Option<&Scalar>, unit: Option<&str>, zone: &dyn Zone) -> String {
    match value {
        Some(Scalar::Number(value)) => number(*value, unit),
        Some(Scalar::Text(text)) => words(text, zone),
        None => MISSING.to_owned(),
    }
}

/// What a state says when its author gave no words. The page's `STATE_FR` says the same.
fn state(state: State) -> &'static str {
    match state {
        State::Ok => "en ordre",
        State::Warn => "à surveiller",
        State::Bad => "problème",
        State::Info => "à savoir",
        State::Off => "à l’arrêt",
    }
}

fn item(item: &Item, mark: &str, zone: &dyn Zone, marks: Marks, exact: bool) -> String {
    let named = if exact { exact_words } else { words };
    let mut line = format!("{mark} {}", named(&item.title, zone));
    if let Some(value) = &item.value {
        let said = match value {
            Scalar::Number(value) if exact => exact_number(*value),
            Scalar::Text(text) if exact => exact_words(text, zone),
            value => amount(Some(value), item.unit.as_deref(), zone),
        };
        line.push_str(&format!(" : {said}"));
    }
    if let Some(known) = item.state {
        line.push_str(&format!(
            " ({})",
            item.state_text.as_deref().unwrap_or(state(known))
        ));
    }
    let indented = |text: &str| text.replace('\n', "\n   ");
    if let Some(text) = &item.text {
        line.push_str(&format!("\n   {}", indented(&marks(&named(text, zone)))));
    }
    if let Some(quote) = &item.quote {
        line.push_str(&format!("\n   « {} »", indented(quote)));
    }
    if let Some(url) = &item.url {
        line.push_str(&format!("\n   {url}"));
    }
    line
}

/// Each `x` with its value; the other series in brackets, by name.
fn points(chart: &Chart, zone: &dyn Zone) -> Vec<String> {
    let unit = chart.unit.as_deref();
    let value = |series: usize, index: usize| {
        chart.series[series].y[index].map_or(MISSING.to_owned(), |y| number(y, unit))
    };
    (0..chart.x.len())
        .map(|index| {
            let mut line = format!("• {} : ", amount(Some(&chart.x[index]), None, zone));
            if chart.series.len() == 1 {
                line.push_str(&value(0, index));
                return line;
            }
            let all: Vec<String> = (0..chart.series.len())
                .map(|series| format!("{} ({})", value(series, index), chart.series[series].name))
                .collect();
            line.push_str(&all.join(", "));
            line
        })
        .collect()
}

/// A long curve: where each series starts, ends, and its lowest and highest points.
fn curve(chart: &Chart, zone: &dyn Zone) -> Vec<String> {
    chart
        .series
        .iter()
        .map(|series| {
            let at = |(index, value): (usize, f64)| {
                let x = amount(chart.x.get(index), None, zone);
                format!("{} ({x})", number(value, chart.unit.as_deref()))
            };
            let known = || {
                series
                    .y
                    .iter()
                    .enumerate()
                    .filter_map(|(index, y)| y.map(|y| (index, y)))
            };
            let by = |a: &(usize, f64), b: &(usize, f64)| a.1.total_cmp(&b.1);
            let ends = known().next().zip(known().next_back());
            let range = known().min_by(by).zip(known().max_by(by));
            match ends.zip(range) {
                Some(((first, last), (low, high))) => format!(
                    "• {} : {}, puis {} ; de {} à {}",
                    series.name,
                    at(first),
                    at(last),
                    at(low),
                    at(high)
                ),
                None => format!("• {} : {MISSING}", series.name),
            }
        })
        .collect()
}

/// The text of a block without its marks: Telegram receives plain text.
fn plain(text: &str) -> String {
    text.lines()
        .map(|line| match line.strip_prefix("- ") {
            Some(rest) => format!("• {rest}"),
            None => line.to_owned(),
        })
        .collect::<Vec<_>>()
        .join("\n")
        .replace("**", "")
        .replace('`', "")
}
