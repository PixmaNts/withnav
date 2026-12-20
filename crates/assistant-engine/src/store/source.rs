//! The HTTP input source rows in the store: their configuration, the payload schema check of an
//! already installed event kind, and the read `GET /api/v1/sources` serves.
#![allow(clippy::disallowed_macros)]

use assistant_api::web::{Diagnostic, SourceItem};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;

use super::{Store, StoreError};
use crate::source::{self, Configuration};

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

impl Store {
    /// The home's installed HTTP input sources, ordered by id.
    pub(crate) fn http_sources(&self) -> Result<Vec<SourceItem>, StoreError> {
        self.read(|tx| {
            let rows = tx
                .prepare("SELECT id, health, configuration FROM source WHERE kind=?1 ORDER BY id")?
                .query_map([source::SOURCE_KIND], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows
                .into_iter()
                .filter_map(|(id, health, text)| {
                    let configuration = Configuration::parse(&text)?;
                    Some(SourceItem {
                        id,
                        active_version: u64::try_from(configuration.active_version).ok()?,
                        generation: configuration.generation,
                        state: configuration.state.as_str().to_owned(),
                        health,
                    })
                })
                .collect())
        })
    }
}
