//! The clock as an event source: the approved event kind `clock.once@1`, by which a new
//! workflow is woken once at the instant its approved version names, and the event that
//! instant becomes.
//!
//! The approved version holds the schedule: there is no other copy of it. Its occurrence is
//! one event from the `clock` source whose id, `once:<workflow>:<version>`, is the receipt the
//! admission's uniqueness keeps: the same instant is never admitted twice, whoever wakes for it
//! and however late. The event carries no data: it says only that the instant has come, and
//! its time (`now` in the workflow's expressions) is the instant itself, never the time it was
//! caught up at.

use serde_json::{Value, json};

use crate::store::demo::StoredDefinition;

pub const KIND: &str = "clock.once";
pub const KIND_VERSION: i64 = 1;
/// The source every clock occurrence is admitted from.
pub(crate) const SOURCE: &str = "clock";
/// The label of the kind.
pub const LABEL: &str = "horloge";

/// The kind as stored: a label and no payload schema, so no expression reads the event.
pub(crate) fn kind_definition() -> Result<StoredDefinition, String> {
    let value = json!({
        "lang": 1, "kind": "event_kind", "id": KIND, "version": KIND_VERSION, "label": LABEL
    });
    StoredDefinition::of(KIND, &value)
}

/// The id of the one occurrence of `workflow`'s version `version`.
pub(crate) fn event_id(workflow: &str, version: i64) -> String {
    format!("once:{workflow}:{version}")
}

/// The event `workflow`'s version `version` becomes at `at` (RFC 3339, as the version writes
/// it), as envelope JSON bytes.
pub(crate) fn event(workflow: &str, version: i64, at: &str) -> Vec<u8> {
    let envelope: Value = json!({
        "id": event_id(workflow, version),
        "kind": format!("{KIND}@{KIND_VERSION}"),
        "occurred": at,
        "payload": {}
    });
    envelope.to_string().into_bytes()
}
