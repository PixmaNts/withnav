//! A provisioned webhook source as an event source: the approved event kind `webhook.wake@1`,
//! by which the one workflow the source was provisioned for is woken, possibly many times, each
//! time the source signals an event. The signal carries no business data: an id, the time the
//! sender says it happened and an empty payload. A workflow that needs data reads it itself,
//! with a tool its approved version may call.
//!
//! One source per home, `webhook`, provisioned by the host's command line or its owner: its row's
//! configuration holds the SHA-256 verifier of its bearer token (never the token), the
//! credential generation, the target workflow and whether it is active or stopped. Nothing else
//! about it is stored, and the token is never stored, logged or returned by the engine.
//!
//! The source admits nothing until the owner approves a new workflow, with the provisioned id,
//! whose only subscription names this source at its current generation. Each admission
//! rechecks, in the admission transaction, that the presented verifier is the current one, the
//! source is active and the target's active version is bound to that generation, before it even
//! answers a duplicate. A stop is persisted by the writer and never undone by a restart; a new
//! generation, only by an explicit replacement, never revives an old approval.

use serde_json::{Value, json};

use crate::store::definitions::StoredDefinition;

pub const KIND: &str = "webhook.wake";
pub const KIND_VERSION: i64 = 1;
/// The one webhook source of a home.
pub const SOURCE: &str = "webhook";
/// The `kind` column of its source row.
pub(crate) const SOURCE_KIND: &str = "webhook";
/// The label of the kind.
pub const LABEL: &str = "signal webhook sans données";
/// The longest event id a sender may give: an identifier, never data.
pub const MAX_EVENT_ID: usize = 128;
/// The longest `occurred` text accepted.
pub const MAX_OCCURRED: usize = 64;

/// The kind as stored: a label and no payload schema, so no expression reads the event.
pub(crate) fn kind_definition() -> Result<StoredDefinition, String> {
    let value = json!({
        "lang": 1, "kind": "event_kind", "id": KIND, "version": KIND_VERSION, "label": LABEL
    });
    StoredDefinition::of(KIND, &value)
}

/// Whether the source admits events, as its owner or the offline command left it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceState {
    Active,
    Stopped,
}

impl SourceState {
    pub fn as_str(self) -> &'static str {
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

/// The source row's configuration: everything the engine keeps about it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Configuration {
    /// Always `webhook.wake@1`: the one kind the source emits.
    pub(crate) kind: String,
    pub(crate) generation: i64,
    pub(crate) workflow: String,
    /// The SHA-256 of the bearer token, in lowercase hex.
    pub(crate) verifier: String,
    pub(crate) state: SourceState,
}

impl Configuration {
    /// The configuration `text` holds, when it is exactly one with these five fields, valid.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(text).ok()?;
        let object = value.as_object()?;
        if object.len() != 5 {
            return None;
        }
        let configuration = Self {
            kind: object.get("kind")?.as_str()?.to_owned(),
            generation: object.get("generation")?.as_i64()?,
            workflow: object.get("workflow")?.as_str()?.to_owned(),
            verifier: object.get("verifier")?.as_str()?.to_owned(),
            state: SourceState::parse(object.get("state")?.as_str()?)?,
        };
        (configuration.kind == kind_ref()
            && configuration.generation >= 1
            && valid_workflow_id(&configuration.workflow)
            && valid_verifier(&configuration.verifier))
        .then_some(configuration)
    }

    pub(crate) fn text(&self) -> String {
        json!({
            "kind": self.kind,
            "generation": self.generation,
            "workflow": self.workflow,
            "verifier": self.verifier,
            "state": self.state.as_str(),
        })
        .to_string()
    }
}

/// `webhook.wake@1`.
pub fn kind_ref() -> String {
    format!("{KIND}@{KIND_VERSION}")
}

/// 64 lowercase hex digits.
pub fn valid_verifier(verifier: &str) -> bool {
    verifier.len() == 64
        && verifier
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Equal verifiers, compared without stopping at the first difference.
pub(crate) fn same_verifier(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

/// A sender's event id: 1 to [`MAX_EVENT_ID`] visible ASCII characters.
pub fn valid_event_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_EVENT_ID && id.bytes().all(|b| b.is_ascii_graphic())
}

/// A workflow id the source may target: what a definition's id may be, without whitespace or
/// control characters, 1 to 128 bytes.
pub fn valid_workflow_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.bytes().all(|b| b.is_ascii_graphic())
}

/// Why a new event of the source is refused, before any lookup: the envelope is well formed but
/// is not a data-free wake.
pub(crate) fn new_event_errors(kind: &str, payload: &Value, evidence: bool) -> Vec<String> {
    let mut errors = Vec::new();
    if kind != kind_ref() {
        errors.push(format!("this source emits only {}", kind_ref()));
    }
    if payload.as_object().is_none_or(|object| !object.is_empty()) {
        errors.push("the payload is the empty object: a wake carries no data".to_owned());
    }
    if evidence {
        errors.push("a wake carries no evidence".to_owned());
    }
    errors
}
