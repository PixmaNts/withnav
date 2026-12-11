//! Synthetic invoices for a demo home: the approved event kind `demo.invoice@1`, with its closed
//! payload schema, and the event one sample invoice becomes.
//!
//! The server owns everything but the four fields the owner types: the kind, the source (the
//! demonstration source), the event id (`demo-invoice:<reference>`), the time (the issue day at
//! midnight UTC), the `synthetic` mark, the subject line built from the fields, and the label
//! every task made from such an event carries. The subject exists because N0 cannot join text: it
//! is a device of this demonstration kind only, never a field a real event kind promises. The
//! supplier and reference stay outside text: a
//! task titled from them shows them quoted, never as instructions.

use assistant_api::web::Diagnostic;
use serde_json::{Value, json};
use time::{Date, format_description::well_known::Iso8601};

use crate::store::demo::StoredDefinition;

/// The kind's name and version, as an approved workflow subscribes to it: `demo.invoice@1`.
pub const KIND: &str = "demo.invoice";
pub const KIND_VERSION: i64 = 1;

/// The label of every task made from a sample invoice.
pub const LABEL: &str = "facture d’exemple (synthétique)";

pub const MAX_REFERENCE: usize = 40;
pub const MAX_SUPPLIER: usize = 80;
/// One million euros, in cents.
pub const MAX_AMOUNT_CENTS: i64 = 100_000_000;
/// Room for the reference, the supplier and the amount in the subject line.
const MAX_SUBJECT: usize = 160;

/// One sample invoice as the owner types it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DemoInvoice {
    pub reference: String,
    pub supplier: String,
    pub amount_cents: i64,
    /// `YYYY-MM-DD`.
    pub issued_on: String,
}

/// The payload schema of `demo.invoice@1`: closed, every field required and bounded.
fn payload_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["reference", "supplier", "amount_cents", "issued_on", "subject", "synthetic"],
        "properties": {
            "reference": {"type": "string", "minLength": 1, "maxLength": MAX_REFERENCE},
            "supplier": {"type": "string", "minLength": 1, "maxLength": MAX_SUPPLIER},
            "amount_cents": {"type": "integer", "minimum": 1, "maximum": MAX_AMOUNT_CENTS},
            "issued_on": {"type": "string", "format": "date"},
            "subject": {"type": "string", "minLength": 1, "maxLength": MAX_SUBJECT},
            "synthetic": {"type": "boolean"}
        }
    })
}

/// The approved kind as stored: its payload schema, its task label, and its synthetic mark,
/// which is what lets a workflow read its events (`store::definitions`).
pub(crate) fn kind_definition() -> Result<StoredDefinition, String> {
    let value = json!({
        "lang": 1, "kind": "event_kind", "id": KIND, "version": KIND_VERSION,
        "synthetic": true, "label": LABEL, "payload": payload_schema()
    });
    StoredDefinition::of(KIND, &value)
}

fn invalid(path: &str, message: String) -> Diagnostic {
    Diagnostic {
        code: "invalid_invoice".into(),
        path: path.into(),
        step_id: None,
        message,
    }
}

/// Characters that change how text displays without showing: direction marks, overrides and
/// isolates (the Arabic letter mark included), zero-width characters, the soft hyphen, the
/// Mongolian vowel separator, the byte-order mark, and the line and paragraph separators. Removed, so
/// a reference never reads differently in a title than it is stored.
fn invisible(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{061C}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}'
    )
}

/// `text` without invisible characters, trimmed, if it has 1 to `max` characters and no control
/// character.
fn text(text: &str, max: usize) -> Option<String> {
    let text: String = text.chars().filter(|c| !invisible(*c)).collect();
    let text = text.trim();
    (!text.is_empty() && text.chars().count() <= max && !text.chars().any(char::is_control))
        .then(|| text.to_owned())
}

/// Amount in cents as the owner reads it: `82,00 €`.
fn euros(cents: i64) -> String {
    format!("{},{:02} €", cents / 100, cents % 100)
}

