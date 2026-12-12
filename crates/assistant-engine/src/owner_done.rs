//! The owner finishing a task as an event source: the approved event kind
//! `kanban.owner_done@1`, by which a new workflow is woken once when the owner moves the one
//! ordinary task its approved version names from to do to done, at the revision it names.
//!
//! The approved version holds the binding (task id and the revision before the transition):
//! there is no other copy of it. The transition is one event from the `kanban` source whose id,
//! `owner_done:<task>:<revision after>`, is the receipt the admission's uniqueness keeps; it is
//! admitted in the task write's own transaction, so the task is never done without the wake of
//! every workflow it was owed to, nor woken for a write that did not commit. The event carries no
//! data: no title, description, field, result or evidence of the task. It says only that the
//! transition happened; its time (`now` in the workflow's expressions) is the transition's.

use serde_json::{Value, json};

use crate::store::demo::StoredDefinition;

pub const KIND: &str = "kanban.owner_done";
pub const KIND_VERSION: i64 = 1;
/// The source every owner completion is admitted from.
pub(crate) const SOURCE: &str = "kanban";
/// The label of the kind.
pub const LABEL: &str = "tâche terminée par le propriétaire";

/// The kind as stored: a label and no payload schema, so no expression reads the event.
pub(crate) fn kind_definition() -> Result<StoredDefinition, String> {
    let value = json!({
        "lang": 1, "kind": "event_kind", "id": KIND, "version": KIND_VERSION, "label": LABEL
    });
    StoredDefinition::of(KIND, &value)
}

/// The id of the transition that left `task` at `revision`.
pub(crate) fn event_id(task: &str, revision: u64) -> String {
    format!("owner_done:{task}:{revision}")
}

/// The event the owner's finishing of `task`, leaving it at `revision`, becomes at `occurred`
/// (RFC 3339), as envelope JSON bytes: identity and time only.
pub(crate) fn event(task: &str, revision: u64, occurred: &str) -> Vec<u8> {
    let envelope: Value = json!({
        "id": event_id(task, revision),
        "kind": format!("{KIND}@{KIND_VERSION}"),
        "occurred": occurred,
        "payload": {}
    });
    envelope.to_string().into_bytes()
}
