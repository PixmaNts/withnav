//! The administration document as the store keeps it: two `setting` rows, one revision, one audit
//! trail. Only the document's own keys are written here, so a settings write of another section
//! (prices) never collides with an administrative one.
#![allow(clippy::disallowed_macros)]

use super::WriteResult;
use super::{Store, StoreError};
use rusqlite::{OptionalExtension, params};
use serde_json::Value;
use std::collections::BTreeMap;
use std::collections::BTreeSet;

pub(crate) struct DiscoverySnapshot {
    pub ids: BTreeSet<String>,
    pub new: Vec<String>,
    pub gone: Vec<String>,
    /// Every id announced at some point and absent now, however many listings ago it left. An id
    /// the provider never listed is not here: some answer for models they do not announce.
    pub lost: BTreeSet<String>,
    pub fetched_at_ms: i64,
}

fn decode_snapshot(value: &str) -> serde_json::Result<DiscoverySnapshot> {
    let mut value: Value = serde_json::from_str(value)?;
    // A row written before `lost` existed only knows what left between its last two listings.
    let lost = match value["lost"].take() {
        Value::Null => value["gone"].clone(),
        lost => lost,
    };
    Ok(DiscoverySnapshot {
        lost: serde_json::from_value(lost)?,
        ids: serde_json::from_value(value["ids"].take())?,
        new: serde_json::from_value(value["new"].take())?,
        gone: serde_json::from_value(value["gone"].take())?,
        fetched_at_ms: serde_json::from_value(value["fetched_at_ms"].take())?,
    })
}

/// The stored documents and the revision they were written at.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StoredAdmin {
    pub revision: u64,
    /// Absent until the document has been written once (imported or edited).
    pub catalogue: Option<Value>,
    pub assignments: Option<Value>,
}

impl Store {
    pub(crate) async fn save_discovery(
        &self,
        provider: String,
        ids: BTreeSet<String>,
        fetched_at_ms: i64,
    ) -> Result<DiscoverySnapshot, StoreError> {
        self.write(move |tx| {
            let previous: Option<String> = tx
                .query_row(
                    "SELECT snapshot FROM admin_discovery WHERE provider=?1",
                    [&provider],
                    |row| row.get(0),
                )
                .optional()?;
            // An undecodable previous row compares as "nothing seen before": the refresh then
            // replaces it, where failing here would keep the connection from ever recovering.
            let old = previous
                .and_then(|text| {
                    decode_snapshot(&text)
                        .inspect_err(|error| {
                            tracing::warn!(%provider, %error, "ignoring an undecodable discovery snapshot");
                        })
                        .ok()
                })
                .map(|snapshot| (snapshot.ids, snapshot.lost));
            let (old, lost) = old.unwrap_or_default();
            let snapshot = DiscoverySnapshot {
                new: ids.difference(&old).cloned().collect(),
                gone: old.difference(&ids).cloned().collect(),
                lost: lost.union(&old).filter(|id| !ids.contains(*id)).cloned().collect(),
                ids,
                fetched_at_ms,
            };
            let encoded = serde_json::json!({"ids": snapshot.ids, "new": snapshot.new,
                "gone": snapshot.gone, "lost": snapshot.lost, "fetched_at_ms": snapshot.fetched_at_ms})
            .to_string();
            tx.execute(
                "INSERT INTO admin_discovery(provider,snapshot) VALUES(?1,?2)
                 ON CONFLICT(provider) DO UPDATE SET snapshot=excluded.snapshot",
                params![provider, encoded],
            )?;
            Ok(snapshot)
        })
        .await
    }

