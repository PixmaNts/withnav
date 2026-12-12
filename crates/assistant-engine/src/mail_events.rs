//! Invoices received by mail: the approved event kind `mail.invoice@1`, whose payload the
//! server builds from the fields an extractor read in one clean message, and the event one such
//! invoice becomes.
//!
//! The server owns everything but the four extracted fields: the kind, the source (the mail
//! intake), the event id (`mail-invoice:<message reference>`, an opaque reference of the
//! message, never its id), the time (when the message was received), the title built from the
//! fields (N0 cannot join text) and the label every task made from such an event carries. The
//! fields stay outside text: a task titled from them shows them quoted, never as instructions.

use assistant_api::web::Diagnostic;
use serde_json::{Value, json};
use time::{Date, format_description::well_known::Iso8601};

use crate::store::demo::StoredDefinition;

pub const KIND: &str = "mail.invoice";
pub const KIND_VERSION: i64 = 1;
pub const RECEIPT_KIND: &str = "mail.receipt";
pub const RECEIPT_LABEL: &str = "reçu de paiement à vérifier";
/// The source every mail event is admitted from.
pub(crate) const SOURCE: &str = "mail";
/// The label of every task made from such an invoice.
pub const LABEL: &str = "facture reçue par mail";

pub const MAX_REFERENCE: usize = 60;
pub const MAX_ISSUER: usize = 80;
/// One million euros, in cents.
pub const MAX_AMOUNT_CENTS: i64 = 100_000_000;
const MAX_TITLE: usize = 200;

/// What an extractor read of one invoice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invoice {
    pub reference: String,
    pub issuer: String,
    pub amount_cents: i64,
    /// `YYYY-MM-DD`, when the invoice says.
    pub due_on: Option<String>,
}

/// A receipt explicitly confirming payment in euros against an invoice reference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receipt {
    pub reference: String,
    pub issuer: String,
    pub amount_cents: i64,
    pub paid_on: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExtractedMail {
    Invoice(Invoice),
    Receipt(Receipt),
}

fn payload_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["reference", "issuer", "amount_cents", "due_on", "title", "message_ref"],
        "properties": {
            "reference": {"type": "string", "minLength": 1, "maxLength": MAX_REFERENCE},
            "issuer": {"type": "string", "minLength": 1, "maxLength": MAX_ISSUER},
            "amount_cents": {"type": "integer", "minimum": 1, "maximum": MAX_AMOUNT_CENTS},
            "due_on": {"type": "string", "maxLength": 10},
            "title": {"type": "string", "minLength": 1, "maxLength": MAX_TITLE},
            "message_ref": {"type": "string", "minLength": 1, "maxLength": 64}
        }
    })
}

/// The approved kind as stored, readable by a workflow (`server_built`).
pub(crate) fn kind_definition() -> Result<StoredDefinition, String> {
    let value = json!({
        "lang": 1, "kind": "event_kind", "id": KIND, "version": KIND_VERSION,
        "server_built": true, "label": LABEL, "payload": payload_schema()
    });
    StoredDefinition::of(KIND, &value)
}

pub(crate) fn receipt_kind_definition() -> Result<StoredDefinition, String> {
    let mut payload = payload_schema();
    payload["required"][3] = json!("paid_on");
    let properties = payload["properties"]
        .as_object_mut()
        .expect("object schema");
    properties.remove("due_on");
    properties.insert(
        "paid_on".into(),
        json!({"type":"string", "minLength":10, "maxLength":10}),
    );
    StoredDefinition::of(
        RECEIPT_KIND,
        &json!({
            "lang": 1, "kind": "event_kind", "id": RECEIPT_KIND, "version": KIND_VERSION,
            "server_built": true, "label": RECEIPT_LABEL, "payload": payload
        }),
    )
}

