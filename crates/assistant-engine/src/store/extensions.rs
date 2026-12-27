//! Extensions as the engine keeps them: immutable numbered versions, the card that proposes each,
//! and which one is in service. A version's definition names its files by their digests, so one
//! hash, the card's, covers every byte the owner approves. Their data is not here: it is one file
//! per extension, the host's ([`crate::ports::extensions`]).
#![allow(clippy::disallowed_macros)]

use assistant_api::web::Diagnostic;
use std::sync::Arc;

use assistant_api::extension::{Evidence, ExtensionVersion};
use assistant_core::canonical;
use assistant_core::extension::{Files, Tools};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::cards::Answered;
use super::cards::{claim_application, create, record};
use super::definitions::intact;
use super::views::{CardRecord, card_record};
use super::{Store, StoreError};
use crate::cards::{Answering, CreateOutcome, NewCard, Subject, deadline_ms};
use crate::extensions::{ActiveExtension, KIND, KnownExtension, NewExtension, ProposedExtension};
use crate::ports::clock::Clock;
use crate::ports::extensions::Approval;

/// How long the owner has to answer. A page he asked for in the evening is read the next days:
/// the day a workflow's card lasts would have thrown the work away.
const DEADLINE_MS: i64 = 7 * 24 * 60 * 60 * 1000;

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

/// The ids a new card takes if anything is recorded.
pub(crate) struct ProposalIds {
    pub(crate) change_id: String,
    pub(crate) card_id: String,
}

/// The card made of a proposed version with its number, or why none was.
pub(crate) type Carded = Result<(Box<CardRecord>, i64), Vec<Diagnostic>>;

fn propose(
    tx: &Transaction<'_>,
    proposed: &NewExtension,
    ids: &ProposalIds,
    clock: &dyn Clock,
) -> rusqlite::Result<Carded> {
    let (created_ms, _) = deadline_ms(clock.now()).map_err(abort)?;
    let id = proposed.id.as_str();
    let base = active_version(tx, id)?;
    if proposed
        .prepared_on
        .is_some_and(|version| base != Some(version))
    {
        return Ok(Err(vec![Diagnostic {
            code: "stale_base".into(),
            path: "/id".into(),
            step_id: None,
            message: "La version en service a changé pendant la préparation de la carte : aucune carte n’a été faite. Redemandez-la.".into(),
        }]));
    }
    let base_hash = match base {
        Some(version) => stored(tx, id, version)?.map(|(_, hash)| hash),
        None => None,
    };
    let value = definition(proposed);
    let encoded = canonical::encode(&value).map_err(|_| abort("an extension is plain JSON"))?;
    let hash = hex::encode(encoded.sha256);
    let text = String::from_utf8(encoded.bytes).map_err(|_| abort("canonical JSON is UTF-8"))?;
    tx.execute(
        "UPDATE card SET state='expired' WHERE state='pending' AND expires_at<=?1
           AND change_id IN (SELECT id FROM definition_change WHERE target_kind=?2 AND target_id=?3)",
        params![created_ms, KIND, id],
    )?;
    let replaced: Option<String> = tx
        .query_row(
            "SELECT c.id FROM card c JOIN definition_change d ON d.id=c.change_id
             WHERE c.state='pending' AND d.target_kind=?1 AND d.target_id=?2",
            params![KIND, id],
            |row| row.get(0),
        )
        .optional()?;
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
    tx.execute(
        "INSERT INTO definition_change(id,target_kind,target_id,base_version,proposed_version,proposed_hash)
         VALUES (?1,?2,?3,?4,?5,?6)",
        params![ids.change_id, KIND, id, base, version, hash],
    )?;
    let evidence = serde_json::to_string(&proposed.evidence)
        .map_err(|_| abort("what a card shows is plain JSON"))?;
    tx.execute(
        "INSERT INTO extension_proposal(id,version,sentence,evidence,conversation) VALUES (?1,?2,?3,?4,?5)",
        params![id, version, proposed.sentence, evidence, proposed.conversation],
    )?;
    let card = NewCard {
        id: ids.card_id.clone(),
        request_id: format!("{KIND}:{id}:{version}"),
        subject: Subject::Change {
            change_id: ids.change_id.clone(),
        },
        // Everything the owner reads before he answers is under the card's digest.
        request: json!({
            "target": {"kind": KIND, "id": id},
            "base_hash": base_hash,
            "proposed_hash": hash,
            "sentence": proposed.sentence,
            "evidence": sha256(&evidence),
        }),
        options: proposed.options.clone(),
    };
    match create(
        tx,
        &card,
        replaced.as_deref(),
        created_ms,
        created_ms + DEADLINE_MS,
    )? {
        CreateOutcome::Created { .. } => Ok(Ok((
            Box::new(
                card_record(tx, &ids.card_id)?
                    .ok_or_else(|| abort("a created card could not be read back"))?,
            ),
            version,
        ))),
        _ => Err(abort("the extension's card could not be created")),
    }
}