    pub(crate) fn discovery_snapshots(
        &self,
    ) -> Result<BTreeMap<String, DiscoverySnapshot>, StoreError> {
        self.read(|tx| {
            let mut statement = tx.prepare("SELECT provider,snapshot FROM admin_discovery")?;
            let rows = statement
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            // One bad row only costs its own connection its "gone models" view: failing the read
            // would take the whole administration state down with a 500.
            Ok(rows
                .into_iter()
                .filter_map(|(provider, text)| {
                    decode_snapshot(&text)
                        .inspect_err(|error| {
                            tracing::warn!(%provider, %error, "skipping an undecodable discovery snapshot");
                        })
                        .ok()
                        .map(|snapshot| (provider, snapshot))
                })
                .collect())
        })
    }
    /// Read the administration rows. Never writes, so a home without them reads as empty.
    pub(crate) fn read_admin(&self) -> Result<StoredAdmin, StoreError> {
        self.read(|tx| {
            let revision: i64 = tx.query_row(
                "SELECT revision FROM settings_revision WHERE singleton=1",
                [],
                |r| r.get(0),
            )?;
            let mut statement = tx.prepare("SELECT key,value FROM setting")?;
            let rows = statement
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut catalogue = None;
            let mut assignments = None;
            for (key, value) in rows {
                let slot = match key.as_str() {
                    assistant_core::admin::CATALOGUE_KEY => &mut catalogue,
                    assistant_core::admin::ASSIGNMENTS_KEY => &mut assignments,
                    _ => continue,
                };
                let parsed: Value = serde_json::from_str(&value).map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(
                        1,
                        rusqlite::types::Type::Text,
                        Box::new(e),
                    )
                })?;
                *slot = Some(parsed);
            }
            Ok(StoredAdmin {
                revision: u64::try_from(revision).map_err(|_| rusqlite::Error::InvalidQuery)?,
                catalogue,
                assignments,
            })
        })
    }

    /// Write both documents at `expected`, audited, in one revision. `seed` refuses when the
    /// catalogue document already exists, which is what makes the first import run at most once;
    /// settings of another section (prices) never get in its way.
    pub(crate) async fn write_admin(
        &self,
        expected: u64,
        documents: BTreeMap<&'static str, Value>,
        actor: String,
        now: i64,
        seed: bool,
    ) -> Result<WriteResult, StoreError> {
        if documents.is_empty() || actor.is_empty() {
            return Ok(WriteResult::Invalid);
        }
        self.write(move |tx| {
            let current: i64 = tx.query_row(
                "SELECT revision FROM settings_revision WHERE singleton=1",
                [],
                |r| r.get(0),
            )?;
            if u64::try_from(current).ok() != Some(expected) {
                return Ok(WriteResult::Stale);
            }
            if seed
                && tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM setting WHERE key=?1)",
                    [assistant_core::admin::CATALOGUE_KEY],
                    |r| r.get::<_, bool>(0),
                )?
            {
                return Ok(WriteResult::Stale);
            }
            let revision = current.checked_add(1).ok_or(rusqlite::Error::InvalidQuery)?;
            for (key, value) in &documents {
                let old: Option<String> = tx
                    .query_row("SELECT value FROM setting WHERE key=?1", [key], |r| r.get(0))
                    .optional()?;
                let new = value.to_string();
                tx.execute(
                    "INSERT INTO setting(key,value,revision) VALUES(?1,?2,?3)
                     ON CONFLICT(key) DO UPDATE SET value=excluded.value,revision=excluded.revision",
                    params![key, new, revision],
                )?;
                tx.execute(
                    "INSERT INTO settings_audit(revision,key,changed_at,actor,old_value,new_value)
                     VALUES(?1,?2,?3,?4,?5,?6)",
                    params![revision, key, now, actor, old, new],
                )?;
            }
            tx.execute(
                "UPDATE settings_revision SET revision=?1 WHERE singleton=1",
                [revision],
            )?;
            tx.execute(
                "INSERT INTO change_log(entity_type,revision,projection) VALUES('settings',?1,?2)",
                params![
                    revision,
                    serde_json::json!({ "keys": documents.keys().collect::<Vec<_>>() }).to_string()
                ],
            )?;
            Ok(WriteResult::Applied(
                u64::try_from(revision).map_err(|_| rusqlite::Error::InvalidQuery)?,
            ))
        })
        .await
    }

    /// The last administrative write, from the audit trail: who, when, and which documents.
    pub(crate) fn last_admin_change(&self) -> Result<Option<AdminChange>, StoreError> {
        self.read(|tx| {
            tx.query_row(
                "SELECT revision,changed_at,actor FROM settings_audit
                 WHERE key=?1 ORDER BY revision DESC LIMIT 1",
                [assistant_core::admin::CATALOGUE_KEY],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()
            .map(|row| {
                row.and_then(|(revision, at, actor)| {
                    Some(AdminChange {
                        revision: u64::try_from(revision).ok()?,
                        at_ms: at,
                        actor,
                    })
                })
            })
        })
    }
}

/// One recorded administrative write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdminChange {
    pub revision: u64,
    pub at_ms: i64,
    pub actor: String,
}
