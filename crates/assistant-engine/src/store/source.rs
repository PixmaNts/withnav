//! The HTTP input source rows in the store: their configuration, the payload schema check of an
//! already installed event kind, the read `GET /api/v1/sources` serves, and the admission of one
//! source event with its health update in the same writer transaction.
#![allow(clippy::disallowed_macros)]

use std::sync::Arc;

use assistant_api::input::Admission;
use assistant_api::web::{Diagnostic, SourceItem, SourceOutage};
use assistant_core::time::cron::{Schedule, occurrence_text};
use assistant_core::time::schedule::CatchUp;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::admission::{Policy, SourceProof, admit_within};
use super::demo::pinned_allowance_ms;
use super::webhook::pause::{cap_reached, record_cap_hit};
use super::{Store, StoreError};
use crate::admission::ParsedEvent;
use crate::ports::clock::Clock;
use crate::source::{
    self, ActiveSource, Configuration, SourceAdmission, SourceClaim, SourceState, SourceStop,
};

/// The configuration of HTTP input source row `id`, when its row is an HTTP input.
pub(crate) fn configuration(
    tx: &Transaction<'_>,
    id: &str,
) -> rusqlite::Result<Option<Configuration>> {
    let row: Option<(String, String)> = tx
        .query_row(
            "SELECT kind, configuration FROM source WHERE id=?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    Ok(row
        .filter(|(kind, _)| kind == source::SOURCE_KIND)
        .and_then(|(_, text)| Configuration::parse(&text)))
}

/// The refusal of approving a source whose event kind is already installed with a different
/// payload schema: a changed schema would redefine what existing subscribers read, so the
/// declared payload schema is frozen at the first approval.
pub(crate) fn schema_conflict(
    tx: &Transaction<'_>,
    target_id: &str,
    definition: &Value,
) -> rusqlite::Result<Option<Vec<Diagnostic>>> {
    let stored: Option<String> = tx
        .query_row(
            "SELECT definition FROM definition_version
             WHERE target_kind='event_kind' AND target_id=?1 AND version=?2",
            params![target_id, source::EVENT_KIND_VERSION],
            |row| row.get(0),
        )
        .optional()?;
    let Some(text) = stored else {
        return Ok(None);
    };
    let identical = serde_json::from_str::<Value>(&text)
        .ok()
        .is_some_and(|kind| kind.get("payload") == Some(source::payload(definition)));
    if identical {
        return Ok(None);
    }
    Ok(Some(vec![Diagnostic {
        code: "event_kind_schema_mismatch".into(),
        path: "/event/payload".into(),
        step_id: None,
        message: format!(
            "the installed event kind {target_id}@{} has a different payload schema; a source's payload schema is fixed at its first approval",
            source::EVENT_KIND_VERSION
        ),
    }]))
}

/// The active definition, version and generation of source row `source_id`, when it is an active
/// HTTP input.
pub(crate) fn active_source(
    tx: &Transaction<'_>,
    source_id: &str,
) -> rusqlite::Result<Option<ActiveSource>> {
    let Some(configuration) = configuration(tx, source_id)? else {
        return Ok(None);
    };
    if configuration.state != SourceState::Active {
        return Ok(None);
    }
    let text: Option<String> = tx
        .query_row(
            "SELECT definition FROM definition_version
             WHERE target_kind=?1 AND target_id=?2 AND version=?3",
            params![source::TARGET_KIND, source_id, configuration.active_version],
            |row| row.get(0),
        )
        .optional()?;
    let Some(text) = text else {
        return Ok(None);
    };
    let Ok(definition) = serde_json::from_str::<Value>(&text) else {
        return Ok(None);
    };
    Ok(Some(ActiveSource {
        id: source_id.to_owned(),
        version: configuration.active_version,
        generation: configuration.generation,
        definition,
    }))
}