impl Receipt {
    pub(crate) fn event(
        &self,
        message_ref: &str,
        received_at: &str,
    ) -> Result<Vec<u8>, Vec<Diagnostic>> {
        let (Some(reference), Some(issuer)) = (
            text(&self.reference, MAX_REFERENCE),
            text(&self.issuer, MAX_ISSUER),
        ) else {
            return Err(vec![invalid(
                "receipt",
                "reference or issuer out of bounds".into(),
            )]);
        };
        if !(1..=MAX_AMOUNT_CENTS).contains(&self.amount_cents)
            || !Date::parse(&self.paid_on, &Iso8601::DATE)
                .is_ok_and(|date| date.to_string() == self.paid_on && self.paid_on.len() == 10)
        {
            return Err(vec![invalid(
                "receipt",
                "invalid amount or payment date".into(),
            )]);
        }
        Ok(json!({
            "id": format!("mail-receipt:{message_ref}"), "kind": "mail.receipt@1", "occurred": received_at,
            "payload": {"reference": reference, "issuer": issuer, "amount_cents": self.amount_cents,
                        "paid_on": self.paid_on, "message_ref": message_ref,
                        "title": format!("Reçu à vérifier — {reference}")}
        }).to_string().into_bytes())
    }
}

fn invalid(path: &str, message: String) -> Diagnostic {
    Diagnostic {
        code: "invalid_invoice".into(),
        path: path.into(),
        step_id: None,
        message,
    }
}

fn text(text: &str, max: usize) -> Option<String> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!text.is_empty() && text.chars().count() <= max && !text.chars().any(char::is_control))
        .then_some(text)
}

fn euros(cents: i64) -> String {
    format!("{},{:02} €", cents / 100, cents % 100)
}

impl Invoice {
    /// The event this invoice of message `message_ref`, received at `received_at` (RFC 3339),
    /// becomes, as envelope JSON bytes, or one diagnostic per refused field.
    pub(crate) fn event(
        &self,
        message_ref: &str,
        received_at: &str,
    ) -> Result<Vec<u8>, Vec<Diagnostic>> {
        let mut errors = Vec::new();
        let reference = text(&self.reference, MAX_REFERENCE);
        if reference.is_none() {
            errors.push(invalid(
                "reference",
                format!("1 to {MAX_REFERENCE} characters"),
            ));
        }
        let issuer = text(&self.issuer, MAX_ISSUER);
        if issuer.is_none() {
            errors.push(invalid("issuer", format!("1 to {MAX_ISSUER} characters")));
        }
        if !(1..=MAX_AMOUNT_CENTS).contains(&self.amount_cents) {
            errors.push(invalid(
                "amount_cents",
                format!("between 1 and {MAX_AMOUNT_CENTS} cents"),
            ));
        }
        let due_on = match &self.due_on {
            None => Some(String::new()),
            Some(day) => Date::parse(day, &Iso8601::DATE)
                .ok()
                .filter(|date| &date.to_string() == day)
                .map(|date| date.to_string()),
        };
        if due_on.is_none() {
            errors.push(invalid("due_on", "a date YYYY-MM-DD".into()));
        }
        let (Some(reference), Some(issuer), Some(due_on), true) =
            (reference, issuer, due_on, errors.is_empty())
        else {
            return Err(errors);
        };
        let title = format!(
            "Facture {reference} — {issuer}, {}",
            euros(self.amount_cents)
        );
        Ok(json!({
            "id": format!("mail-invoice:{message_ref}"),
            "kind": format!("{KIND}@{KIND_VERSION}"),
            "occurred": received_at,
            "payload": {
                "reference": reference, "issuer": issuer, "amount_cents": self.amount_cents,
                "due_on": due_on, "title": title, "message_ref": message_ref
            }
        })
        .to_string()
        .into_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_invoice_becomes_an_event_whose_payload_fits_its_kind() {
        let invoice = Invoice {
            reference: " F-1 ".into(),
            issuer: "EDF".into(),
            amount_cents: 8200,
            due_on: Some("2026-12-20".into()),
        };
        let event: Value =
            serde_json::from_slice(&invoice.event("abc", "2026-12-09T09:00:00Z").unwrap()).unwrap();
        assert_eq!(event["id"], "mail-invoice:abc");
        assert_eq!(event["payload"]["title"], "Facture F-1 — EDF, 82,00 €");
        let schema = assistant_core::n0::schema::from_schema(&payload_schema()).unwrap();
        assistant_core::n0::value::Value::from_json(&event["payload"], &schema).unwrap();
        let bad = Invoice {
            reference: String::new(),
            issuer: "x".repeat(MAX_ISSUER + 1),
            amount_cents: 0,
            due_on: Some("20/12/2026".into()),
        };
        let paths: Vec<String> = bad
            .event("abc", "t")
            .unwrap_err()
            .into_iter()
            .map(|d| d.path)
            .collect();
        assert_eq!(paths, ["reference", "issuer", "amount_cents", "due_on"]);
    }
}
