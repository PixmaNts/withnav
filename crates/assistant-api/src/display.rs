//! A display: information as data, drawn by the page and written as text for Telegram.
//!
//! These are the shapes only. `assistant_core::display` reads one from a model or a workflow run
//! (bounds, allowed drawing), writes its text and gives the schema an author follows. Reading here
//! is lenient on purpose: the page and a client keep what they know of a newer display.

use serde::{Deserialize, Serialize};

use crate::extension::{Open, Press};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Display {
    /// A few words. Empty only when the display was made from raw data, which has no author.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// One or two sentences that suffice alone. Empty as for `title`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    pub blocks: Vec<Block>,
    /// Buttons of the whole display. Only an approved extension's own views have any.
    #[serde(default, rename = "do", skip_serializing_if = "Vec::is_empty")]
    pub press: Vec<Press>,
}

/// A display as an answer carries it: who wrote it, and for each block who gave its figures.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    pub display: Display,
    /// As many as the blocks: the tool whose answer Bosco took the block's values from, or `null`
    /// for a block the model wrote.
    pub reads: Vec<Option<String>>,
    /// The persona that composed it; empty, as `model`, when Bosco read its figures again under
    /// the names of the data, without a model.
    pub author: String,
    /// The model that wrote it, as the owner named it.
    pub model: String,
    /// When it was written (RFC 3339).
    pub at: String,
}

/// One part of a display. A new kind of block is added here, never as HTML.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Block {
    Text(Text),
    List(List),
    Table(Table),
    Chart(Chart),
    Drawing(Drawing),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Text {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Paragraphs; `**bold**`, `` `code` `` and lines starting with `- ` are drawn, nothing else.
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<Tone>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    Warning,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct List {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub numbered: bool,
    /// Values and titles are written without loss: no rounded figure, an instant to its second.
    /// Set by Bosco on a list to choose from, where two offers must never read alike; no author
    /// may.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exact: bool,
    pub items: Vec<Item>,
}

/// One thing of a list. `do` and `open` are read only in a view of an extension the owner approved:
/// anywhere else an author who writes them is refused, so no answer of a model holds a button.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Words that come from outside, always drawn as a quotation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Scalar>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<State>,
    /// The state in the author's words (« trop longue »); without it Bosco shows its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_text: Option<String>,
    /// The name of a picture Bosco holds (`media:…`), never an address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// The web page this item is about, `http` or `https` only: a link that shows its site on the
    /// page, the address itself on Telegram.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The title this item and its neighbours stand under.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, rename = "do", skip_serializing_if = "Vec::is_empty")]
    pub press: Vec<Press>,
    /// What a touch on the item shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<Open>,
}

/// The only colours an author names, with the series of a chart.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Ok,
    Warn,
    Bad,
    Info,
    Off,
}

/// A number, or words. The unit is always a field beside it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Scalar {
    Number(f64),
    Text(String),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Table {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub columns: Vec<Column>,
    /// One cell per column, `null` when the value is missing. The first names the row.
    pub rows: Vec<Vec<Option<Scalar>>>,
    /// What a touch on each row shows, one per row; empty when no row opens anything.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open: Vec<Option<Open>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Column {
    /// May be empty for the first column only.
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Chart {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub kind: ChartKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    pub x: Vec<Scalar>,
    pub series: Vec<Series>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<Goal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone: Option<Zone>,
    /// What a touch on each `x` shows, one per `x`; empty when nothing opens.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open: Vec<Option<Open>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChartKind {
    Bar,
    Line,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Series {
    pub name: String,
    /// As many as `x`; `null` leaves a gap.
    pub y: Vec<Option<f64>>,
}

/// The value to reach, drawn across the chart.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Goal {
    pub value: f64,
    pub label: String,
}

/// A range of values that means something (« trop froid »), drawn behind the chart. One end may
/// be left out.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Zone {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<f64>,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<State>,
}

/// A picture Bosco shows as an image, never as a part of its page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Drawing {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub svg: String,
    /// What the drawing shows, for who does not see it, and on Telegram.
    pub alt: String,
}
