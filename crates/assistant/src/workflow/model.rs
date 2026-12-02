//! What the invoice workflow observes, and the ports it is given.

use serde::{Deserialize, Serialize};

use crate::mailbox::Mail;

/// Longest source name or message id accepted, in bytes.
const MAX_ID_BYTES: usize = 256;
const MAX_PAYEE_CHARS: usize = 120;
const MAX_REFERENCE_CHARS: usize = 64;
/// Upper bound on an amount, in minor units (ten million in major units).
const MAX_AMOUNT_MINOR: i64 = 1_000_000_000;

/// One mail as read from a source. Everything but `source` and `message_id` is untrusted
/// external text: it goes to the extraction port and is never stored by the runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UntrustedMail {
    pub source: String,
    pub message_id: String,
    /// UTC Unix milliseconds.
    pub received_at: i64,
    pub sender: String,
    pub subject: String,
    pub body: String,
}

impl UntrustedMail {
    pub fn from_mail(source: &str, mail: &Mail) -> Self {
        Self {
            source: source.to_owned(),
            message_id: mail.message_id.clone(),
            received_at: i64::try_from(mail.received_at.unix_timestamp_nanos() / 1_000_000)
                .unwrap_or(i64::MAX),
            sender: mail.sender.clone(),
            subject: mail.subject.clone(),
            body: mail.body.clone(),
        }
    }

    /// The stable identity used for deduplication.
    pub(crate) fn validate_identity(&self) -> Result<(), String> {
        for (name, value) in [("source", &self.source), ("message id", &self.message_id)] {
            if value.trim().is_empty() || value.len() > MAX_ID_BYTES {
                return Err(format!("{name} must be 1..={MAX_ID_BYTES} bytes"));
            }
            if value.chars().any(char::is_control) {
                return Err(format!("{name} contains control characters"));
            }
        }
        Ok(())
    }

    /// Where the mail can be found again; no mail content.
    pub(crate) fn evidence_reference(&self) -> String {
        format!("mail:{}/{}", self.source, self.message_id)
    }
}

/// What the extraction port found in one mail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Extraction {
    Invoice(InvoiceFacts),
    Receipt(ReceiptFacts),
    Unrelated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvoiceFacts {
    pub payee: String,
    /// Amount in the currency's ISO 4217 minor units (cents for EUR, yen for JPY, fils for KWD).
    /// Only [`TWO_DECIMAL_CURRENCIES`] are displayed with decimals.
    pub amount_minor: i64,
    /// ISO 4217 code, three upper-case letters.
    pub currency: String,
    pub reference: String,
    /// UTC Unix milliseconds.
    pub due_at: Option<i64>,
    /// Original civil deadline when the invoice gave a date without a time or zone.
    #[serde(default)]
    pub due_date: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptFacts {
    pub payee: String,
    /// ISO 4217 minor units, as for [`InvoiceFacts::amount_minor`].
    pub amount_minor: i64,
    pub currency: String,
    pub reference: Option<String>,
    pub paid_at: Option<i64>,
}

impl Extraction {
    /// Bounds every field: an extraction comes from a model reading untrusted mail, so a field
    /// may carry anything, including text written to steer the effect-capable side.
    pub(crate) fn validate(&self) -> Result<(), String> {
        match self {
            Extraction::Unrelated => Ok(()),
            Extraction::Invoice(f) => {
                payee(&f.payee)?;
                amount(f.amount_minor)?;
                currency(&f.currency)?;
                if let Some(value) = &f.due_date {
                    let date = value
                        .parse::<jiff::civil::Date>()
                        .map_err(|_| "invalid civil due date".to_owned())?;
                    if date.to_string() != *value || f.due_at.is_none() {
                        return Err("civil due date must be YYYY-MM-DD with an instant".into());
                    }
                }
                reference(&f.reference)
            }
            Extraction::Receipt(f) => {
                payee(&f.payee)?;
                amount(f.amount_minor)?;
                currency(&f.currency)?;
                f.reference.as_deref().map_or(Ok(()), reference)
            }
        }
    }
}

fn payee(value: &str) -> Result<(), String> {
    let count = value.chars().count();
    if value.trim().is_empty() || count > MAX_PAYEE_CHARS || value.chars().any(char::is_control) {
        return Err(format!(
            "payee must be 1..={MAX_PAYEE_CHARS} characters without control characters"
        ));
    }
    Ok(())
}
fn amount(value: i64) -> Result<(), String> {
    if !(1..=MAX_AMOUNT_MINOR).contains(&value) {
        return Err(format!(
            "amount must be in 1..={MAX_AMOUNT_MINOR} minor units"
        ));
    }
    Ok(())
}
fn currency(value: &str) -> Result<(), String> {
    if value.len() != 3 || !value.bytes().all(|b| b.is_ascii_uppercase()) {
        return Err("currency must be three upper-case letters".into());
    }
    Ok(())
}
fn reference(value: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > MAX_REFERENCE_CHARS
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))
    {
        return Err(format!(
            "reference must be 1..={MAX_REFERENCE_CHARS} of [A-Za-z0-9-_./]"
        ));
    }
    Ok(())
}

/// Currencies whose ISO 4217 minor unit is exactly two digits, so `amount_minor / 100` is the
/// amount in major units. Deliberately short: a currency is added only after checking its ISO
/// 4217 exponent. Currencies with other exponents (JPY 0, KWD/BHD/TND 3) or ones in doubt are
/// shown as raw minor units rather than with guessed decimals.
pub const TWO_DECIMAL_CURRENCIES: [&str; 9] = [
    "AUD", "CAD", "CHF", "DKK", "EUR", "GBP", "NOK", "SEK", "USD",
];

/// An amount for people to read. Never converts and never assumes decimals for a currency
/// outside [`TWO_DECIMAL_CURRENCIES`]: those read as e.g. `8250 minor units JPY`.
pub(crate) fn display_amount(amount_minor: i64, currency: &str) -> String {
    if TWO_DECIMAL_CURRENCIES.contains(&currency) {
        let sign = if amount_minor < 0 { "-" } else { "" };
        let abs = amount_minor.unsigned_abs();
        format!("{sign}{}.{:02} {currency}", abs / 100, abs % 100)
    } else {
        format!("{amount_minor} minor units {currency}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ExtractionError(pub String);

/// Reads one untrusted mail and returns typed facts. An implementation is tool-less: it gets
/// no store, no effect and no network handle beyond its own model call, and its output is
/// validated before the runtime acts on it. The async local adapter in `extraction` prepares
/// an identity-bound result before invoking this synchronous port.
pub trait ExtractionPort {
    fn extract(&self, mail: &UntrustedMail) -> Result<Extraction, ExtractionError>;
}

/// The time source, injected so tests and replays are deterministic.
pub trait Clock {
    /// UTC Unix milliseconds.
    fn now(&self) -> i64;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> i64 {
        i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis(),
        )
        .unwrap_or(i64::MAX)
    }
}
