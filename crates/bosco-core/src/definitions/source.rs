//! The `source` definition: one fixed https fetch of an owner-approved URL, a cron schedule, one
//! N1 program and the object schema of the event it admits.
//!
//! The definition names exactly one fetch: the host broker performs the GET independently and
//! the N1 worker receives the decoded body as data with no network capability. A source's right
//! is the canonical origin of that URL (`net:<origin>`), so the same origin written twice names
//! one right and a later version cannot silently move the fetch to another host.

use super::shape::Diagnostic;
use super::validator::{
    MAX_RESULT_CONTAINERS, MAX_TRANSFORM_PROGRAM_BYTES, diag, result_containers,
};
use crate::n0::schema;
use serde_json::Value;

/// The definition kind stored with `target_kind` for a source.
pub(crate) const KIND: &str = "source";

/// The longest fetch URL a source may name, in characters.
pub(crate) const MAX_SOURCE_URL: usize = 2048;

/// Why a source fetch URL is refused. The scheme, userinfo and fragment keep their own refusals
/// so a question can name the faulting part; every other malformation is an invalid URL.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UrlProblem {
    NotHttps,
    Userinfo,
    Fragment,
    Invalid,
}

/// Parse a source fetch URL with the `url` crate — the same parser the host broker uses — and
/// return its canonical origin `https://<host>[:<port>]`: lowercase scheme and host, punycode host,
/// default https port omitted. Only the origin is compared and granted; the URL itself is fetched
/// as written by the host broker.
pub fn origin(url: &str) -> Result<String, UrlProblem> {
    if url.is_empty()
        || url.chars().count() > MAX_SOURCE_URL
        || url.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(UrlProblem::Invalid);
    }
    // The URL parser folds extra slashes after the scheme; an empty authority is no URL with a host.
    if url
        .split_once("://")
        .is_some_and(|(_, rest)| rest.is_empty() || rest.starts_with('/') || rest.starts_with('?'))
    {
        return Err(UrlProblem::Invalid);
    }
    let parsed = url::Url::parse(url).map_err(|_| UrlProblem::Invalid)?;
    if parsed.scheme() != "https" {
        return Err(UrlProblem::NotHttps);
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(UrlProblem::Userinfo);
    }
    if parsed.fragment().is_some() {
        return Err(UrlProblem::Fragment);
    }
    if parsed.host_str().is_none() {
        return Err(UrlProblem::Invalid);
    }
    Ok(parsed.origin().ascii_serialization())
}

/// The canonical origin of `definition`'s fetch URL, when it is a valid source fetch URL.
pub(crate) fn fetch_origin(definition: &Value) -> Option<String> {
    origin(definition["fetch"]["url"].as_str()?).ok()
}

/// Validate a source document the schema already shaped: the schedule parses as a five-field
/// cron expression in a supported zone, the fetch URL is one https origin, the program is a
/// non-empty N1 program within the worker's byte cap, and the event payload is one closed object
/// result schema within the container limit whose `id_field` is a required string property.
pub fn validate(document: &Value) -> Vec<Diagnostic> {
    let mut errors = Vec::new();
    let schedule = &document["schedule"];
    let expression = schedule["expression"].as_str().unwrap_or_default();
    let timezone = schedule["timezone"].as_str().unwrap_or_default();
    if let Err(error) = crate::time::cron::Schedule::parse(expression, timezone, None) {
        let key = match error {
            crate::time::cron::CronError::Zone(_) => "timezone",
            _ => "expression",
        };
        errors.push(diag(
            "invalid_schedule",
            &format!("/schedule/{key}"),
            None,
            &error.to_string(),
        ));
    }
    if let Err(problem) = origin(document["fetch"]["url"].as_str().unwrap_or_default()) {
        let (code, message): (&'static str, String) = match problem {
            UrlProblem::NotHttps => (
                "source_url_scheme",
                "a source fetches one absolute https URL".into(),
            ),
            UrlProblem::Userinfo => (
                "source_url_userinfo",
                "a source URL carries no credentials in its userinfo".into(),
            ),
            UrlProblem::Fragment => (
                "source_url_fragment",
                "a source URL carries no fragment: the host fetches the URL as written".into(),
            ),
            UrlProblem::Invalid => (
                "source_url",
                format!(
                    "a source fetch URL is an absolute https URL with a host, at most {MAX_SOURCE_URL} characters, without whitespace or control characters, with a port 1 to 65535 and no fragment"
                ),
            ),
        };
        errors.push(diag(code, "/fetch/url", None, &message));
    }
    let program = document["program"].as_str().unwrap_or_default();
    if program.trim().is_empty() || program.len() > MAX_TRANSFORM_PROGRAM_BYTES {
        errors.push(diag(
            "source_program_bounds",
            "/program",
            None,
            &format!(
                "a source program says something, in at most {MAX_TRANSFORM_PROGRAM_BYTES} bytes; its syntax is checked by the worker at execution, not here"
            ),
        ));
    }
    let event = &document["event"];
    match schema::from_schema(&event["payload"]) {
        Ok(payload) if matches!(&payload, schema::Type::Object(_)) => {
            if result_containers(&payload) > MAX_RESULT_CONTAINERS {
                errors.push(diag(
                    "event_payload_containers",
                    "/event/payload",
                    None,
                    &format!(
                        "an event payload nests at most {MAX_RESULT_CONTAINERS} containers (arrays or objects)"
                    ),
                ));
            }
            let id_field = event["id_field"].as_str().unwrap_or_default();
            let required_string = match &payload {
                schema::Type::Object(fields) => {
                    matches!(fields.get(id_field), Some(schema::Type::Str))
                }
                _ => false,
            };
            if !required_string {
                errors.push(diag(
                    "invalid_event_id_field",
                    "/event/id_field",
                    None,
                    "id_field names a required string property of the event payload",
                ));
            }
        }
        _ => errors.push(diag(
            "invalid_event_payload",
            "/event/payload",
            None,
            "an event payload is an object result schema of primitive, array or object properties",
        )),
    }
    errors
}
