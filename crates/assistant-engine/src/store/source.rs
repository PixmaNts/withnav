//! The HTTP input source rows in the store: their configuration, the payload schema check of an
//! already installed event kind, the read `GET /api/v1/sources` serves, and the admission of one
//! source event with its health update in the same writer transaction.
#![allow(clippy::disallowed_macros)]

use std::sync::Arc;

use assistant_api::input::Admission;
use assistant_api::web::{Diagnostic, SourceItem};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;
use time::format_description::well_known::Rfc3339;

use super::admission::{Policy, SourceProof, admit_within};
use super::demo::pinned_allowance_ms;
use super::{Store, StoreError};
use crate::admission::ParsedEvent;
use crate::ports::clock::Clock;
use crate::source::{self, ActiveSource, Configuration, SourceAdmission, SourceState};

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
/// subscribers get their pinned allowance.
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
}

fn mark_checked(tx: &Transaction<'_>, source_id: &str, now: i64) -> rusqlite::Result<()> {
    tx.execute(
        "UPDATE source SET health='checked', last_success=?2, last_error=NULL WHERE id=?1",
        params![source_id, now],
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

impl Store {
    /// The home's installed HTTP input sources, ordered by id.
    pub(crate) fn http_sources(&self) -> Result<Vec<SourceItem>, StoreError> {
        self.read(|tx| {
            let rows = tx
                .prepare(
                    "SELECT id, health, last_success, last_error, configuration
                     FROM source WHERE kind=?1 ORDER BY id",
                )?
                .query_map([source::SOURCE_KIND], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<i64>>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, String>(4)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows
                .into_iter()
                .filter_map(|(id, health, last_success, last_error, text)| {
                    let configuration = Configuration::parse(&text)?;
                    Some(SourceItem {
                        id,
                        active_version: u64::try_from(configuration.active_version).ok()?,
                        generation: configuration.generation,
                        state: configuration.state.as_str().to_owned(),
                        health,
                        last_success: last_success.and_then(rfc3339_ms),
                        last_error,
                    })
                })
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
    ) -> Result<bool, StoreError> {
        self.write(move |tx| {
            let Some(current) = configuration(tx, &source_id)? else {
                return Ok(false);
            };
            if current.state != SourceState::Active || current.generation != generation {
                return Ok(false);
            }
            tx.execute(
                "UPDATE source SET health='could_not_check', last_error=?2 WHERE id=?1",
                params![source_id, reason],
            )?;
            Ok(true)
        })
        .await
    }
}