/// What a card of an extension proposes, when the card and everything it covers are intact.
struct Change {
    id: String,
    version: i64,
    base: Option<i64>,
    definition: Value,
    proposal: ProposedExtension,
}

fn change(tx: &Transaction<'_>, card_id: &str) -> rusqlite::Result<Option<Change>> {
    // Id, version, base version, hash, request, sentence and evidence.
    type Row = (String, i64, Option<i64>, String, String, String, String);
    let row: Option<Row> = tx
        .query_row(
            "SELECT d.target_id, d.proposed_version, d.base_version, d.proposed_hash,
                    c.request, p.sentence, p.evidence
             FROM card c JOIN definition_change d ON d.id=c.change_id
             JOIN extension_proposal p ON p.id=d.target_id AND p.version=d.proposed_version
             WHERE c.id=?1 AND d.target_kind=?2",
            params![card_id, KIND],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            },
        )
        .optional()?;
    let Some((id, version, base, proposed_hash, request, sentence, evidence)) = row else {
        return Ok(None);
    };
    let request: Value = serde_json::from_str(&request).unwrap_or_default();
    let Some((definition, hash)) = stored(tx, &id, version)? else {
        return Ok(None);
    };
    let shown = hash == proposed_hash
        && request["proposed_hash"] == hash.as_str()
        && request["sentence"] == sentence.as_str()
        && request["evidence"] == sha256(&evidence).as_str();
    let Ok(evidence) = serde_json::from_str::<Evidence>(&evidence) else {
        return Ok(None);
    };
    if !shown {
        return Ok(None);
    }
    let removal = definition["removed"] == true;
    let new = files(tx, &definition)?;
    if new.is_none() && !removal {
        return Ok(None);
    }
    let (old, old_tools) = match base {
        Some(base) => match stored(tx, &id, base)? {
            Some((definition, _)) => (files(tx, &definition)?, tools(&definition)),
            None => (None, Tools::new()),
        },
        None => (None, Tools::new()),
    };
    Ok(Some(Change {
        proposal: ProposedExtension {
            card_id: card_id.to_owned(),
            id: id.clone(),
            title: definition["title"].as_str().unwrap_or_default().to_owned(),
            version,
            base,
            sentence,
            evidence,
            files: new,
            aside: definition["aside"].as_str().map(str::to_owned),
            tools: tools(&definition),
            old,
            old_tools,
        },
        id,
        version,
        base,
        definition,
    }))
}

/// The approval of a pending extension card, in the transaction that records it. The caller
/// checked that the card is pending, that its binding is the one shown and that the option is one
/// of its own.
pub(super) fn approve(
    tx: &Transaction<'_>,
    answering: &Answering,
    now_ms: i64,
) -> rusqlite::Result<Option<Answered>> {
    let Some(change) = change(tx, &answering.card_id)? else {
        return Ok(None);
    };
    if active_version(tx, &change.id)? != change.base {
        return Ok(Some(Answered::StaleBase));
    }
    let outcome = record(tx, answering, now_ms)?;
    if !claim_application(tx, &answering.card_id, now_ms)? {
        return Err(abort("an approved extension card was already applied"));
    }
    let state = if change.definition["removed"] == true {
        "removed"
    } else {
        "enabled"
    };
    // Approved now with its tests just passed: the next build of Bosco runs them again.
    tx.execute(
        "INSERT INTO extension(id,state,active_version) VALUES (?1,?2,?3)
         ON CONFLICT(id) DO UPDATE SET state=excluded.state, active_version=excluded.active_version,
           reason=NULL, checked_with=NULL",
        params![change.id, state, change.version],
    )?;
    // A removal declares nothing; the host's manifest rules read the approved files, as it will.
    let manifest = change
        .proposal
        .files
        .as_ref()
        .and_then(|files| assistant_core::extension::read(&change.id, files).ok());
    super::missions::follow_meetings(tx, &change.id, manifest.as_ref(), now_ms)?;
    // Another program, or none: what he let it send, or was asked, was said of the one before.
    super::extension_actions::forget_consents(tx, Some(&change.id))?;
    Ok(Some(Answered::Card(outcome)))
}