/// One source admission's policy: the source must still be active at the claimed generation, and
/// subscribers get their pinned allowance, except those at their daily cap, which get no run.
struct SourcePolicy {
    source_id: String,
    generation: i64,
}

impl Policy for SourcePolicy {
    fn recheck(
        &self,
        tx: &Transaction<'_>,
        proof: &SourceProof,
        _now_ms: i64,
    ) -> rusqlite::Result<bool> {
        Ok(proof.source_id == self.source_id
            && proof.credential_version == self.generation
            && configuration(tx, &self.source_id)?.is_some_and(|configuration| {
                configuration.state == SourceState::Active
                    && configuration.generation == self.generation
            }))
    }

    fn accepts_new(
        &self,
        _: &Transaction<'_>,
        _: &str,
        _: &ParsedEvent,
        _: i64,
    ) -> rusqlite::Result<Vec<String>> {
        Ok(Vec::new())
    }

    fn allowance_ms(&self, tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<i64> {
        pinned_allowance_ms(tx, workflow)
    }

    /// A subscriber at its daily cap misses the event, whose id is admitted all the same: a later
    /// read of it is a duplicate, so nothing is replayed after midnight.
    fn withholds(&self, tx: &Transaction<'_>, workflow: &str, now: i64) -> rusqlite::Result<bool> {
        let reached = cap_reached(tx, workflow, now)?;
        if reached {
            record_cap_hit(tx, workflow, now)?;
        }
        Ok(reached)
    }
}

fn mark_checked(tx: &Transaction<'_>, source_id: &str, now: i64) -> rusqlite::Result<()> {
    tx.execute(
        "UPDATE source SET health='checked', last_success=?2, last_error=NULL WHERE id=?1",
        params![source_id, now],
    )?;
    clear_last_error_at(tx, source_id)?;
    tx.execute(
        "DELETE FROM kv_entry WHERE owner_kind='source.failing' AND owner_id=?1",
        [source_id],
    )?;
    Ok(())
}

/// The failed checks in a row that make a source's outage one to tell the owner.
const LASTING: i64 = 3;

/// Keep `value` under `key` of the source's run of failed checks: `checks`, how many in a row, and
/// `since`, when the first failed. They live in `kv_entry`, as the instant of the last failure.
fn set_failing(
    tx: &Transaction<'_>,
    source_id: &str,
    key: &str,
    value: i64,
) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO kv_entry(owner_kind,owner_id,key,size,value)
         VALUES ('source.failing',?1,?2,length(?3),?3)
         ON CONFLICT(owner_kind,owner_id,key) DO UPDATE
         SET size=excluded.size, value=excluded.value",
        params![source_id, key, value.to_string()],
    )?;
    Ok(())
}

/// Count one more failed check. Release 0.12.0 kept only the last failure: a source already
/// failing when this count first runs has failed at least that once.
fn count_failure(tx: &Transaction<'_>, source_id: &str, now: i64) -> rusqlite::Result<()> {
    let number = |kind: &str, key: &str| {
        tx.query_row(
            "SELECT CAST(value AS INTEGER) FROM kv_entry
             WHERE owner_kind=?1 AND owner_id=?2 AND key=?3",
            params![kind, source_id, key],
            |row| row.get::<_, i64>(0),
        )
        .optional()
    };
    let (checks, since) = match number("source.failing", "checks")? {
        Some(0) => (0, Some(now)),
        Some(checks) => (checks, None),
        None => match number("source.last_error_at", "at")? {
            Some(at) => (1, Some(at)),
            None => (0, Some(now)),
        },
    };
    if let Some(since) = since {
        set_failing(tx, source_id, "since", since)?;
    }
    set_failing(tx, source_id, "checks", checks.saturating_add(1))
}

/// A new version of a source starts its run of failed checks again: the old version's failures
/// say nothing of it.
pub(super) fn restart_failures(tx: &Transaction<'_>, source_id: &str) -> rusqlite::Result<()> {
    set_failing(tx, source_id, "checks", 0)
}

