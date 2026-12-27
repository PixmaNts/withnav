//! Extensions as the engine keeps them: immutable numbered versions, the proposal of each, and
//! which one is in service. A version's definition names its files by their digests, so one hash
//! covers every byte the owner approves. Their data is not here: it is one file per extension,
//! the host's ([`crate::ports::extensions`]).
#![allow(clippy::disallowed_macros)]

use std::sync::Arc;

use assistant_api::extension::{Evidence, ExtensionVersion};
use assistant_api::web::ProposalItem;
use assistant_core::canonical;
use assistant_core::display;
use assistant_core::extension::{Files, Tools};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::definitions::intact;
use super::{Store, StoreError, proposals};
use crate::cards::now_ms;
use crate::extensions::{
    APPROVE_ERASE, ActiveExtension, KIND, KnownExtension, NewExtension, PROPOSAL, ProposedExtension,
};
use crate::ports::clock::Clock;
use crate::ports::extensions::Approval;

fn abort(reason: &'static str) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(reason.into())
}

fn sha256(text: &str) -> String {
    hex::encode(Sha256::digest(text.as_bytes()))
}

/// The version in service: `None` for an extension never approved, or removed.
fn active_version(tx: &Transaction<'_>, id: &str) -> rusqlite::Result<Option<i64>> {
    tx.query_row(
        "SELECT active_version FROM extension WHERE id=?1 AND state<>'removed'",
        [id],
        |row| row.get(0),
    )
    .optional()
}

fn definition(proposed: &NewExtension) -> Value {
    let mut value = json!({
        "lang": 1, "kind": KIND, "id": proposed.id, "title": proposed.title,
    });
    match &proposed.files {
        None => value["removed"] = json!(true),
        Some(files) => {
            let digests: serde_json::Map<String, Value> = files
                .iter()
                .map(|(name, text)| (name.clone(), json!(sha256(text))))
                .collect();
            value["files"] = json!(digests);
        }
    }
    if !proposed.tools.is_empty() {
        value["tools"] = json!(proposed.tools);
    }
    if let Some(trial) = &proposed.trial {
        value["trial"] = json!(trial);
    }
    if let Some(aside) = &proposed.aside {
        value["aside"] = json!(aside);
    }
    value
}

/// The tools `definition` was approved with: its own hash covers them.
fn tools(definition: &Value) -> Tools {
    serde_json::from_value(definition["tools"].clone()).unwrap_or_default()
}

/// The files `definition` names, each still the bytes its digest was made of.
fn files(tx: &Transaction<'_>, definition: &Value) -> rusqlite::Result<Option<Files>> {
    let Some(names) = definition["files"].as_object() else {
        return Ok(None);
    };
    let mut out = Files::new();
    for (name, digest) in names {
        let digest = digest.as_str().unwrap_or_default();
        let text: Option<String> = tx
            .query_row(
                "SELECT text FROM extension_file WHERE sha256=?1",
                [digest],
                |row| row.get(0),
            )
            .optional()?;
        match text.filter(|text| sha256(text) == digest) {
            Some(text) => out.insert(name.clone(), text),
            None => return Ok(None),
        };
    }
    Ok(Some(out))
}

