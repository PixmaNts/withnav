//! The `source` definition: one fixed https fetch of an owner-approved URL, a cron schedule, one
//! N1 program and the object schema of the event it admits.
//!
//! The definition names exactly one fetch: the host broker performs the GET independently and
//! the N1 worker receives the decoded body as data with no network capability. A source's right
//! is the canonical origin of that URL (`net:<origin>`), so the same origin written twice names
//! one right and a later version cannot silently move the fetch to another host.

use super::validator::{MAX_PROGRAM_BYTES, MAX_RESULT_CONTAINERS, diag, result_containers};
use super::workflow::{self, ResultSchema};
use crate::api::web::Diagnostic;
use crate::n0::schema;
use serde::Deserialize;
use serde::de::IgnoredAny;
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    #[serde(rename = "lang")]
    _lang: IgnoredAny,
    #[serde(rename = "kind")]
    _kind: IgnoredAny,
    #[serde(rename = "id")]
    _id: IgnoredAny,
    description: String,
    schedule: Schedule,
    fetch: Fetch,
    program: String,
    event: Event,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Schedule {
    expression: String,
    timezone: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fetch {
    url: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Event {
    payload: ResultSchema,
    /// The required string property of the payload that dedupes the source's events.
    id_field: String,
}

fn url_fault(problem: UrlProblem) -> (&'static str, String) {
    let (code, message) = match problem {
        UrlProblem::NotHttps => (
            "source_url_scheme",
            "a source fetches one absolute https URL",
        ),
        UrlProblem::Userinfo => (
            "source_url_userinfo",
            "a source URL carries no credentials in its userinfo",
        ),
        UrlProblem::Fragment => (
            "source_url_fragment",
            "a source URL carries no fragment: the host fetches the URL as written",
        ),
        UrlProblem::Invalid => {
            let message = format!(
                "a source fetch URL is an absolute https URL with a host, at most {MAX_SOURCE_URL} characters, without whitespace or control characters, with a port 1 to 65535 and no fragment"
            );
            return ("source_url", message);
        }
    };
    (code, message.to_owned())
}

/// Validate a source document: its shape, then that the schedule parses as a five-field cron
/// expression in a supported zone, the fetch URL is one https origin, the program is a non-empty
/// N1 program within the worker's byte cap, and the event payload is one object result schema
/// within the container limit whose `id_field` is a required string property.
pub fn validate(document: &Value) -> Vec<Diagnostic> {
    let source: Source = match workflow::read(document) {
        Ok(source) => source,
        Err(unreadable) => return vec![unreadable],
    };
    let mut errors = Vec::new();
    let mut refuse = |code, path: &str, message: &str| {
        errors.push(diag(code, path, None, message));
    };
    if source.description.is_empty() {
        refuse("schema", "/description", "a source says what it watches");
    }
    let Schedule {
        expression,
        timezone,
    } = &source.schedule;
    if let Err(error) = crate::time::cron::Schedule::parse(expression, timezone, None) {
        let path = match error {
            crate::time::cron::CronError::Zone(_) => "/schedule/timezone",
            _ => "/schedule/expression",
        };
        refuse("invalid_schedule", path, &error.to_string());
    }
    if let Err(problem) = origin(&source.fetch.url) {
        let (code, message) = url_fault(problem);
        refuse(code, "/fetch/url", &message);
    }
    if source.program.trim().is_empty() || source.program.len() > MAX_PROGRAM_BYTES {
        refuse(
            "source_program_bounds",
            "/program",
            &format!(
                "a source program says something, in at most {MAX_PROGRAM_BYTES} bytes; its syntax is checked by the worker at execution, not here"
            ),
        );
    }
    match schema::from_schema(&source.event.payload) {
        Ok(schema::Type::Object(fields)) => {
            // The payload itself is one container.
            if fields
                .values()
                .any(|field| result_containers(field) >= MAX_RESULT_CONTAINERS)
            {
                refuse(
                    "event_payload_containers",
                    "/event/payload",
                    &format!(
                        "an event payload nests at most {MAX_RESULT_CONTAINERS} containers (arrays or objects)"
                    ),
                );
            }
            if fields.get(&source.event.id_field) != Some(&schema::Type::Str) {
                refuse(
                    "invalid_event_id_field",
                    "/event/id_field",
                    "id_field names a required string property of the event payload",
                );
            }
        }
        _ => refuse(
            "invalid_event_payload",
            "/event/payload",
            "an event payload is an object result schema of primitive, array or object properties",
        ),
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::definitions::workflow::tests::taken;

    /// As for a workflow: the proposal sheet puts each of these into words.
    #[test]
    fn a_source_takes_only_what_the_proposal_sheet_says() {
        assert_eq!(
            taken::<Source>(),
            "lang kind id description schedule fetch program event"
        );
        assert_eq!(taken::<Fetch>(), "url");
    }
}
