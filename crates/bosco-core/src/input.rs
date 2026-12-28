//! Parse and fingerprint sender-owned event fields, without performing admission.

use crate::canonical::{self, Canonical};

/// The sender's fields, before the server assigns source, trust or receipt metadata.
/// `evidence = None` is omitted; `Some(None)` is explicitly null.
#[derive(Clone, Debug, PartialEq)]
pub struct Envelope<P> {
    pub kind: String,
    pub id: String,
    pub occurred: String,
    pub payload: P,
    pub evidence: Option<Option<String>>,
}

/// Outcomes must only be acknowledged after the admission transaction commits.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Admission<E> {
    Admitted { admission_id: i64 },
    Duplicate { admission_id: i64 },
    Conflict,
    Invalid { errors: Vec<E> },
    Unauthorized,
}

use serde_json::Value;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// Parsing and fingerprinting errors do not include the sender's payload.
#[derive(Debug)]
pub enum Error {
    Json(serde_json::Error),
    Invalid(&'static str),
}

/// The most fractional-second digits a clock instant may carry: nanoseconds, the finest the
/// parser keeps. A longer fraction would be cut short and the instant read earlier than written.
const MAX_FRACTION_DIGITS: usize = 9;

/// `text` as an event time: RFC 3339 with `T` (or `t`) between date and time, where the parser
/// would also take other separators, and `Z` or an explicit offset. Every event is admitted by
/// this reading, whatever its precision: external senders already rely on it.
pub fn event_time(text: &str) -> Option<OffsetDateTime> {
    if !matches!(text.as_bytes().get(10), Some(b'T' | b't')) {
        return None;
    }
    OffsetDateTime::parse(text, &Rfc3339).ok()
}

/// `text` as a workflow's clock instant: an [`event_time`], since its occurrence is admitted as an
/// event, with at most nanosecond precision, so the instant waited for is the one written.
pub fn instant(text: &str) -> Option<OffsetDateTime> {
    let bytes = text.as_bytes();
    if bytes.get(19) == Some(&b'.')
        && bytes[20..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count()
            > MAX_FRACTION_DIGITS
    {
        return None;
    }
    event_time(text)
}

/// `text` (see [`instant`]) in Unix milliseconds, rounded up: an instant between two
/// milliseconds is due at the later one, so nothing compared in milliseconds runs before it.
pub fn instant_ms(text: &str) -> Option<i64> {
    crate::time::instant::to_ms_up(instant(text)?)
}

/// The original RFC 3339 string and the distinction between missing and null evidence are retained.
pub fn parse(bytes: &[u8]) -> Result<(Envelope<Value>, Canonical), Error> {
    let value = canonical::parse(bytes).map_err(Error::Json)?;
    let object = value
        .as_object()
        .ok_or(Error::Invalid("event must be an object"))?;
    if object.keys().any(|key| {
        !matches!(
            key.as_str(),
            "id" | "kind" | "occurred" | "payload" | "evidence"
        )
    }) {
        return Err(Error::Invalid("unknown envelope field"));
    }
    let string = |name| {
        object
            .get(name)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or(Error::Invalid("missing or invalid event field"))
    };
    let id = string("id")?;
    let kind = string("kind")?;
    let occurred = string("occurred")?;
    if event_time(occurred).is_none() {
        return Err(Error::Invalid("invalid RFC 3339 event time"));
    }
    let (name, version) = kind
        .rsplit_once('@')
        .ok_or(Error::Invalid("event kind must have a version"))?;
    if !name.contains('.')
        || name.split('.').any(str::is_empty)
        || version.is_empty()
        || version.starts_with('0')
        || !version.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(Error::Invalid("invalid versioned event kind"));
    }
    let payload = object
        .get("payload")
        .ok_or(Error::Invalid("missing payload"))?
        .clone();
    let evidence = match object.get("evidence") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(s)) => Some(Some(s.clone())),
        _ => return Err(Error::Invalid("invalid evidence")),
    };
    let envelope = Envelope {
        id: id.into(),
        kind: kind.into(),
        occurred: occurred.into(),
        payload,
        evidence,
    };
    let canonical = canonical::encode(&value).map_err(Error::Json)?;
    Ok((envelope, canonical))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_instant_reads_one_way_and_never_early() {
        assert_eq!(instant_ms("1970-01-01T00:00:01Z"), Some(1_000));
        assert_eq!(instant_ms("1970-01-01T01:00:01+01:00"), Some(1_000));
        // A fraction under a millisecond is due at the next one, never the one before.
        assert_eq!(instant_ms("1970-01-01T00:00:01.000000001Z"), Some(1_001));
        assert_eq!(instant_ms("1970-01-01T00:00:01.0009Z"), Some(1_001));
        assert_eq!(instant_ms("1969-12-31T23:59:59.9995Z"), Some(0));
        for refused in [
            "1970-01-01 00:00:01Z",
            "1970-01-01_00:00:01Z",
            "1970-01-01T00:00:01",
            "1970-01-01T00:00:01.0000000001Z",
        ] {
            assert_eq!(instant_ms(refused), None, "{refused}");
        }
        // An event's time keeps any precision the parser takes, as before clock instants.
        assert!(event_time("1970-01-01T00:00:01.0000000001Z").is_some());
        assert!(event_time("1970-01-01 00:00:01Z").is_none());
    }

    #[test]
    fn envelope_digest_sender_fields() {
        let a = br#"{"kind":"parcel.delivered@1","id":"a","occurred":"2026-12-03T14:02:00+01:00","payload":{"z":1,"a":2}}"#;
        let b = br#"{ "payload": {"a": 2, "z": 1}, "occurred":"2026-12-03T14:02:00+01:00", "id":"a", "kind":"parcel.delivered@1" }"#;
        assert_eq!(parse(a).unwrap().1, parse(b).unwrap().1);
        let null = br#"{"kind":"parcel.delivered@1","id":"a","occurred":"2026-12-03T14:02:00+01:00","payload":{"z":1,"a":2},"evidence":null}"#;
        assert_ne!(parse(a).unwrap().1.sha256, parse(null).unwrap().1.sha256);
        assert_eq!(parse(a).unwrap().0.evidence, None);
        assert_eq!(parse(null).unwrap().0.evidence, Some(None));
        let with_evidence = br#"{"kind":"parcel.delivered@1","id":"a","occurred":"2026-12-03T14:02:00+01:00","payload":{},"evidence":"https://example.invalid"}"#;
        assert_eq!(
            parse(with_evidence).unwrap().0.evidence,
            Some(Some("https://example.invalid".into()))
        );
        let changed = br#"{"kind":"parcel.delivered@1","id":"a","occurred":"2026-12-03T13:02:00Z","payload":{"z":1,"a":2}}"#;
        assert_ne!(parse(a).unwrap().1.sha256, parse(changed).unwrap().1.sha256);
    }

    #[test]
    fn rejects_duplicate_keys_malformed_and_unknown_fields() {
        for input in [
        br#"{"kind":"x.y@1","id":"a","id":"b","occurred":"2026-12-03T13:02:00Z","payload":{}}"#.as_slice(),
        br#"{"kind":"x.y@1","id":"a","occurred":"2026-12-03T13:02:00Z","payload":{"a":1,"a":2}}"#,
        br#"{"kind":"x.y@1","id":"a","occurred":"not-a-date","payload":{}}"#,
        br#"{"kind":"x.y@1","id":"a","occurred":"2026-12-03X13:02:00Z","payload":{}}"#,
        br#"{"kind":"x.y@1","id":"a","occurred":"2026-12-03T13:02:00Z","payload":{"a":1,"\u0061":2}}"#,
        br#"{"kind":"x.y","id":"a","occurred":"2026-12-03T13:02:00Z","payload":{}}"#,
        br#"{"kind":"x.y@1","id":"a","occurred":"2026-12-03T13:02:00Z","payload":{},"trust":"owner"}"#,
        br#"{"kind":"x.y@1","id":"a","occurred":"2026-12-03T13:02:00Z","payload":{},"evidence":1}"#,
        br#"{"kind":"x.y@1","id":"a","occurred":"2026-12-03T13:02:00Z","payload":{}} true"#,
    ] { assert!(parse(input).is_err(), "{}", String::from_utf8_lossy(input)); }
    }
    #[test]
    fn omitted_and_null_evidence_are_distinct() {
        let mut envelope = Envelope {
            kind: "parcel.delivered@1".into(),
            id: "id".into(),
            occurred: "2026-12-03T14:02:00+01:00".into(),
            payload: (),
            evidence: None,
        };
        let omitted = envelope.clone();
        envelope.evidence = Some(None);
        assert_ne!(omitted, envelope);
    }

    #[test]
    fn admission_outcomes_preserve_store_identity() {
        let admitted: Admission<&str> = Admission::Admitted { admission_id: 12 };
        let duplicate: Admission<&str> = Admission::Duplicate { admission_id: 12 };
        let conflict: Admission<&str> = Admission::Conflict;
        assert_ne!(admitted, duplicate);
        assert_ne!(duplicate, conflict);
        assert_eq!(
            Admission::Invalid {
                errors: vec!["schema"]
            },
            Admission::<&str>::Invalid {
                errors: vec!["schema"]
            }
        );
    }

    #[test]
    fn admission_serialization_excludes_internal_conflict_identity() {
        assert_eq!(
            serde_json::to_value(Admission::<&str>::Admitted { admission_id: 12 }).unwrap(),
            serde_json::json!({"status":"admitted", "admission_id":12})
        );
        assert_eq!(
            serde_json::to_value(Admission::<&str>::Duplicate { admission_id: 12 }).unwrap(),
            serde_json::json!({"status":"duplicate", "admission_id":12})
        );
        assert_eq!(
            serde_json::to_value(Admission::<&str>::Conflict).unwrap(),
            serde_json::json!({"status":"conflict"})
        );
        assert_eq!(
            serde_json::to_value(Admission::<&str>::Invalid {
                errors: vec!["invalid_new_event"]
            })
            .unwrap(),
            serde_json::json!({"status":"invalid", "errors":["invalid_new_event"]})
        );
        assert_eq!(
            serde_json::to_value(Admission::<&str>::Unauthorized).unwrap(),
            serde_json::json!({"status":"unauthorized"})
        );
    }
}
