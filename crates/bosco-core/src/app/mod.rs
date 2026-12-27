//! Apps: small programs a persona or the owner writes, that Bosco runs once the owner has
//! approved them. Here are the rules that need no input or output: the files a version holds, its
//! manifest, the rights the owner reads, the numbered steps of its data.
//!
//! The format is `api = 1` and only grows: a version approved today must still be read by a later
//! Bosco, because its owner has data in it.

pub(crate) mod act;
pub(crate) mod input;
pub mod look;
pub(crate) mod manifest;
pub(crate) mod page;
pub(crate) mod rights;
pub(crate) mod schema;
pub(crate) mod trigger;
pub(crate) mod workflow;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub use act::Sends;
pub use input::Input;
pub use input::{Kind, arguments};
pub use manifest::Tool;
pub use manifest::{Header, Manifest, Place, Reach, View, origin, within};
pub use rights::{abilities, reader, rights};
pub use rights::{changed_program, changed_triggers, renamed_triggers};
pub use schema::steps;
pub use trigger::{Form, MAX_TRIGGERS, MESSAGE_TEXT, MESSAGE_TITLE, When};
pub use trigger::{ModelStep, Trigger, message};
pub use workflow::reaches_outside;
pub use workflow::{Access, SERVER as WORKFLOW_SERVER, fit, schema as workflow_schema};

/// The model a persona answers with now, as the owner reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelNow {
    pub model: String,
    pub provider: Option<String>,
    /// Whether the persona keeps to this model: nothing else reads what it reads.
    pub only: bool,
}

/// The files of one version, by name.
pub type Files = BTreeMap<String, String>;

/// What the owner approved of one tool of an MCP server, beside its name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolPin {
    /// The digest of its server and of what that server declared: another one is another tool.
    pub declaration: String,
    /// Its server does not declare that it only reads, and the owner allowed it by name.
    pub acts: bool,
}

/// The tools a version may call, by `server__tool`, as they were when the owner approved it.
pub type Tools = BTreeMap<String, ToolPin>;

pub const MANIFEST: &str = "app.toml";
pub const PROGRAM: &str = "main.py";
pub const SCHEMA: &str = "schema.sql";
pub const TESTS: &str = "tests/";
/// The one HTML page a version may bring.
pub const PAGE: &str = "page.html";

/// The most a version weighs, all its files together.
pub const MAX_BYTES: usize = 256 * 1024;

/// Why `name` cannot be a file of an app.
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
        MANIFEST | PROGRAM | SCHEMA | PAGE => None,
        _ if test => None,
        "persona.md" => Some(
            "persona.md: an app cannot bring a persona yet; propose the persona itself".to_owned(),
        ),
        _ => Some(format!(
            "no file \"{name}\" in an app; they are {MANIFEST}, {PROGRAM}, {SCHEMA}, {PAGE} and {TESTS}<name>.json"
        )),
    }
}

/// Whether `id` can name an app: it is a folder name and a part of an address.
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
            "an app is at most {} KiB, this one is {}",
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
    let keeps = match steps(text(SCHEMA)) {
        Ok(steps) => !steps.is_empty(),
        Err(fault) => {
            faults.push(fault);
            false
        }
    };
    if files.contains_key(PAGE) {
        faults.extend(page::faults(text(PAGE)));
    }
    let read = Manifest::read(id, text(MANIFEST), text(PROGRAM));
    if let Ok(manifest) = &read {
        let named = manifest.views.iter().any(|view| view.html.is_some());
        match (named, files.contains_key(PAGE)) {
            (true, false) => {
                faults.push(format!("there is no file \"{PAGE}\", which a view names"))
            }
            (false, true) => faults.push(format!(
                "{PAGE}: no view names it: html = \"{PAGE}\" under a view of the bar"
            )),
            _ => {}
        }
    }
    match read {
        Ok(manifest) if faults.is_empty() => Ok(Manifest { keeps, ..manifest }),
        Ok(_) => Err(faults),
        Err(more) => {
            faults.extend(more);
            Err(faults)
        }
    }
}
