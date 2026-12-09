//! Sender-owned identity; authentication and authorization are separate checks.
#![allow(dead_code)] // The transport and admission fan-out are not wired yet.

use assistant_api::input::Envelope;
use serde_json::Value;

/// Constructed only by strict envelope parsing and sender-field canonicalization.
pub(crate) struct ParsedEvent {
    envelope: Envelope<Value>,
    digest: String,
    kind_name: String,
    kind_version: i64,
}

impl ParsedEvent {
    pub(crate) fn envelope(&self) -> &Envelope<Value> {
        &self.envelope
    }
    pub(crate) fn digest(&self) -> &str {
        &self.digest
    }
    pub(crate) fn kind(&self) -> (&str, i64) {
        (&self.kind_name, self.kind_version)
    }
    pub(crate) fn parse(body: &[u8]) -> Result<Self, assistant_core::input::Error> {
        let (envelope, canonical) = assistant_core::input::parse(body)?;
        let (name, version) =
            envelope
                .kind
                .rsplit_once('@')
                .ok_or(assistant_core::input::Error::Invalid(
                    "missing kind version",
                ))?;
        let version = version.parse::<i64>().map_err(|_| {
            assistant_core::input::Error::Invalid("kind version exceeds storage range")
        })?;
        let mut digest = String::with_capacity(64);
        use std::fmt::Write;
        for byte in canonical.sha256 {
            write!(&mut digest, "{byte:02x}").expect("writing to a string cannot fail");
        }
        Ok(Self {
            kind_name: name.to_owned(),
            kind_version: version,
            envelope,
            digest,
        })
    }
}
