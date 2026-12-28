//! The clock as an event source: the approved event kinds `clock.once@1` and `clock.cron@1`, by
//! which a workflow is woken at the one instant its approved version names, or at each occurrence
//! of its five-field cron expression, and the event each occurrence becomes.
//!
//! The approved version holds the calendar: there is no other copy of it. One occurrence is one
//! event from the `clock` source whose id is the receipt the admission's uniqueness keeps,
//!
//! ```text
//! once:<workflow>:<version>                    once:rappel:1
//! cron:<workflow>:<version>:<occurrence>       cron:matin:1:2026-12-15T13:00:00Z
//! ```
//!
//! so the same occurrence of the same version is never admitted twice, whoever wakes for it,
//! however late, and across a restart. The event carries no data; its time (`now` in the
//! workflow's expressions) is the occurrence itself, never the time it was caught up at.

use crate::ids::{cron_prefix, once_event};
use bosco_core::definitions::validator::{clock_instant, cron_schedule};
use bosco_core::time::cron::{Cron, Due, Schedule, occurrence_text};
use bosco_core::time::instant;
use serde_json::{Value, json};
use time::OffsetDateTime;

use crate::store::definitions::{StoredDefinition, payload_less_kind};

pub(crate) const ONCE_KIND: &str = "clock.once";
pub(crate) const CRON_KIND: &str = "clock.cron";
pub(crate) const KIND_VERSION: i64 = 1;
/// The source every clock occurrence is admitted from.
pub(crate) const SOURCE: &str = "clock";

/// Both kinds as stored: a label and no payload schema, so no expression reads the event.
pub(crate) fn kind_definitions() -> Result<[StoredDefinition; 2], String> {
    Ok([
        payload_less_kind(ONCE_KIND, KIND_VERSION, "horloge")?,
        payload_less_kind(CRON_KIND, KIND_VERSION, "horloge récurrente")?,
    ])
}

/// When a version's clock fires: the instant it names, or its recurring schedule.
pub(crate) enum Timing {
    Once {
        /// The instant as the version writes it.
        at: String,
        at_ms: i64,
    },
    Recurring(Schedule),
}

impl Timing {
    /// The calendar of a definition; `None` when the clock does not start it.
    pub(crate) fn of(definition: &Value) -> Option<Self> {
        match clock_instant(definition) {
            Some((at, at_ms)) => Some(Self::Once { at, at_ms }),
            None => cron_schedule(definition).map(Self::Recurring),
        }
    }

    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::Once { .. } => ONCE_KIND,
            Self::Recurring(_) => CRON_KIND,
        }
    }

    /// What to admit at `cutoff` after `since`, the last instant handled, in Unix milliseconds:
    /// a passed instant once, however old; a schedule by its catch-up policy.
    pub(crate) fn due(&self, since: Option<i64>, cutoff: i64) -> Due {
        match self {
            Self::Once { at_ms, .. } => {
                let due = since.is_none_or(|since| since < *at_ms) && *at_ms <= cutoff;
                let runs: Vec<_> = instant::from_ms(*at_ms)
                    .filter(|_| due)
                    .into_iter()
                    .collect();
                Due {
                    missed: runs.len(),
                    runs,
                    overflow: false,
                }
            }
            Self::Recurring(schedule) => instant::from_ms(since.unwrap_or(cutoff))
                .zip(instant::from_ms(cutoff))
                .and_then(|(since, cutoff)| {
                    let due = schedule
                        .cron
                        .due(schedule.zone, since, cutoff, schedule.catch_up);
                    due.ok()
                })
                .unwrap_or_default(),
        }
    }

    /// The first instant strictly after `after`, both in Unix milliseconds.
    pub(crate) fn next_after(&self, after: i64) -> Option<i64> {
        match self {
            Self::Once { at_ms, .. } => Some(*at_ms).filter(|at| *at > after),
            Self::Recurring(schedule) => {
                let after = instant::from_ms(after)?;
                let next = schedule.cron.next_after(after, schedule.zone);
                next.ok().flatten().and_then(instant::to_ms)
            }
        }
    }

    /// How the event of `occurrence` writes its time.
    pub(crate) fn occurred(&self, occurrence: OffsetDateTime) -> String {
        match self {
            Self::Once { at, .. } => at.clone(),
            Self::Recurring(_) => occurrence_text(occurrence),
        }
    }

    /// The event `workflow`'s version `version` becomes at `occurrence`, as envelope JSON bytes.
    pub(crate) fn event(
        &self,
        workflow: &str,
        version: i64,
        occurrence: OffsetDateTime,
    ) -> Vec<u8> {
        let occurred = self.occurred(occurrence);
        let id = match self {
            Self::Once { .. } => once_event(workflow, version),
            Self::Recurring(_) => format!("{}{occurred}", cron_prefix(workflow, version)),
        };
        let envelope = json!({
            "id": id,
            "kind": format!("{}@{KIND_VERSION}", self.kind()),
            "occurred": occurred,
            "payload": {}
        });
        envelope.to_string().into_bytes()
    }
}

/// The instant an event id of `workflow`'s version `version` names, if it is one of its recurring
/// occurrences.
pub(crate) fn occurrence_of(id: &str, workflow: &str, version: i64) -> Option<OffsetDateTime> {
    let text = id.strip_prefix(&cron_prefix(workflow, version))?;
    // The same reading the event is admitted by, and the id's own form: a longer or shorter
    // spelling of an instant is not one of ours.
    let instant = bosco_core::input::event_time(text)?;
    (occurrence_text(instant) == text).then_some(instant)
}

/// The last instant handled for a recurring version, in Unix milliseconds: the greatest of its
/// approval, where the schedule starts, its last occurrence admitted and its skipped window.
pub(crate) fn handled_until(
    activated: Option<i64>,
    last: Option<OffsetDateTime>,
    skipped: Option<i64>,
) -> Option<i64> {
    [activated, last.and_then(instant::to_ms), skipped]
        .into_iter()
        .flatten()
        .max()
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
        let schedule = Schedule::parse("0 14 * * *", "Europe/Paris", None).unwrap();
        let timing = Timing::Recurring(schedule);
        let envelope: Value = serde_json::from_slice(&timing.event("matin", 2, at)).unwrap();
        assert_eq!(envelope["kind"], "clock.cron@1");
        assert_eq!(envelope["occurred"], "2026-12-15T13:00:00Z");
        assert_eq!(envelope["id"], "cron:matin:2:2026-12-15T13:00:00Z");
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
    }
}
