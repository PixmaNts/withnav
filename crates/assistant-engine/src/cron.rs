//! The recurring clock as an event source: the approved event kind `clock.cron@1`, by which an
//! approved workflow is woken at each occurrence of a five-field cron expression, and the event
//! each occurrence becomes.
//!
//! The approved version holds the schedule: there is no other copy of it. One occurrence is one
//! event from the `cron` source whose id,
//!
//! ```text
//! cron:<workflow>:<version>:<occurrence>      cron:matin:1:2026-12-15T13:00:00Z
//! ```
//!
//! names the instant the schedule computed, in UTC to the second (RFC 3339, `Z`), is the receipt
//! the admission's uniqueness keeps: the same occurrence of the same version is never admitted
//! twice, whoever wakes for it, however late, and across a restart. The event carries no data;
//! its time (`now` in the workflow's expressions) is the occurrence itself, never the time it
//! was caught up at. What was missed while the host was off is read back from the last such
//! receipt, so nothing else is stored.

use assistant_core::time::cron::{Cron, Schedule, occurrence_text};
use serde_json::{Value, json};
use time::OffsetDateTime;

use crate::store::demo::StoredDefinition;

pub const KIND: &str = "clock.cron";
pub const KIND_VERSION: i64 = 1;
/// The source every recurring occurrence is admitted from.
pub(crate) const SOURCE: &str = "cron";
/// The label of the kind.
pub const LABEL: &str = "horloge récurrente";

/// The kind as stored: a label and no payload schema, so no expression reads the event.
pub(crate) fn kind_definition() -> Result<StoredDefinition, String> {
    let value = json!({
        "lang": 1, "kind": "event_kind", "id": KIND, "version": KIND_VERSION, "label": LABEL
    });
    StoredDefinition::of(KIND, &value)
}

/// The id prefix every occurrence of `workflow`'s version `version` shares.
pub(crate) fn event_prefix(workflow: &str, version: i64) -> String {
    format!("cron:{workflow}:{version}:")
}

/// The id of the occurrence of `workflow`'s version `version` at `occurrence`.
pub(crate) fn event_id(workflow: &str, version: i64, occurrence: OffsetDateTime) -> String {
    format!(
        "{}{}",
        event_prefix(workflow, version),
        occurrence_text(occurrence)
    )
}

/// The instant an event id of `workflow`'s version `version` names, if it is one of its
/// occurrences.
pub(crate) fn occurrence_of(id: &str, workflow: &str, version: i64) -> Option<OffsetDateTime> {
    let text = id.strip_prefix(&event_prefix(workflow, version))?;
    // The same reading the event is admitted by, and the id's own form: a longer or shorter
    // spelling of an instant is not one of ours.
    let instant = assistant_core::input::event_time(text)?;
    (occurrence_text(instant) == text).then_some(instant)
}

/// The event `workflow`'s version `version` becomes at `occurrence`, as envelope JSON bytes.
pub(crate) fn event(workflow: &str, version: i64, occurrence: OffsetDateTime) -> Vec<u8> {
    let envelope: Value = json!({
        "id": event_id(workflow, version, occurrence),
        "kind": format!("{KIND}@{KIND_VERSION}"),
        "occurred": occurrence_text(occurrence),
        "payload": {}
    });
    envelope.to_string().into_bytes()
}

const WEEKDAYS: [&str; 7] = [
    "dimanche", "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi",
];

fn single(field: &str) -> Option<u8> {
    field
        .parse()
        .ok()
        .filter(|_| field.bytes().all(|b| b.is_ascii_digit()))
}

/// `*/n` with n over one.
fn every(field: &str) -> Option<u8> {
    single(field.strip_prefix("*/")?).filter(|n| *n > 1)
}

fn list(field: &str) -> Option<Vec<u8>> {
    field.split(',').map(single).collect()
}

fn clock_time(hour: u8, minute: u8) -> String {
    format!("{hour:02}:{minute:02}")
}

fn weekday(day: u8) -> &'static str {
    WEEKDAYS[usize::from(day % 7)]
}