/// The instant of the last failed check lives in `kv_entry` beside the short reason, so the
/// existing source table needs no schema change.
fn set_last_error_at(tx: &Transaction<'_>, source_id: &str, now: i64) -> rusqlite::Result<()> {
    let value = now.to_string();
    tx.execute(
        "INSERT INTO kv_entry(owner_kind,owner_id,key,size,value)
         VALUES ('source.last_error_at',?1,'at',length(?2),?2)
         ON CONFLICT(owner_kind,owner_id,key) DO UPDATE
         SET size=excluded.size, value=excluded.value",
        params![source_id, value],
    )?;
    Ok(())
}

fn clear_last_error_at(tx: &Transaction<'_>, source_id: &str) -> rusqlite::Result<()> {
    tx.execute(
        "DELETE FROM kv_entry WHERE owner_kind='source.last_error_at' AND owner_id=?1 AND key='at'",
        [source_id],
    )?;
    Ok(())
}

fn occurred_text(now: i64) -> rusqlite::Result<String> {
    time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(now) * 1_000_000)
        .ok()
        .and_then(|at| at.format(&Rfc3339).ok())
        .ok_or(rusqlite::Error::InvalidQuery)
}

fn rfc3339_ms(ms: i64) -> Option<String> {
    time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
        .ok()?
        .format(&Rfc3339)
        .ok()
}

fn at_ms(ms: i64) -> Option<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000).ok()
}

/// The schedule a source definition names, with the default `once` catch-up policy: missed
/// occurrences collapse into one run.
fn schedule_of(definition: &Value) -> Option<Schedule> {
    let expression = definition["schedule"]["expression"].as_str()?;
    let timezone = definition["schedule"]["timezone"].as_str()?;
    Schedule::parse(expression, timezone, None).ok()
}

/// `kind, health, last_success, last_error, last_error_at, configuration`.
type SourceRow = (
    String,
    String,
    Option<i64>,
    Option<String>,
    Option<i64>,
    String,
);

