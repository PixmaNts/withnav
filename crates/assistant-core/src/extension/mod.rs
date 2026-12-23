//! Extensions: small programs a persona or the owner writes, that Bosco runs once the owner has
//! approved them. Here are the rules that need no input or output: the files a version holds, its
//! manifest, the rights the owner reads, the numbered steps of its data.
//!
//! The format is `api = 1` and only grows: a version approved today must still be read by a later
//! Bosco, because its owner has data in it.

mod input;
mod manifest;
mod rights;
mod schema;

use std::collections::BTreeMap;

pub use input::{Input, Kind, arguments};
pub use manifest::{Header, Manifest, Place, Reach, Tool, View, origin, within};
pub use rights::{abilities, rights};
pub use schema::{ClockError, no_clock, steps};

/// The files of one version, by name.
pub type Files = BTreeMap<String, String>;

pub const MANIFEST: &str = "extension.toml";
pub const PROGRAM: &str = "main.py";
pub const SCHEMA: &str = "schema.sql";
pub const TESTS: &str = "tests/";

/// The most a version weighs, all its files together.
pub const MAX_BYTES: usize = 256 * 1024;

/// Why `name` cannot be a file of an extension.
pub fn file_refusal(name: &str) -> Option<String> {
    let test = name
        .strip_prefix(TESTS)
        .and_then(|rest| rest.strip_suffix(".json"))
        .is_some_and(|stem| {
            (1..=60).contains(&stem.len())
                && stem
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        });
    match name {
        MANIFEST | PROGRAM | SCHEMA => None,
        _ if test => None,
        "persona.md" => Some(
            "persona.md: an extension cannot bring a persona yet; propose the persona itself"
                .to_owned(),
        ),
        "page.html" => Some(
            "page.html: an extension cannot bring its own HTML page yet; return a display from a view"
                .to_owned(),
        ),
        _ => Some(format!(
            "no file \"{name}\" in an extension; they are {MANIFEST}, {PROGRAM}, {SCHEMA} and {TESTS}<name>.json"
        )),
    }
}

/// Whether `id` can name an extension: it is a folder name and a part of an address.
pub fn valid_id(id: &str) -> bool {
    (2..=40).contains(&id.len())
        && id.starts_with(|c: char| c.is_ascii_lowercase())
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// What is wrong with the files as the version of `id` to come, before anything runs.
pub fn read(id: &str, files: &Files) -> Result<Manifest, Vec<String>> {
    let mut faults: Vec<String> = files.keys().filter_map(|name| file_refusal(name)).collect();
    let bytes: usize = files.values().map(String::len).sum();
    if bytes > MAX_BYTES {
        faults.push(format!(
            "an extension is at most {} KiB, this one is {}",
            MAX_BYTES / 1024,
            bytes.div_ceil(1024)
        ));
    }
    let text = |name: &str| files.get(name).map_or("", String::as_str);
    for name in [MANIFEST, PROGRAM] {
        if text(name).trim().is_empty() {
            faults.push(format!("{name} is missing"));
        }
    }
    if !valid_id(id) {
        faults.push("id: 2 to 40 lowercase letters, digits or dashes, a letter first".to_owned());
    }
    if !faults.is_empty() {
        return Err(faults);
    }
    if let Err(fault) = steps(text(SCHEMA)) {
        faults.push(fault);
    }
    match Manifest::read(id, text(MANIFEST), text(PROGRAM)) {
        Ok(manifest) if faults.is_empty() => Ok(manifest),
        Ok(_) => Err(faults),
        Err(more) => {
            faults.extend(more);
            Err(faults)
        }
    }
}

#[cfg(test)]
mod tests;