/// Version `version` of `id`: its definition, when its bytes are intact, and its hash.
fn stored(
    tx: &Transaction<'_>,
    id: &str,
    version: i64,
) -> rusqlite::Result<Option<(Value, String)>> {
    let row: Option<(String, String)> = tx
        .query_row(
            "SELECT definition, content_hash FROM definition_version
             WHERE target_kind=?1 AND target_id=?2 AND version=?3",
            params![KIND, id, version],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    Ok(row.and_then(|(text, hash)| Some((intact(&text, &hash)?, hash))))
}

/// What the proposal of a version holds, beside what its definition says.
#[derive(Deserialize, Serialize)]
struct Offer {
    version: i64,
    /// The version in service when it was proposed.
    base: Option<i64>,
    sentence: String,
    evidence: Evidence,
    options: Vec<String>,
    /// When it was proposed, in Unix milliseconds.
    at: i64,
}

fn propose(
    tx: &Transaction<'_>,
    proposed: &NewExtension,
    proposal: &str,
    now_ms: i64,
) -> rusqlite::Result<i64> {
    let id = proposed.id.as_str();
    let base = active_version(tx, id)?;
    let value = definition(proposed);
    let encoded = canonical::encode(&value).map_err(|_| abort("an extension is plain JSON"))?;
    let hash = hex::encode(encoded.sha256);
    let text = String::from_utf8(encoded.bytes).map_err(|_| abort("canonical JSON is UTF-8"))?;
    let version: i64 = tx.query_row(
        "SELECT COALESCE(MAX(version),0)+1 FROM definition_version WHERE target_kind=?1 AND target_id=?2",
        params![KIND, id],
        |row| row.get(0),
    )?;
    for text in proposed.files.iter().flat_map(Files::values) {
        tx.execute(
            "INSERT INTO extension_file VALUES (?1,?2) ON CONFLICT DO NOTHING",
            params![sha256(text), text],
        )?;
    }
    tx.execute(
        "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition)
         VALUES (?1,?2,?3,?4,?5)",
        params![KIND, id, version, hash, text],
    )?;
    let title = display::visible(&proposed.title);
    let summary = match (&proposed.files, base) {
        (None, _) => format!("Retirer l’extension « {title} »"),
        (_, None) => format!("Nouvelle extension « {title} »"),
        (_, Some(base)) => {
            format!("Extension « {title} », version {version} à la place de la {base}")
        }
    };
    let offer = Offer {
        version,
        base,
        sentence: proposed.sentence.clone(),
        evidence: proposed.evidence.clone(),
        options: proposed.options.clone(),
        at: now_ms,
    };
    proposals::put(
        tx,
        &ProposalItem {
            id: proposal.to_owned(),
            kind: PROPOSAL.to_owned(),
            target: Some(id.to_owned()),
            state: "open".to_owned(),
            summary,
            persona: Some("coordinator".to_owned()),
            conversation: proposed.conversation.clone(),
            content: serde_json::to_string(&offer)
                .map_err(|_| abort("a proposal is plain JSON"))?,
        },
        None,
    )?;
    Ok(version)
}

/// The app's proposal `proposal`, with what the version it offers holds.
struct Offered {
    open: bool,
    definition: Value,
    proposed: ProposedExtension,
}

fn offered(tx: &Transaction<'_>, proposal: &str) -> rusqlite::Result<Option<Offered>> {
    let row: Option<(String, bool, String)> = tx
        .query_row(
            "SELECT target, state='open', content FROM proposal WHERE id=?1 AND kind=?2",
            params![proposal, PROPOSAL],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((id, open, content)) = row else {
        return Ok(None);
    };
    let Ok(offer) = serde_json::from_str::<Offer>(&content) else {
        return Ok(None);
    };
    let Some((definition, hash)) = stored(tx, &id, offer.version)? else {
        return Ok(None);
    };
    let new = files(tx, &definition)?;
    if new.is_none() && definition["removed"] != true {
        return Ok(None);
    }
    let (old, old_tools) = match offer.base {
        Some(base) => match stored(tx, &id, base)? {
            Some((definition, _)) => (files(tx, &definition)?, tools(&definition)),
            None => (None, Tools::new()),
        },
        None => (None, Tools::new()),
    };
    Ok(Some(Offered {
        open,
        proposed: ProposedExtension {
            id,
            title: definition["title"].as_str().unwrap_or_default().to_owned(),
            version: offer.version,
            base: offer.base,
            hash,
            options: offer.options,
            sentence: offer.sentence,
            evidence: offer.evidence,
            files: new,
            aside: definition["aside"].as_str().map(str::to_owned),
            tools: tools(&definition),
            old,
            old_tools,
        },
        definition,
    }))
}

/// Puts the version of the open proposal `proposal` in service, or takes the extension away, and
/// settles it. `false` when it no longer waits or another version is in service by now.
fn accept(
    tx: &Transaction<'_>,
    proposal: &str,
    choice: &str,
    now_ms: i64,
) -> rusqlite::Result<bool> {
    let Some(Offered {
        open: true,
        proposed,
        ..
    }) = offered(tx, proposal)?
    else {
        return Ok(false);
    };
    if active_version(tx, &proposed.id)? != proposed.base {
        return Ok(false);
    }
    tx.execute(
        "UPDATE definition_version SET approved_at=?4
         WHERE target_kind=?1 AND target_id=?2 AND version=?3",
        params![KIND, proposed.id, proposed.version, now_ms],
    )?;
    let state = if proposed.files.is_none() {
        "removed"
    } else {
        "enabled"
    };
    // Approved now with its tests just passed: the next build of Bosco runs them again.
    tx.execute(
        "INSERT INTO extension(id,state,active_version,erase) VALUES (?1,?2,?3,?4)
         ON CONFLICT(id) DO UPDATE SET state=excluded.state, active_version=excluded.active_version,
           erase=excluded.erase, reason=NULL, checked_with=NULL",
        params![
            proposed.id,
            state,
            proposed.version,
            choice == APPROVE_ERASE
        ],
    )?;
    // A removal declares nothing; the host's manifest rules read the approved files, as it will.
    let manifest = proposed
        .files
        .as_ref()
        .and_then(|files| assistant_core::extension::read(&proposed.id, files).ok());
    super::missions::follow_meetings(tx, &proposed.id, manifest.as_ref(), now_ms)?;
    // Another program, or none: what he let it send, or was asked, was said of the one before.
    super::extension_actions::forget_consents(tx, Some(&proposed.id))?;
    proposals::settle(tx, proposal, "accepted")?;
    Ok(true)
}

impl Store {
    pub(crate) async fn propose_extension(
        &self,
        proposed: NewExtension,
        proposal: String,
        clock: Arc<dyn Clock>,
    ) -> Result<(String, i64), StoreError> {
        self.write(move |tx| {
            let now_ms =
                now_ms(clock.as_ref()).ok_or_else(|| abort("the clock is out of range"))?;
            let version = propose(tx, &proposed, &proposal, now_ms)?;
            Ok((proposal, version))
        })
        .await
    }

    pub(crate) fn proposed_extension(
        &self,
        proposal: String,
    ) -> Result<Option<ProposedExtension>, StoreError> {
        self.read(|tx| Ok(offered(tx, &proposal)?.map(|offer| offer.proposed)))
    }

    /// What answering `proposal` with `choice` would activate: `None` unless it is an open app's
    /// proposal on the version in service and `choice` is one of its answers.
    pub(crate) fn extension_approval(
        &self,
        proposal: String,
        choice: String,
    ) -> Result<Option<Approval>, StoreError> {
        self.read(|tx| {
            let Some(Offered {
                open: true,
                proposed,
                definition,
            }) = offered(tx, &proposal)?
            else {
                return Ok(None);
            };
            if !proposed.options.contains(&choice)
                || active_version(tx, &proposed.id)? != proposed.base
            {
                return Ok(None);
            }
            Ok(Some(Approval {
                id: proposed.id,
                version: proposed.version,
                base: proposed.base,
                files: proposed.files,
                option: choice,
                trial: definition["trial"].as_str().map(str::to_owned),
                aside: proposed.aside,
                compared: None,
            }))
        })
    }

    pub(crate) async fn accept_extension(
        &self,
        proposal: String,
        choice: String,
        clock: Arc<dyn Clock>,
    ) -> Result<bool, StoreError> {
        self.write(move |tx| {
            let now_ms =
                now_ms(clock.as_ref()).ok_or_else(|| abort("the clock is out of range"))?;
            accept(tx, &proposal, &choice, now_ms)
        })
        .await
    }

    pub(crate) fn removed_extensions(&self) -> Result<Vec<(String, bool)>, StoreError> {
        self.read(|tx| {
            tx.prepare("SELECT id, erase FROM extension WHERE state='removed'")?
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect()
        })
    }

    /// The extensions in service or suspended, and those only proposed, ordered by title.
    pub(crate) fn known_extensions(&self) -> Result<Vec<KnownExtension>, StoreError> {
        self.read(|tx| {
            let rows = tx
                .prepare(
                    "WITH pending(id, proposal, version) AS (
                       SELECT target, id, json_extract(content,'$.version') FROM proposal
                       WHERE state='open' AND kind=?2),
                     live(id, state, version, reason, checked) AS (
                       SELECT id, state, active_version, reason, checked_with FROM extension
                       WHERE state<>'removed'),
                     ids(id) AS (SELECT id FROM pending UNION SELECT id FROM live)
                     SELECT ids.id, json_extract(v.definition,'$.title'), live.state, live.version,
                            live.reason, pending.proposal, live.checked
                     FROM ids LEFT JOIN live ON live.id=ids.id LEFT JOIN pending ON pending.id=ids.id
                     JOIN definition_version v ON v.target_kind=?1 AND v.target_id=ids.id
                       AND v.version=COALESCE(live.version, pending.version)
                     ORDER BY 2 COLLATE NOCASE, 1",
                )?
                .query_map(params![KIND, PROPOSAL], |row| {
                    Ok(KnownExtension {
                        id: row.get(0)?,
                        title: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                        suspended: row.get::<_, Option<String>>(2)?.as_deref() == Some("suspended"),
                        version: row.get(3)?,
                        reason: row.get(4)?,
                        proposal: row.get(5)?,
                        checked_with: row.get(6)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
    }

    /// The version of `id` in service with its files; `None` when there is none, `files` empty
    /// when what is stored is no longer what the owner approved.
    pub(crate) fn active_extension(
        &self,
        id: String,
    ) -> Result<Option<ActiveExtension>, StoreError> {
        self.read(|tx| {
            let Some(version) = active_version(tx, &id)? else {
                return Ok(None);
            };
            self::version(tx, id.clone(), version)
        })
    }

    /// The definition of the workflow `id` at its active version.
    /// The definition in service of every workflow.
    pub(crate) fn active_workflows(&self) -> Result<Vec<Value>, StoreError> {
        self.read(|tx| {
            tx.prepare(
                "SELECT v.definition FROM workflow w
                 JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=w.id
                   AND v.version=w.active_version
                 ORDER BY w.id",
            )?
            .query_map([], |row| row.get::<_, String>(0))?
            .map(|text| Ok(serde_json::from_str(&text?).unwrap_or_default()))
            .collect()
        })
    }

    pub(crate) fn active_workflow(&self, id: String) -> Result<Option<Value>, StoreError> {
        self.read(|tx| {
            let text: Option<String> = tx
                .query_row(
                    "SELECT v.definition FROM workflow w
                     JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=w.id
                       AND v.version=w.active_version
                     WHERE w.id=?1",
                    [&id],
                    |row| row.get(0),
                )
                .optional()?;
            Ok(text.and_then(|text| serde_json::from_str(&text).ok()))
        })
    }

    /// The steps of workflows in service that call the extension `id`: each workflow with the
    /// `tool` object of its step.
    pub(crate) fn extension_callers(&self, id: String) -> Result<Vec<(String, Value)>, StoreError> {
        let server = format!("{}{id}", assistant_core::extension::WORKFLOW_SERVER);
        self.read(|tx| {
            let rows = tx
                .prepare(
                    "SELECT w.id, v.definition FROM workflow w
                     JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=w.id
                       AND v.version=w.active_version
                     WHERE w.state<>'disabled' ORDER BY w.id",
                )?
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut calls = Vec::new();
            for (workflow, text) in rows {
                let Ok(definition) = serde_json::from_str::<Value>(&text) else {
                    continue;
                };
                for step in assistant_core::definitions::blocks::all(&definition["steps"]) {
                    if step["tool"]["server"] == server.as_str() {
                        calls.push((workflow.clone(), step["tool"].clone()));
                    }
                }
            }
            Ok(calls)
        })
    }

    /// Version `version` of `id`, in service or not.
    pub(crate) fn extension_version(
        &self,
        id: String,
        version: i64,
    ) -> Result<Option<ActiveExtension>, StoreError> {
        self.read(|tx| self::version(tx, id.clone(), version))
    }

    /// The versions of `id` the owner was shown, newest first.
    pub(crate) fn extension_versions(
        &self,
        id: String,
    ) -> Result<Vec<ExtensionVersion>, StoreError> {
        self.read(|tx| {
            let active = active_version(tx, &id)?;
            let rows = tx
                .prepare(
                    "SELECT v.version, v.content_hash, json_extract(p.content,'$.sentence'), p.state,
                            strftime('%Y-%m-%dT%H:%M:%SZ',
                              COALESCE(v.approved_at, json_extract(p.content,'$.at'))/1000, 'unixepoch')
                     FROM definition_version v
                     JOIN proposal p ON p.kind=?3 AND p.target=v.target_id
                       AND json_extract(p.content,'$.version')=v.version
                     WHERE v.target_kind=?1 AND v.target_id=?2 ORDER BY v.version DESC",
                )?
                .query_map(params![KIND, id, PROPOSAL], |row| {
                    let version: i64 = row.get(0)?;
                    Ok(ExtensionVersion {
                        version: u64::try_from(version).unwrap_or_default(),
                        hash: row.get(1)?,
                        sentence: row.get(2)?,
                        state: row.get(3)?,
                        at: row.get(4)?,
                        active: active == Some(version),
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
    }

    /// Take version `version` of `id` out of service, saying why; back in service without a
    /// reason. `false` when another version is active by now.
    pub(crate) async fn mark_extension(
        &self,
        id: String,
        version: i64,
        reason: Option<String>,
        checked_with: Option<String>,
    ) -> Result<bool, StoreError> {
        self.write(move |tx| {
            let state = if reason.is_some() {
                "suspended"
            } else {
                "enabled"
            };
            let changed = tx.execute(
                "UPDATE extension SET state=?3, reason=?4, checked_with=COALESCE(?5, checked_with)
                 WHERE id=?1 AND active_version=?2 AND state<>'removed'",
                params![id, version, state, reason, checked_with],
            )?;
            Ok(changed == 1)
        })
        .await
    }
}

fn version(
    tx: &Transaction<'_>,
    id: String,
    version: i64,
) -> rusqlite::Result<Option<ActiveExtension>> {
    let known: bool = tx
        .prepare(
            "SELECT 1 FROM definition_version WHERE target_kind=?1 AND target_id=?2 AND version=?3",
        )?
        .exists(params![KIND, id, version])?;
    if !known {
        return Ok(None);
    }
    let read = stored(tx, &id, version)?;
    let (files, hash, tools) = match &read {
        Some((definition, hash)) => (
            files(tx, definition)?.unwrap_or_default(),
            hash.clone(),
            tools(definition),
        ),
        None => (Files::new(), String::new(), Tools::new()),
    };
    Ok(Some(ActiveExtension {
        id,
        version,
        hash,
        files,
        tools,
    }))
}
