//! An approved source definition installed as an event source: the event kind `source.<id>@1`,
//! built by the server from the declared object payload schema, and the `http_input` source row
//! whose active version and generation each approval writes.
//!
//! The definition stays in `definition_version` under `target_kind='source'` and the
//! namespaced target id `source.<id>`; the source row carries the current active version, the
//! generation (advanced on every approval) and whether the owner stopped it. Health lives in the
//! existing `source` columns and is never touched by an approval.

use crate::engine::reading::quoted;
use assistant_api::web::SourceItem;
use assistant_core::time::cron::Schedule;
use serde_json::{Value, json};

use crate::store::definitions::StoredDefinition;

/// The kind of a source definition document, as `assistant-core` validates it.
pub(crate) const KIND: &str = "source";
/// The `definition_version` and `definition_change` target kind a source is stored under.
pub(crate) const TARGET_KIND: &str = "source";
/// The `source.kind` of an installed HTTP input.
pub(crate) const SOURCE_KIND: &str = "http_input";
/// The one version of a source's event kind: `source.<id>@1`.
pub(crate) const EVENT_KIND_VERSION: i64 = 1;

/// The prefix of every installed source's id.
pub(crate) const ID_PREFIX: &str = "source.";

/// The target id and source row id of a source with definition id `id`: `source.<id>`.
pub(crate) fn target_id(id: &str) -> String {
    format!("{ID_PREFIX}{id}")
}

/// The active definition of an installed source, read for one scheduled run.
#[derive(Clone, Debug, PartialEq)]
pub struct ActiveSource {
    pub id: String,
    pub version: i64,
    /// The approval generation the run is bound to; an approval advances it.
    pub generation: i64,
    pub definition: Value,
}

/// One due schedule occurrence claimed for an active source: the occurrence text and the
/// active definition generation and version the claim was made at.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceClaim {
    pub occurrence: String,
    pub generation: i64,
    pub version: i64,
}

/// What admitting one source event did.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SourceAdmission {
    /// A new event was stored; its admission id.
    Admitted { admission_id: i64 },
    /// An event with that id was already admitted for this source: the first admission's id.
    Duplicate { admission_id: i64 },
    /// The source is stopped: nothing was admitted.
    Stopped,
    /// Another approval advanced the generation: nothing was admitted.
    Superseded,
}

/// What stopping a source came to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SourceStop {
    /// Stopped now, or already stopped at that generation: the source as it is.
    Stopped(SourceItem),
    /// The source is at another generation than the one the owner saw.
    GenerationChanged(SourceItem),
    /// No HTTP input source has that id.
    Missing,
}

/// The object payload schema a validated source definition declares.
pub(crate) fn payload(definition: &Value) -> &Value {
    &definition["event"]["payload"]
}

/// The server-built event kind definition of `target_id`: `server_built` lets the proposal
/// catalogue expose its payload schema to a subscribing workflow.
pub(crate) fn kind_definition(
    target_id: &str,
    definition: &Value,
) -> Result<StoredDefinition, String> {
    let label = definition["description"].as_str().unwrap_or("source");
    let value = json!({
        "lang": 1,
        "kind": "event_kind",
        "id": target_id,
        "version": EVENT_KIND_VERSION,
        "server_built": true,
        "label": label,
        "payload": payload(definition),
    });
    StoredDefinition::of(target_id, &value)
}

/// The source's schedule in the same plain-French sentence a workflow's question shows.
pub(crate) fn schedule_sentence(definition: &Value) -> Option<String> {
    let schedule = Schedule::parse(
        definition["schedule"]["expression"].as_str()?,
        definition["schedule"]["timezone"].as_str()?,
        None,
    )
    .ok()?;
    Some(crate::cron::sentence(&schedule))
}

/// The source in one sentence the question shows: what it reads, from where and when.
pub(crate) fn sentence(definition: &Value) -> String {
    let description = definition["description"].as_str().unwrap_or_default();
    let url = definition["fetch"]["url"].as_str().unwrap_or_default();
    let when = definition["schedule"]["expression"]
        .as_str()
        .zip(definition["schedule"]["timezone"].as_str())
        .and_then(|(expression, timezone)| Schedule::parse(expression, timezone, None).ok())
        .map(|schedule| crate::cron::sentence(&schedule))
        .unwrap_or_default();
    assistant_core::display::visible(&format!("{description} : GET {url} ({when})"))
}

/// When the source reads and what it does, each in one sentence of its question.
pub(crate) fn reading(definition: &Value) -> (String, String) {
    let host = definition["fetch"]["url"]
        .as_str()
        .and_then(|url| url.split("://").nth(1))
        .and_then(|rest| rest.split(['/', '?', '#']).next())
        .unwrap_or("?");
    let description = definition["description"].as_str().unwrap_or_default();
    (
        capitalised(&schedule_sentence(definition).unwrap_or_default()),
        assistant_core::display::visible(&format!(
            "Lit {host} et prévient les workflows qui l’attendent : {}.",
            quoted(description.trim_end_matches('.'))
        )),
    )
}

/// `text` with its first letter in capitals.
pub(crate) fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// Whether the source admits events.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SourceState {
    Active,
    Stopped,
}

impl SourceState {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Stopped => "stopped",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "active" => Some(Self::Active),
            "stopped" => Some(Self::Stopped),
            _ => None,
        }
    }
}

/// The source row's configuration: the active definition version, the generation each approved
/// version advances, and whether the owner stopped the source.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Configuration {
    pub(crate) active_version: i64,
    pub(crate) generation: i64,
    pub(crate) state: SourceState,
}

impl Configuration {
    /// The configuration `text` holds, when it is exactly one valid closed object.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(text).ok()?;
        let object = value.as_object()?;
        if object.len() != 3 {
            return None;
        }
        let configuration = Self {
            active_version: object.get("active_version")?.as_i64()?,
            generation: object.get("generation")?.as_i64()?,
            state: SourceState::parse(object.get("state")?.as_str()?)?,
        };
        (configuration.active_version >= 1 && configuration.generation >= 1)
            .then_some(configuration)
    }

    pub(crate) fn text(&self) -> String {
        json!({
            "active_version": self.active_version,
            "generation": self.generation,
            "state": self.state.as_str(),
        })
        .to_string()
    }
}