/// One HTTP input source row as the API lists it.
fn source_item(tx: &Transaction<'_>, id: &str) -> rusqlite::Result<Option<SourceItem>> {
    let row: Option<SourceRow> = tx
        .query_row(
            "SELECT kind, health, last_success, last_error,
                (SELECT CAST(value AS INTEGER) FROM kv_entry
                 WHERE owner_kind='source.last_error_at' AND owner_id=source.id AND key='at'),
                configuration
             FROM source WHERE id=?1",
            [id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .optional()?;
    let Some((kind, health, last_success, last_error, last_error_at, text)) = row else {
        return Ok(None);
    };
    if kind != source::SOURCE_KIND {
        return Ok(None);
    }
    let Some(configuration) = Configuration::parse(&text) else {
        return Ok(None);
    };
    let Some(active_version) = u64::try_from(configuration.active_version).ok() else {
        return Ok(None);
    };
    Ok(Some(SourceItem {
        id: id.to_owned(),
        active_version,
        generation: configuration.generation,
        state: configuration.state.as_str().to_owned(),
        health,
        last_success: last_success.and_then(rfc3339_ms),
        last_error,
        last_error_at: last_error_at.and_then(rfc3339_ms),
    }))
}

/// Claim the one due occurrence of active source `source_id` at `cutoff_ms`: compute the newest
/// occurrence after its cursor with `once` catch-up, re-check the source active in this
/// transaction, and advance the cursor to it so the occurrence is claimed once across restarts.
fn claim_occurrence(
    tx: &Transaction<'_>,
    source_id: &str,
    cutoff_ms: i64,
) -> rusqlite::Result<Option<SourceClaim>> {
    let Some(active) = configuration(tx, source_id)? else {
        return Ok(None);
    };
    if active.state != SourceState::Active {
        return Ok(None);
    }
    let text: Option<String> = tx
        .query_row(
            "SELECT definition FROM definition_version
             WHERE target_kind=?1 AND target_id=?2 AND version=?3",
            params![source::TARGET_KIND, source_id, active.active_version],
            |row| row.get(0),
        )
        .optional()?;
    let Some(text) = text else {
        return Ok(None);
    };
    let Ok(definition) = serde_json::from_str::<Value>(&text) else {
        return Ok(None);
    };
    let Some(schedule) = schedule_of(&definition) else {
        return Ok(None);
    };
    let Some(cutoff_at) = at_ms(cutoff_ms) else {
        return Ok(None);
    };
    let cursor: Option<String> = tx
        .query_row(
            "SELECT cursor FROM source WHERE id=?1",
            [source_id],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    let Some(since) = cursor
        .as_deref()
        .and_then(|text| OffsetDateTime::parse(text, &Rfc3339).ok())
    else {
        tx.execute(
            "UPDATE source SET cursor=?2 WHERE id=?1 AND kind=?3",
            params![source_id, occurred_text(cutoff_ms)?, source::SOURCE_KIND],
        )?;
        return Ok(None);
    };
    let Ok(due) = schedule
        .cron
        .due(schedule.zone, since, cutoff_at, CatchUp::One)
    else {
        return Ok(None);
    };
    let Some(occurrence) = due.runs.last() else {
        return Ok(None);
    };
    let claimed = occurrence_text(*occurrence);
    // Re-check inside this transaction that the source is still active at the same generation
    // and active version before claiming the occurrence for that binding.
    let Some(current) = configuration(tx, source_id)? else {
        return Ok(None);
    };
    if current.state != SourceState::Active
        || current.generation != active.generation
        || current.active_version != active.active_version
    {
        return Ok(None);
    }
    tx.execute(
        "UPDATE source SET cursor=?2 WHERE id=?1 AND kind=?3",
        params![source_id, claimed, source::SOURCE_KIND],
    )?;
    Ok(Some(SourceClaim {
        occurrence: claimed,
        generation: current.generation,
        version: current.active_version,
    }))
}

/// Moves the schedule of every HTTP input source to `now_ms`, so what came due before is never
/// fetched; the sources in service that missed an occurrence. One never scanned starts at its
/// first scan, as always.
pub(super) fn skip_missed(tx: &Transaction<'_>, now_ms: i64) -> rusqlite::Result<Vec<String>> {
    let sources: Vec<(String, String)> = tx
        .prepare("SELECT id, cursor FROM source WHERE kind=?1 AND cursor IS NOT NULL ORDER BY id")?
        .query_map([source::SOURCE_KIND], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let now = at_ms(now_ms).ok_or(rusqlite::Error::InvalidQuery)?;
    let mut missed = Vec::new();
    for (id, cursor) in sources {
        let since = OffsetDateTime::parse(&cursor, &Rfc3339).ok();
        if since.is_some_and(|since| since >= now) {
            continue;
        }
        let schedule = active_source(tx, &id)?.and_then(|active| schedule_of(&active.definition));
        if let (Some(schedule), Some(since)) = (schedule, since)
            && let Ok(due) = schedule.cron.due(schedule.zone, since, now, CatchUp::One)
            && due.missed > 0
        {
            missed.push(id.clone());
        }
        tx.execute(
            "UPDATE source SET cursor=?2 WHERE id=?1",
            params![id, occurred_text(now_ms)?],
        )?;
    }
    Ok(missed)
}

impl Store {
    /// The HTTP input sources in service that failed their last [`LASTING`] checks or more,
    /// ordered by id.
    pub(crate) fn source_outages(&self) -> Result<Vec<SourceOutage>, StoreError> {
        self.read(|tx| {
            let rows = tx
                .prepare(
                    "SELECT s.id, COALESCE(s.last_error,''), CAST(since.value AS INTEGER),
                        s.configuration
                     FROM source s
                     JOIN kv_entry checks ON checks.owner_kind='source.failing'
                       AND checks.owner_id=s.id AND checks.key='checks'
                     LEFT JOIN kv_entry since ON since.owner_kind='source.failing'
                       AND since.owner_id=s.id AND since.key='since'
                     WHERE s.kind=?1 AND CAST(checks.value AS INTEGER)>=?2 ORDER BY s.id",
                )?
                .query_map(params![source::SOURCE_KIND, LASTING], |row| {
                    Ok((
                        SourceOutage {
                            source_id: row.get(0)?,
                            reason: row.get(1)?,
                            since: row.get::<_, Option<i64>>(2)?.and_then(rfc3339_ms),
                        },
                        row.get::<_, String>(3)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows
                .into_iter()
                .filter(|(_, text)| {
                    Configuration::parse(text)
                        .is_some_and(|configuration| configuration.state == SourceState::Active)
                })
                .map(|(outage, _)| outage)
                .collect())
        })
    }

    /// The home's installed HTTP input sources, ordered by id.
    pub(crate) fn http_sources(&self) -> Result<Vec<SourceItem>, StoreError> {
        self.read(|tx| {
            let rows = tx
                .prepare(
                    "SELECT id, health, last_success, last_error,
                        (SELECT CAST(value AS INTEGER) FROM kv_entry
                         WHERE owner_kind='source.last_error_at' AND owner_id=source.id AND key='at'),
                        configuration
                     FROM source WHERE kind=?1 ORDER BY id",
                )?
                .query_map([source::SOURCE_KIND], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<i64>>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, Option<i64>>(4)?,
                        row.get::<_, String>(5)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows
                .into_iter()
                .filter_map(
                    |(id, health, last_success, last_error, last_error_at, text)| {
                        let configuration = Configuration::parse(&text)?;
                        Some(SourceItem {
                            id,
                            active_version: u64::try_from(configuration.active_version).ok()?,
                            generation: configuration.generation,
                            state: configuration.state.as_str().to_owned(),
                            health,
                            last_success: last_success.and_then(rfc3339_ms),
                            last_error,
                            last_error_at: last_error_at.and_then(rfc3339_ms),
                        })
                    },
                )
                .collect())
        })
    }

    /// The active definition, version and generation of source row `source_id`.
    pub(crate) fn active_source(
        &self,
        source_id: &str,
    ) -> Result<Option<ActiveSource>, StoreError> {
        self.read(|tx| active_source(tx, source_id))
    }

    /// Admit one event of source `source_id` at `generation` in one writer transaction: refuse
    /// when the source is stopped or another approval moved the generation; skip an id already
    /// admitted for this source (first seen wins, no conflict record); otherwise admit through
    /// `admit_within` and record health checked with the time in the same transaction.
    pub(crate) async fn admit_source_event(
        &self,
        source_id: String,
        generation: i64,
        payload: Value,
        event_id: String,
        clock: Arc<dyn Clock>,
    ) -> Result<SourceAdmission, StoreError> {
        let boundary = self.admission_boundary();
        self.write(move |tx| {
            let now =
                crate::run::clock_ms(clock.as_ref()).map_err(|_| rusqlite::Error::InvalidQuery)?;
            let Some(current) = configuration(tx, &source_id)? else {
                return Ok(SourceAdmission::Stopped);
            };
            if current.generation != generation {
                return Ok(SourceAdmission::Superseded);
            }
            if current.state != SourceState::Active {
                return Ok(SourceAdmission::Stopped);
            }
            let existing: Option<i64> = tx
                .query_row(
                    "SELECT admission_id FROM event WHERE source_id=?1 AND event_id=?2",
                    params![source_id, event_id],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(admission_id) = existing {
                mark_checked(tx, &source_id, now)?;
                return Ok(SourceAdmission::Duplicate { admission_id });
            }
            let envelope = serde_json::json!({
                "id": event_id,
                "kind": format!("{source_id}@{}", source::EVENT_KIND_VERSION),
                "occurred": occurred_text(now)?,
                "payload": payload,
            });
            let bytes = serde_json::to_vec(&envelope)
                .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
            let event = ParsedEvent::parse(&bytes).map_err(|_| rusqlite::Error::InvalidQuery)?;
            let proof = SourceProof {
                source_id: source_id.clone(),
                credential_id: source_id.clone(),
                credential_version: generation,
                signed_at_seconds: None,
            };
            let policy = SourcePolicy {
                source_id: source_id.clone(),
                generation,
            };
            let admitted = admit_within(
                tx,
                &boundary,
                &proof,
                std::slice::from_ref(&event),
                now,
                &policy,
            )?;
            let outcomes = admitted.map_err(|_| rusqlite::Error::InvalidQuery)?;
            match outcomes.into_iter().next() {
                Some(Admission::Admitted { admission_id }) => {
                    mark_checked(tx, &source_id, now)?;
                    Ok(SourceAdmission::Admitted { admission_id })
                }
                Some(Admission::Duplicate { admission_id }) => {
                    mark_checked(tx, &source_id, now)?;
                    Ok(SourceAdmission::Duplicate { admission_id })
                }
                Some(Admission::Unauthorized) => Ok(match configuration(tx, &source_id)? {
                    Some(current) if current.generation != generation => {
                        SourceAdmission::Superseded
                    }
                    _ => SourceAdmission::Stopped,
                }),
                _ => Err(rusqlite::Error::InvalidQuery),
            }
        })
        .await
    }

    /// Record a failed fetch or run's short fixed reason on source `source_id`, only while it is
    /// still active at `generation`; returns whether it was recorded.
    pub(crate) async fn record_source_unhealthy(
        &self,
        source_id: String,
        generation: i64,
        reason: String,
        clock: Arc<dyn Clock>,
    ) -> Result<bool, StoreError> {
        self.write(move |tx| {
            let Some(current) = configuration(tx, &source_id)? else {
                return Ok(false);
            };
            if current.state != SourceState::Active || current.generation != generation {
                return Ok(false);
            }
            let now =
                crate::run::clock_ms(clock.as_ref()).map_err(|_| rusqlite::Error::InvalidQuery)?;
            tx.execute(
                "UPDATE source SET health='could_not_check', last_error=?2 WHERE id=?1",
                params![source_id, reason],
            )?;
            count_failure(tx, &source_id, now)?;
            set_last_error_at(tx, &source_id, now)?;
            Ok(true)
        })
        .await
    }

    /// Claim the one due occurrence of active source `source_id` at `cutoff_ms`.
    pub(crate) async fn claim_source_occurrence(
        &self,
        source_id: String,
        cutoff_ms: i64,
    ) -> Result<Option<SourceClaim>, StoreError> {
        self.write(move |tx| claim_occurrence(tx, &source_id, cutoff_ms))
            .await
    }

    /// Stop source `source_id` at `generation`: persisted; a different generation changes nothing
    /// and reports the source as it is. Already stopped at that generation is the same answer.
    pub(crate) async fn stop_source(
        &self,
        source_id: String,
        generation: i64,
    ) -> Result<SourceStop, StoreError> {
        self.write(move |tx| {
            let Some(item) = source_item(tx, &source_id)? else {
                return Ok(SourceStop::Missing);
            };
            let Some(mut configuration) = configuration(tx, &source_id)? else {
                return Ok(SourceStop::Missing);
            };
            if configuration.generation != generation {
                return Ok(SourceStop::GenerationChanged(item));
            }
            if configuration.state != SourceState::Stopped {
                configuration.state = SourceState::Stopped;
                tx.execute(
                    "UPDATE source SET configuration=?2 WHERE id=?1 AND kind=?3",
                    params![source_id, configuration.text(), source::SOURCE_KIND],
                )?;
            }
            let item = source_item(tx, &source_id)?.ok_or(rusqlite::Error::InvalidQuery)?;
            Ok(SourceStop::Stopped(item))
        })
        .await
    }
}
