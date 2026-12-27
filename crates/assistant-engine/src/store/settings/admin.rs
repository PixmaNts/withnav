//! The administration document as the store keeps it: two `setting` rows, one revision, one audit
//! trail. Only the document's own keys are written here, so a settings write of another section
//! (prices) never collides with an administrative one.
#![allow(clippy::disallowed_macros)]

use super::{Store, StoreError};
use assistant_core::admin::{ASSIGNMENTS_KEY, Assignments, CATALOGUE_KEY, Catalogue, Checked};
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
    Ok(DiscoverySnapshot {
        lost: serde_json::from_value(value["lost"].take())?,
        ids: serde_json::from_value(value["ids"].take())?,
        new: serde_json::from_value(value["new"].take())?,
        gone: serde_json::from_value(value["gone"].take())?,
        fetched_at_ms: serde_json::from_value(value["fetched_at_ms"].take())?,
    })
}

/// The stored documents and the revision they were written at.
#[derive(Clone, Debug, Default)]
pub struct StoredAdmin {
    pub revision: u64,
    /// `None` before the first save; both documents are always written together.
    pub documents: Option<(Catalogue, Assignments)>,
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
            let catalogue = document(tx, CATALOGUE_KEY, Catalogue::check)?;
            let assignments = document(tx, ASSIGNMENTS_KEY, Assignments::check)?;
            Ok(StoredAdmin {
                revision: u64::try_from(revision).map_err(|_| rusqlite::Error::InvalidQuery)?,
                documents: catalogue.zip(assignments),
            })
        })
    }

    /// Write both documents at `expected`, audited, in one revision; `false`, and nothing
    /// written, when the revision moved.
    pub(crate) async fn write_admin(
        &self,
        expected: u64,
        catalogue: &Catalogue,
        assignments: &Assignments,
        now: i64,
    ) -> Result<bool, StoreError> {
        let documents = [
            (CATALOGUE_KEY, serde_json::json!(catalogue).to_string()),
            (ASSIGNMENTS_KEY, serde_json::json!(assignments).to_string()),
        ];
        self.write(move |tx| {
            let current: i64 = tx.query_row(
                "SELECT revision FROM settings_revision WHERE singleton=1",
                [],
                |r| r.get(0),
            )?;
            if u64::try_from(current).ok() != Some(expected) {
                return Ok(false);
            }
            let revision = current.checked_add(1).ok_or(rusqlite::Error::InvalidQuery)?;
            for (key, new) in &documents {
                let old: Option<String> = tx
                    .query_row("SELECT value FROM setting WHERE key=?1", [key], |r| r.get(0))
                    .optional()?;
                tx.execute(
                    "INSERT INTO setting(key,value,revision) VALUES(?1,?2,?3)
                     ON CONFLICT(key) DO UPDATE SET value=excluded.value,revision=excluded.revision",
                    params![key, new, revision],
                )?;
                tx.execute(
                    "INSERT INTO settings_audit(revision,key,changed_at,actor,old_value,new_value)
                     VALUES(?1,?2,?3,'owner',?4,?5)",
                    params![revision, key, now, old, new],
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
                    serde_json::json!({ "keys": documents.each_ref().map(|(key, _)| key) })
                        .to_string()
                ],
            )?;
            Ok(true)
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

fn document<T>(
    tx: &rusqlite::Transaction<'_>,
    key: &str,
    check: fn(Value) -> Checked<T>,
) -> rusqlite::Result<Option<T>> {
    let text = tx
        .query_row("SELECT value FROM setting WHERE key=?1", [key], |r| {
            r.get::<_, String>(0)
        })
        .optional()?;
    text.map(|text| {
        serde_json::from_str(&text)
            .ok()
            .and_then(|document| check(document).accepted())
            .ok_or(rusqlite::Error::InvalidColumnType(
                0,
                key.to_owned(),
                rusqlite::types::Type::Text,
            ))
    })
    .transpose()
}

/// One recorded administrative write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdminChange {
    pub revision: u64,
    pub at_ms: i64,
    pub actor: String,
}