/// The schedule in plain French, as the owner reads it: "toutes les 5 minutes", "chaque heure",
/// "chaque jour à 14:00". An expression none of the common shapes fits is quoted whole.
pub(crate) fn describe(cron: &Cron) -> String {
    let [minute, hour, day, month, week] = cron.fields().each_ref().map(String::as_str);
    let rest_is_star = |fields: &[&str]| fields.iter().all(|field| *field == "*");
    let at = |hours: Vec<u8>, minute: u8| {
        let times: Vec<String> = hours.iter().map(|hour| clock_time(*hour, minute)).collect();
        match times.split_last() {
            Some((last, [])) => format!("à {last}"),
            Some((last, first)) => format!("à {} et {last}", first.join(", ")),
            None => String::new(),
        }
    };
    if rest_is_star(&[minute, hour, day, month, week]) {
        return "chaque minute".into();
    }
    if let (Some(step), true) = (every(minute), rest_is_star(&[hour, day, month, week])) {
        return format!("toutes les {step} minutes");
    }
    if let (Some(minute), true) = (single(minute), rest_is_star(&[hour, day, month, week])) {
        return match minute {
            0 => "chaque heure".into(),
            minute => format!("chaque heure, à la minute {minute}"),
        };
    }
    if let (Some(0), Some(step), true) = (
        single(minute),
        every(hour),
        rest_is_star(&[day, month, week]),
    ) {
        return format!("toutes les {step} heures");
    }
    if let (Some(minute), Some(hours)) = (single(minute), list(hour)) {
        let when = at(hours, minute);
        if rest_is_star(&[day, month, week]) {
            return format!("chaque jour {when}");
        }
        if rest_is_star(&[day, month]) {
            if let Some(days) = list(week) {
                let names: Vec<&str> = days.iter().map(|d| weekday(*d)).collect();
                if let Some((last, [])) = names.split_last() {
                    return format!("chaque {last} {when}");
                }
            }
            if week == "1-5" {
                return format!("du lundi au vendredi {when}");
            }
        }
        if rest_is_star(&[month, week])
            && let Some(day) = single(day)
        {
            return match day {
                1 => format!("le 1er de chaque mois {when}"),
                day => format!("le {day} de chaque mois {when}"),
            };
        }
    }
    format!("selon l’expression « {} »", cron.text())
}

/// The schedule's words with its zone: "chaque jour à 14:00 (Europe/Paris)".
pub(crate) fn sentence(schedule: &Schedule) -> String {
    format!("{} ({})", describe(&schedule.cron), schedule.timezone)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(expression: &str) -> String {
        describe(&Cron::parse(expression).unwrap())
    }

    #[test]
    fn the_common_schedules_read_in_plain_french() {
        for (expression, wanted) in [
            ("* * * * *", "chaque minute"),
            ("*/5 * * * *", "toutes les 5 minutes"),
            ("0 * * * *", "chaque heure"),
            ("30 * * * *", "chaque heure, à la minute 30"),
            ("0 */6 * * *", "toutes les 6 heures"),
            ("0 14 * * *", "chaque jour à 14:00"),
            ("5 8,12,18 * * *", "chaque jour à 08:05, 12:05 et 18:05"),
            ("0 9 * * 1", "chaque lundi à 09:00"),
            ("0 9 * * 7", "chaque dimanche à 09:00"),
            ("0 9 * * 1-5", "du lundi au vendredi à 09:00"),
            ("30 7 1 * *", "le 1er de chaque mois à 07:30"),
            ("30 7 15 * *", "le 15 de chaque mois à 07:30"),
            ("0 0 13 * 5", "selon l’expression « 0 0 13 * 5 »"),
            ("*/10 8-18 * * *", "selon l’expression « */10 8-18 * * * »"),
        ] {
            assert_eq!(said(expression), wanted, "{expression}");
        }
    }

    #[test]
    fn an_occurrence_is_named_by_its_instant_in_utc() {
        let at = OffsetDateTime::parse(
            "2026-12-15T14:00:00+01:00",
            &time::format_description::well_known::Rfc3339,
        )
        .unwrap();
        assert_eq!(
            event_id("matin", 2, at),
            "cron:matin:2:2026-12-15T13:00:00Z"
        );
        assert_eq!(
            occurrence_of("cron:matin:2:2026-12-15T13:00:00Z", "matin", 2),
            Some(at)
        );
        // Another version, another workflow, another spelling of the same instant: not ours.
        for id in [
            "cron:matin:1:2026-12-15T13:00:00Z",
            "cron:soir:2:2026-12-15T13:00:00Z",
            "cron:matin:2:2026-12-15T14:00:00+01:00",
            "cron:matin:2:2026-12-15T13:00:00.5Z",
            "once:matin:2",
        ] {
            assert_eq!(occurrence_of(id, "matin", 2), None, "{id}");
        }
        let envelope: Value = serde_json::from_slice(&event("matin", 2, at)).unwrap();
        assert_eq!(envelope["kind"], "clock.cron@1");
        assert_eq!(envelope["occurred"], "2026-12-15T13:00:00Z");
        assert_eq!(envelope["id"], "cron:matin:2:2026-12-15T13:00:00Z");
    }
}