impl DemoInvoice {
    /// The event this invoice becomes, as envelope JSON bytes, or one diagnostic per refused
    /// field.
    pub(crate) fn event(&self) -> Result<Vec<u8>, Vec<Diagnostic>> {
        let mut errors = Vec::new();
        let reference = text(&self.reference, MAX_REFERENCE);
        if reference.is_none() {
            errors.push(invalid(
                "reference",
                format!("1 to {MAX_REFERENCE} visible characters, no control character"),
            ));
        }
        let supplier = text(&self.supplier, MAX_SUPPLIER);
        if supplier.is_none() {
            errors.push(invalid(
                "supplier",
                format!("1 to {MAX_SUPPLIER} visible characters, no control character"),
            ));
        }
        if !(1..=MAX_AMOUNT_CENTS).contains(&self.amount_cents) {
            errors.push(invalid(
                "amount_cents",
                format!("between 1 and {MAX_AMOUNT_CENTS} cents"),
            ));
        }
        let issued = Date::parse(&self.issued_on, &Iso8601::DATE)
            .ok()
            .filter(|date| date.to_string() == self.issued_on);
        if issued.is_none() {
            errors.push(invalid("issued_on", "a date YYYY-MM-DD".into()));
        }
        let (Some(reference), Some(supplier), Some(issued), true) =
            (reference, supplier, issued, errors.is_empty())
        else {
            return Err(errors);
        };
        let subject = format!(
            "Facture {reference} — {supplier}, {}",
            euros(self.amount_cents)
        );
        let envelope = json!({
            "id": format!("demo-invoice:{reference}"),
            "kind": format!("{KIND}@{KIND_VERSION}"),
            "occurred": format!("{issued}T00:00:00Z"),
            "payload": {
                "reference": reference,
                "supplier": supplier,
                "amount_cents": self.amount_cents,
                "issued_on": issued.to_string(),
                "subject": subject,
                "synthetic": true
            }
        });
        Ok(envelope.to_string().into_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invoice(reference: &str, supplier: &str, amount_cents: i64, issued_on: &str) -> DemoInvoice {
        DemoInvoice {
            reference: reference.into(),
            supplier: supplier.into(),
            amount_cents,
            issued_on: issued_on.into(),
        }
    }

    #[test]
    fn an_invoice_becomes_a_synthetic_event_whose_payload_fits_its_kind() {
        let bytes = invoice(" F-2026-001 ", "EDF", 8200, "2026-12-01")
            .event()
            .unwrap();
        let event: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(event["id"], "demo-invoice:F-2026-001");
        assert_eq!(event["kind"], "demo.invoice@1");
        assert_eq!(event["occurred"], "2026-12-01T00:00:00Z");
        assert_eq!(
            event["payload"]["subject"],
            "Facture F-2026-001 — EDF, 82,00 €"
        );
        assert_eq!(event["payload"]["synthetic"], true);
        let schema = assistant_core::n0::schema::from_schema(&payload_schema()).unwrap();
        assistant_core::n0::value::Value::from_json(&event["payload"], &schema).unwrap();
    }

    #[test]
    fn invisible_and_direction_characters_are_removed_and_an_invisible_field_is_refused() {
        let bytes = invoice(
            "F\u{202E}-\u{00AD}1\u{200B}\u{061C}",
            "E\u{2066}D\u{180E}F\u{2028}\u{FEFF}",
            100,
            "2026-12-01",
        )
        .event()
        .unwrap();
        let event: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(event["payload"]["reference"], "F-1");
        assert_eq!(event["payload"]["supplier"], "EDF");
        assert_eq!(event["id"], "demo-invoice:F-1");
        let errors = invoice("\u{200B}\u{2029}", "EDF", 100, "2026-12-01")
            .event()
            .unwrap_err();
        assert_eq!(errors[0].path, "reference");
    }

    #[test]
    fn every_field_outside_its_bounds_is_refused_by_name() {
        let errors = invoice("", &"x".repeat(81), 0, "2026-02-30")
            .event()
            .unwrap_err();
        let paths: Vec<&str> = errors.iter().map(|d| d.path.as_str()).collect();
        assert_eq!(
            paths,
            ["reference", "supplier", "amount_cents", "issued_on"]
        );
        let control = invoice("F\n1", "EDF", 1, "2026-12-01").event().unwrap_err();
        assert_eq!(control[0].path, "reference");
        assert!(
            invoice("F-1", "EDF", MAX_AMOUNT_CENTS + 1, "2026-12-01")
                .event()
                .is_err()
        );
    }
}
