//! Read-only replay inputs for a pending workflow modification: the candidate definition and its
//! exact binding, with the recent retained events routed to that workflow that match the
//! candidate's subscriptions. One store read transaction takes the snapshot; nothing is written,
//! expired or dispatched.
#![allow(clippy::disallowed_macros)]

use std::collections::BTreeSet;

use rusqlite::{Transaction, params};
use serde_json::Value;

use super::definitions::Host;
use super::definitions::simulation::candidate;
use super::{Store, StoreError};

/// The most recent inputs one replay snapshot may load.
pub(crate) const MAX_REPLAY_INPUTS: u32 = 50;

/// One event input, exactly as it was admitted, with its event time preserved.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ReplayInput {
    pub(crate) admission_id: i64,
    pub(crate) admission_sequence: i64,
    pub(crate) source_id: String,
    pub(crate) event_id: String,
    pub(crate) kind: String,
    pub(crate) kind_version: i64,
    /// The sender's RFC 3339 event time, exactly as admitted.
    pub(crate) occurred: String,
    /// The stored extracted fields of the admitted event.
    pub(crate) payload: Value,
}

/// What a selected input cannot supply to a replay.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReplayInputUnavailable {
    /// Retention removed the event payload; its identity and content digest remain.
    MissingPayload,
    /// The stored event time is not an RFC 3339 instant a replay clock can use.
    InvalidEventTime,
    /// The stored event fields no longer match the retained content digest.
    ChangedContent,
}

/// The read-only snapshot a later private run replays sequentially, in ascending admission order.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ReplayInputSnapshot {
    pub(crate) workflow_id: String,
    pub(crate) base_version: i64,
    pub(crate) base_hash: String,
    pub(crate) proposed_version: i64,
    pub(crate) proposed_hash: String,
    /// The proposed (candidate) canonical definition.
    pub(crate) definition: Value,
    /// When the snapshot was read, Unix milliseconds.
    pub(crate) snapshot_ms: i64,
    /// At most [`MAX_REPLAY_INPUTS`] most recent matching inputs, ascending by admission sequence.
    pub(crate) inputs: Vec<ReplayInput>,
    /// More matching inputs were retained before the oldest input in `inputs`.
    pub(crate) truncated: bool,
}

/// The validated pending workflow modification a snapshot is bound to.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ReplayCandidate {
    pub(crate) workflow_id: String,
    pub(crate) base_version: i64,
    pub(crate) base_hash: String,
    pub(crate) proposed_version: i64,
    pub(crate) proposed_hash: String,
    pub(crate) definition: Value,
}

/// What requesting a replay snapshot found.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ReplaySnapshotOutcome {
    Ready(Box<ReplayInputSnapshot>),
    MissingCard,
    NotChangeCard,
    NotWorkflowChange,
    NotModification,
    NotPending {
        state: String,
    },
    Expired,
    Changed,
    StaleBase,
    Invalidated,
    InputUnavailable {
        admission_id: i64,
        reason: ReplayInputUnavailable,
    },
}

impl Store {
    /// Read the replay input snapshot for pending workflow modification card `card_id`, naming
    /// binding `binding`, at most `limit` inputs. Every check and the input selection happen in
    /// one read transaction; an expired pending card is refused without being expired, and
    /// nothing is written.
    pub(crate) fn replay_input_snapshot(
        &self,
        card_id: String,
        binding: String,
        limit: u32,
        host: Host,
        now_ms: i64,
    ) -> Result<ReplaySnapshotOutcome, StoreError> {
        self.read(move |tx| {
            let candidate = match candidate(tx, &card_id, &binding, &host, now_ms)? {
                Ok(candidate) => candidate,
                Err(refusal) => return Ok(refusal),
            };
            let (inputs, truncated) = match recent_inputs(tx, &candidate, limit)? {
                Ok(loaded) => loaded,
                Err(refusal) => return Ok(refusal),
            };
            Ok(ReplaySnapshotOutcome::Ready(Box::new(
                ReplayInputSnapshot {
                    workflow_id: candidate.workflow_id,
                    base_version: candidate.base_version,
                    base_hash: candidate.base_hash,
                    proposed_version: candidate.proposed_version,
                    proposed_hash: candidate.proposed_hash,
                    definition: candidate.definition,
                    snapshot_ms: now_ms,
                    inputs,
                    truncated,
                },
            )))
        })
    }
}

/// One stored event row selected for replay, before its payload and digest are checked.
struct StoredInput {
    admission_id: i64,
    admission_sequence: i64,
    source_id: String,
    event_id: String,
    kind: String,
    kind_version: i64,
    occurred: String,
    payload: Option<String>,
    evidence: Option<String>,
    content_hash: String,
}

/// The candidate's subscriptions as `(kind, version)` pairs, deduplicated and ordered so the
/// query is deterministic.
fn candidate_subscriptions(definition: &Value) -> Vec<(String, i64)> {
    let mut subscriptions = BTreeSet::new();
    for entry in definition["subscribe"].as_array().into_iter().flatten() {
        let Some(event) = entry["event"].as_str() else {
            continue;
        };
        let Some((kind, version)) = event.rsplit_once('@') else {
            continue;
        };
        let Ok(version) = version.parse::<i64>() else {
            continue;
        };
        subscriptions.insert((kind.to_owned(), version));
    }
    subscriptions.into_iter().collect()
}

