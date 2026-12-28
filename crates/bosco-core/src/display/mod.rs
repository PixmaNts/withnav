//! Displays: information as data. An author (a model, a workflow run, later an app) gives a
//! title, a sentence and blocks; the page draws them, and [`text`] writes them for Telegram.
//!
//! [`read`] is the only way in for something an author made: it refuses what the format does not
//! hold and says where, so a model can correct itself. [`of_data`] makes a display of any JSON
//! value, for a question whose context nobody laid out: data, never read as a display nor drawn as
//! one, whatever its shape, because a mail can be written in any shape.
//!
//! [`fill`] is [`read`] for an author who read something first: a block may name an answer Bosco
//! holds and where its values are in it, and Bosco takes them itself, so a figure the model could
//! have mistyped and one it could not are told apart.

pub(crate) mod data;
pub(crate) mod drawing;
pub(crate) mod from;
pub(crate) mod read;
pub(crate) mod schema;
pub(crate) mod text;
pub(crate) mod words;

pub use crate::api::display::Answer;
pub use crate::api::display::Display;
pub use data::of_data;
pub use from::{Filled, fill};
pub use from::{Held, Read, values_only};
pub use read::{read, read_view};
pub use schema::{schema, schema_with_reads};
pub use text::text;
pub use text::{answer_text, literal_text};
pub use words::{
    OWN_READS, dated, exact, instant, invisible, number, origin, tool_name, visible, words,
};

/// The bounds of the format, in characters or in entries. The reader and the schema both use them.
pub mod limits {
    pub const TITLE: usize = 120;
    pub const SUMMARY: usize = 400;
    pub const BLOCKS: usize = 12;
    pub const LABEL: usize = 120;
    pub const TEXT: usize = 4000;
    pub const ITEMS: usize = 100;
    pub const ITEM_TITLE: usize = 200;
    pub const ITEM_TEXT: usize = 600;
    /// A value in words, a state in words.
    pub const VALUE: usize = 60;
    pub const UNIT: usize = 16;
    pub const URL: usize = 2000;
    pub const COLUMNS: usize = 8;
    pub const ROWS: usize = 100;
    pub const CELL: usize = 200;
    pub const BARS: usize = 40;
    pub const POINTS: usize = 366;
    pub const SERIES: usize = 4;
    pub const SVG_BYTES: usize = 64 * 1024;
    pub const ALT: usize = 600;
    /// The largest number either way: past it a double no longer holds every integer.
    pub const NUMBER: f64 = 1e15;
}
