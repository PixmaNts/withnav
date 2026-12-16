//! Settings transactions; authentication, full validation and offline locking are not wired.
#![allow(clippy::disallowed_macros)]

mod admin;

use super::{Store, StoreError};
use crate::settings::{Snapshot, price_micro_units, validate};
use rusqlite::params;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Eq, PartialEq)]
pub enum WriteResult {
    Applied(u64),
    Stale,
    Invalid,
}

impl Store {
    /// Read a detached snapshot. This function does not modify settings rows.
    pub(crate) async fn read_settings(&self) -> Result<Snapshot, StoreError> {
        self.write(|tx| {
            let revision: i64 = tx.query_row(
                "SELECT revision FROM settings_revision WHERE singleton=1",
                [],
                |r| r.get(0),
            )?;
            let mut stmt = tx.prepare("SELECT key,value FROM setting ORDER BY key")?;
            let values = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .map(|row| {
                    let (key, value) = row?;
                    let value: Value = serde_json::from_str(&value).map_err(|e| {
                        rusqlite::Error::FromSqlConversionFailure(
                            1,
                            rusqlite::types::Type::Text,
                            Box::new(e),
                        )
                    })?;
                    Ok((key, value))
                })
                .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
            Ok(Snapshot {
                revision: u64::try_from(revision).map_err(|_| rusqlite::Error::InvalidQuery)?,
                values,
            })
        })
        .await
    }

    /// Seed only an empty table, or apply a validated revision-CAS batch.
    /// This is an internal transaction primitive, not an authorization boundary.
    pub(crate) async fn write_settings(
        &self,
        expected: u64,
        changes: BTreeMap<String, Value>,
        actor: String,
        now: i64,
        seed: bool,
    ) -> Result<WriteResult, StoreError> {
        if changes.is_empty() || validate(&changes).is_err() || actor.is_empty() {
            return Ok(WriteResult::Invalid);
        }
        self.write(move |tx| {
            let current: i64 = tx.query_row("SELECT revision FROM settings_revision WHERE singleton=1", [], |r| r.get(0))?;
            if u64::try_from(current).ok() != Some(expected) { return Ok(WriteResult::Stale); }
            if seed && tx.query_row("SELECT EXISTS(SELECT 1 FROM setting)", [], |r| r.get::<_,bool>(0))? { return Ok(WriteResult::Stale); }
            let revision = current.checked_add(1).ok_or(rusqlite::Error::InvalidQuery)?;
            for (key,value) in &changes {
                let old: Option<String> = tx.query_row("SELECT value FROM setting WHERE key=?1", [key], |r| r.get(0)).optional()?;
                let new = if key.starts_with("prices.") { price_micro_units(value.as_str().ok_or(rusqlite::Error::InvalidQuery)?).map_err(|_| rusqlite::Error::InvalidQuery)?.to_string() } else { value.to_string() };
                tx.execute("INSERT INTO setting(key,value,revision) VALUES(?1,?2,?3) ON CONFLICT(key) DO UPDATE SET value=excluded.value,revision=excluded.revision",params![key,new,revision])?;
                tx.execute("INSERT INTO settings_audit(revision,key,changed_at,actor,old_value,new_value) VALUES(?1,?2,?3,?4,?5,?6)",params![revision,key,now,actor,old,new])?;
            }
            tx.execute("UPDATE settings_revision SET revision=?1 WHERE singleton=1",[revision])?;
            tx.execute("INSERT INTO change_log(entity_type,revision,projection) VALUES('settings',?1,?2)",params![revision,serde_json::json!({"keys": changes.keys().collect::<Vec<_>>()}).to_string()])?;
            Ok(WriteResult::Applied(u64::try_from(revision).map_err(|_| rusqlite::Error::InvalidQuery)?))
        }).await
    }
}

use rusqlite::OptionalExtension;

#[cfg(test)]
mod tests;