/// The most recent `limit` retained events routed to the candidate's workflow and matching one
/// of the candidate's subscriptions, in ascending admission order, and whether more matched.
fn recent_inputs(
    tx: &Transaction<'_>,
    candidate: &ReplayCandidate,
    limit: u32,
) -> rusqlite::Result<Result<(Vec<ReplayInput>, bool), ReplaySnapshotOutcome>> {
    let subscriptions = candidate_subscriptions(&candidate.definition);
    if subscriptions.is_empty() {
        return Ok(Ok((Vec::new(), false)));
    }
    let filter = subscriptions
        .iter()
        .map(|(kind, version)| serde_json::json!({"kind": kind, "version": version}))
        .collect::<Vec<_>>();
    let filter = serde_json::to_string(&filter)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
    let rows = tx
        .prepare(
            "SELECT e.admission_id, e.admission_sequence, e.source_id, e.event_id,
                    e.kind, e.kind_version, e.occurred, e.payload, e.evidence, e.content_hash
             FROM event e
             JOIN run r ON r.event_admission_id=e.admission_id AND r.workflow_id=?1
             WHERE EXISTS (
                 SELECT 1 FROM json_each(?2) AS candidate
                 WHERE json_extract(candidate.value,'$.kind')=e.kind
                   AND json_extract(candidate.value,'$.version')=e.kind_version
             )
             ORDER BY e.admission_sequence DESC, e.admission_id DESC
             LIMIT ?3",
        )?
        .query_map(
            params![candidate.workflow_id, filter, i64::from(limit) + 1],
            |row| {
                Ok(StoredInput {
                    admission_id: row.get(0)?,
                    admission_sequence: row.get(1)?,
                    source_id: row.get(2)?,
                    event_id: row.get(3)?,
                    kind: row.get(4)?,
                    kind_version: row.get(5)?,
                    occurred: row.get(6)?,
                    payload: row.get(7)?,
                    evidence: row.get(8)?,
                    content_hash: row.get(9)?,
                })
            },
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let truncated = rows.len() > limit as usize;
    let mut inputs = Vec::with_capacity(rows.len().min(limit as usize));
    for row in rows.into_iter().take(limit as usize).rev() {
        let admission_id = row.admission_id;
        match replay_input(row) {
            Ok(input) => inputs.push(input),
            Err(reason) => {
                return Ok(Err(ReplaySnapshotOutcome::InputUnavailable {
                    admission_id,
                    reason,
                }));
            }
        }
    }
    Ok(Ok((inputs, truncated)))
}

/// Check the stored event is replayable as admitted: a present payload, an RFC 3339 event time,
/// and fields that still hash to the retained content digest (the sender envelope, with the
/// evidence field present, null or absent).
fn replay_input(row: StoredInput) -> Result<ReplayInput, ReplayInputUnavailable> {
    let Some(payload_text) = row.payload.as_deref() else {
        return Err(ReplayInputUnavailable::MissingPayload);
    };
    if assistant_core::input::event_time(&row.occurred).is_none() {
        return Err(ReplayInputUnavailable::InvalidEventTime);
    }
    let Ok(payload) = serde_json::from_str::<Value>(payload_text) else {
        return Err(ReplayInputUnavailable::ChangedContent);
    };
    if !matches_content(&row, &payload) {
        return Err(ReplayInputUnavailable::ChangedContent);
    }
    Ok(ReplayInput {
        admission_id: row.admission_id,
        admission_sequence: row.admission_sequence,
        source_id: row.source_id,
        event_id: row.event_id,
        kind: row.kind,
        kind_version: row.kind_version,
        occurred: row.occurred,
        payload,
    })
}

/// Whether the stored sender fields canonicalize to the digest recorded at admission. Evidence
/// was stored as `NULL` both when the sender omitted it and when it was explicitly null, so both
/// spellings are checked when the row has no evidence text.
fn matches_content(row: &StoredInput, payload: &Value) -> bool {
    let digest = |evidence: Option<Option<&str>>| -> Option<String> {
        let mut envelope = serde_json::Map::new();
        envelope.insert(
            "kind".into(),
            Value::String(format!("{}@{}", row.kind, row.kind_version)),
        );
        envelope.insert("id".into(), Value::String(row.event_id.clone()));
        envelope.insert("occurred".into(), Value::String(row.occurred.clone()));
        envelope.insert("payload".into(), payload.clone());
        match evidence {
            None => {}
            Some(Some(text)) => {
                envelope.insert("evidence".into(), Value::String(text.to_owned()));
            }
            Some(None) => {
                envelope.insert("evidence".into(), Value::Null);
            }
        }
        let bytes = serde_json::to_vec(&Value::Object(envelope)).ok()?;
        let value = assistant_core::canonical::parse(&bytes).ok()?;
        let canonical = assistant_core::canonical::encode(&value).ok()?;
        Some(
            canonical
                .sha256
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        )
    };
    let matches =
        |candidate: Option<String>| candidate.as_deref() == Some(row.content_hash.as_str());
    match &row.evidence {
        Some(text) => matches(digest(Some(Some(text)))),
        None => matches(digest(None)) || matches(digest(Some(None))),
    }
}