impl Store {
    pub(crate) async fn propose_extension(
        &self,
        proposed: NewExtension,
        ids: ProposalIds,
        clock: Arc<dyn Clock>,
    ) -> Result<Carded, StoreError> {
        self.write(move |tx| propose(tx, &proposed, &ids, clock.as_ref()))
            .await
    }

    /// The extension card `card_id`, whatever its state; `None` for another card, or when what it
    /// shows no longer matches its digests.
    pub(crate) fn proposed_extension(
        &self,
        card_id: String,
    ) -> Result<Option<ProposedExtension>, StoreError> {
        self.read(|tx| Ok(change(tx, &card_id)?.map(|change| change.proposal)))
    }

    /// What answering `card_id` with `option` would activate: `None` unless it is a pending card
    /// of an extension, bound as shown, on the version in service, and `option` is an approval.
    pub(crate) fn extension_approval(
        &self,
        card_id: String,
        binding: String,
        option: String,
    ) -> Result<Option<Approval>, StoreError> {
        self.read(|tx| {
            let pending: bool = tx
                .prepare(
                    "SELECT 1 FROM card WHERE id=?1 AND binding=?2 AND state='pending'
                       AND EXISTS (SELECT 1 FROM json_each(options) WHERE value=?3)",
                )?
                .exists(params![card_id, binding, option])?;
            let Some(change) = pending.then(|| change(tx, &card_id)).transpose()?.flatten() else {
                return Ok(None);
            };
            if active_version(tx, &change.id)? != change.base {
                return Ok(None);
            }
            Ok(Some(Approval {
                id: change.id,
                version: change.version,
                base: change.base,
                files: change.proposal.files,
                option,
                trial: change.definition["trial"].as_str().map(str::to_owned),
                aside: change.proposal.aside.clone(),
                compared: change.proposal.evidence.data.and_then(|data| data.digest),
            }))
        })
    }

    /// The extensions in service or suspended, and those only proposed, ordered by title.
    pub(crate) fn known_extensions(&self, now_ms: i64) -> Result<Vec<KnownExtension>, StoreError> {
        self.read(|tx| {
            let rows = tx
                .prepare(
                    "WITH pending(id, card, version) AS (
                       SELECT d.target_id, c.id, d.proposed_version FROM card c
                       JOIN definition_change d ON d.id=c.change_id
                       WHERE c.state='pending' AND c.expires_at>?2 AND d.target_kind=?1),
                     live(id, state, version, reason, checked) AS (
                       SELECT id, state, active_version, reason, checked_with FROM extension
                       WHERE state<>'removed'),
                     ids(id) AS (SELECT id FROM pending UNION SELECT id FROM live)
                     SELECT ids.id, json_extract(v.definition,'$.title'), live.state, live.version,
                            live.reason, pending.card, live.checked
                     FROM ids LEFT JOIN live ON live.id=ids.id LEFT JOIN pending ON pending.id=ids.id
                     JOIN definition_version v ON v.target_kind=?1 AND v.target_id=ids.id
                       AND v.version=COALESCE(live.version, pending.version)
                     ORDER BY 2 COLLATE NOCASE, 1",
                )?
                .query_map(params![KIND, now_ms], |row| {
                    Ok(KnownExtension {
                        id: row.get(0)?,
                        title: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                        suspended: row.get::<_, Option<String>>(2)?.as_deref() == Some("suspended"),
                        version: row.get(3)?,
                        reason: row.get(4)?,
                        card_id: row.get(5)?,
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

    /// The version of `id` the owner last approved, its removal included: what the host compares its
    /// unfinished work with.
    pub(crate) fn approved_extension(&self, id: String) -> Result<Option<i64>, StoreError> {
        self.read(|tx| {
            tx.query_row(
                "SELECT active_version FROM extension WHERE id=?1",
                [&id],
                |row| row.get(0),
            )
            .optional()
        })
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
                    "SELECT v.version, v.content_hash, p.sentence, c.state,
                            strftime('%Y-%m-%dT%H:%M:%SZ', COALESCE(c.answered_at, c.created_at)/1000, 'unixepoch')
                     FROM definition_version v
                     JOIN extension_proposal p ON p.id=v.target_id AND p.version=v.version
                     JOIN definition_change d ON d.target_kind=v.target_kind AND d.target_id=v.target_id
                       AND d.proposed_version=v.version
                     JOIN card c ON c.change_id=d.id
                     WHERE v.target_kind=?1 AND v.target_id=?2 ORDER BY v.version DESC",
                )?
                .query_map(params![KIND, id], |row| {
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
