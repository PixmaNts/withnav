//! The owner's notes: the approved event kind `owner.note@1`, whose payload the server builds
//! from what the owner wrote (a reference and a text), and the event one note becomes for one
//! named workflow.
//!
//! The server owns everything but the two fields: the kind, the source (the owner), the event id
//! (`owner-note:<workflow>:<reference>`, so a reference never collides across workflows), the
//! time, and the label every task made from such an event carries. The reference and the text
//! stay outside text: a task titled from them shows them quoted, never as instructions.

use assistant_api::web::Diagnostic;
use serde_json::{Value, json};

use crate::store::demo::StoredDefinition;

/// The kind's name and version, as an approved workflow subscribes to it: `owner.note@1`.
pub const KIND: &str = "owner.note";
pub const KIND_VERSION: i64 = 1;
/// The source every note is admitted from.
pub(crate) const SOURCE: &str = "owner";

/// The label of every task made from a note.
pub const LABEL: &str = "note du propriétaire";

pub const MAX_REFERENCE: usize = 80;
/// A task title's limit: a note's text can title its task as it is.
pub const MAX_TEXT: usize = assistant_core::kanban::MAX_TITLE;

/// The payload schema of `owner.note@1`: closed, both fields required and bounded.
fn payload_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["reference", "text"],
        "properties": {
            "reference": {"type": "string", "minLength": 1, "maxLength": MAX_REFERENCE},
            "text": {"type": "string", "minLength": 1, "maxLength": MAX_TEXT}
        }
    })
}

/// The approved kind as stored: its payload schema, its task label, and its server-built mark,
/// which is what lets a workflow read its events (`store::definitions`).
pub(crate) fn kind_definition() -> Result<StoredDefinition, String> {
    let value = json!({
        "lang": 1, "kind": "event_kind", "id": KIND, "version": KIND_VERSION,
        "server_built": true, "label": LABEL, "payload": payload_schema()
    });
    StoredDefinition::of(KIND, &value)
}

fn invalid(path: &str, message: String) -> Diagnostic {
    Diagnostic {
        code: "invalid_note".into(),
        path: path.into(),
        step_id: None,
        message,
    }
}

/// `text` trimmed, if it has 1 to `max` characters and no control character.
fn bounded(text: &str, max: usize) -> Option<String> {
    let text = text.trim();
    (!text.is_empty() && text.chars().count() <= max && !text.chars().any(char::is_control))
        .then(|| text.to_owned())
}

/// The id of the event a note for `workflow` with `reference` becomes.
pub(crate) fn event_id(workflow: &str, reference: &str) -> String {
    format!("owner-note:{workflow}:{}", reference.trim())
}

/// The event a note becomes for `workflow`, occurring at `occurred` (RFC 3339), as envelope
/// JSON bytes, or one diagnostic per refused field.
pub(crate) fn event(
    workflow: &str,
    reference: &str,
    text: &str,
    occurred: &str,
) -> Result<Vec<u8>, Vec<Diagnostic>> {
    let mut errors = Vec::new();
    let reference_ok = bounded(reference, MAX_REFERENCE);
    if reference_ok.is_none() {
        errors.push(invalid(
            "reference",
            format!("1 to {MAX_REFERENCE} characters, no control character"),
        ));
    }
    let text_ok = bounded(text, MAX_TEXT);
    if text_ok.is_none() {
        errors.push(invalid(
            "text",
            format!("1 to {MAX_TEXT} characters on one line"),
        ));
    }
    let (Some(reference), Some(text)) = (reference_ok, text_ok) else {
        return Err(errors);
    };
    Ok(json!({
        "id": event_id(workflow, &reference),
        "kind": format!("{KIND}@{KIND_VERSION}"),
        "occurred": occurred,
        "payload": {"reference": reference, "text": text}
    })
    .to_string()
    .into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_becomes_an_event_whose_payload_fits_its_kind() {
        let bytes = event(
            "wf-a",
            " R-1 ",
            " Rappeler le plombier ",
            "2026-12-09T09:00:00Z",
        )
        .unwrap();
        let event: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(event["id"], "owner-note:wf-a:R-1");
        assert_eq!(event["kind"], "owner.note@1");
        assert_eq!(event["payload"]["text"], "Rappeler le plombier");
        let schema = assistant_core::n0::schema::from_schema(&payload_schema()).unwrap();
        assistant_core::n0::value::Value::from_json(&event["payload"], &schema).unwrap();
        let errors = super::event("wf", "", "a\nb", "2026-12-09T09:00:00Z").unwrap_err();
        let paths: Vec<&str> = errors.iter().map(|d| d.path.as_str()).collect();
        assert_eq!(paths, ["reference", "text"]);
        assert!(super::event("wf", "r", &"x".repeat(MAX_TEXT + 1), "t").is_err());
    }
}
