//! Read-only replay inputs for a pending workflow modification: the candidate definition and its
//! exact binding, the recent retained events routed to that workflow that match the candidate's
//! subscriptions, and the relevant current state copied into the private replay store. One store
//! read transaction takes the snapshot; it is released before any replay executes, and nothing is
//! written, expired or dispatched.
#![allow(clippy::disallowed_macros)]

use bosco_core::time::instant;
use std::collections::BTreeSet;

use bosco_core::definitions::workflow::{StepKind, Workflow};
use bosco_core::definitions::{blocks, validator};
use rusqlite::{Transaction, params};
use serde_json::Value;

use super::definitions::Host;
use super::definitions::simulation::candidate;
use super::{Store, StoreError};

mod private;

pub(crate) use private::{ReplayCreatedTask, ReplayRunSnapshot};

/// How many of its workflow's most recent retained events a preview replays.
pub(crate) const REPLAYED_INPUTS: u32 = 10;
/// The most current-state rows one snapshot copies into the private replay store; beyond it the
/// preview is refused explicitly instead of dropping relevant tasks, waiting keys or seen keys.
pub(crate) const MAX_REPLAY_STATE_ROWS: usize = 20_000;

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
    /// The canonical digest recorded at admission, retained with the event.
    pub(crate) content_hash: String,
}

/// Rows selected from one live table, with their schema-derived column names.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ReplayTable {
    columns: Vec<String>,
    rows: Vec<Vec<rusqlite::types::Value>>,
}

impl ReplayTable {
    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.rows.len()
    }
}

/// One approved event kind definition the candidate's events need to be read and typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReplayKindDefinition {
    pub(crate) id: String,
    pub(crate) version: i64,
    pub(crate) content_hash: String,
    pub(crate) definition: String,
}

/// What a selected input cannot supply to a replay.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReplayInputUnavailable {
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
    pub(crate) proposal: String,
    pub(crate) workflow_id: String,
    pub(crate) base_version: i64,
    pub(crate) proposed_version: i64,
    pub(crate) proposed_hash: String,
    /// The proposed (candidate) canonical definition.
    pub(crate) definition: Value,
    /// When the snapshot was read, Unix milliseconds.
    pub(crate) snapshot_ms: i64,
    /// At most [`REPLAYED_INPUTS`] most recent matching inputs, ascending by admission sequence.
    pub(crate) inputs: Vec<ReplayInput>,
    /// More matching inputs were retained before the oldest input in `inputs`.
    pub(crate) truncated: bool,
    /// Relevant current state for the private overlay: tasks, their waiting index, the
    /// workflow's seen keys and the event kind schemas the retained inputs need.
    pub(crate) tasks: ReplayTable,
    pub(crate) waiting_keys: ReplayTable,
    pub(crate) seen_keys: ReplayTable,
    pub(crate) kind_definitions: Vec<ReplayKindDefinition>,
}

/// The checked workflow proposal a simulation runs.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ReplayCandidate {
    pub(crate) workflow_id: String,
    /// None for a new workflow.
    pub(crate) base_version: Option<i64>,
    pub(crate) proposed_version: i64,
    pub(crate) proposed_hash: String,
    pub(crate) definition: Value,
}

/// What requesting a replay snapshot found.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ReplaySnapshotOutcome {
    Ready(Box<ReplayInputSnapshot>),
    /// No open proposal of a version has this id.
    Missing,
    /// It offers a source.
    NotWorkflow,
    NotModification,
    Blocked(Vec<bosco_api::web::Diagnostic>),
    StateTooLarge,
    InputUnavailable {
        admission_id: i64,
        reason: ReplayInputUnavailable,
    },
}

impl Store {
    /// Read the replay input snapshot of the open workflow modification `proposal`. Every check,
    /// the input selection and the relevant current state are read in one read transaction, and
    /// nothing is written.
    pub(crate) fn replay_input_snapshot(
        &self,
        proposal: String,
        host: Host,
        now_ms: i64,
    ) -> Result<ReplaySnapshotOutcome, StoreError> {
        self.read(move |tx| {
            let candidate = match candidate(tx, &proposal, &host, now_ms)? {
                Ok(candidate) => candidate,
                Err(refusal) => return Ok(refusal),
            };
            let Some(base_version) = candidate.base_version else {
                return Ok(ReplaySnapshotOutcome::NotModification);
            };
            let (inputs, truncated) = match recent_inputs(tx, &candidate)? {
                Ok(loaded) => loaded,
                Err(refusal) => return Ok(refusal),
            };
            let subscriptions = candidate_subscriptions(&candidate.definition);
            let filter = subscription_filter(&subscriptions)?;
            let definition = Workflow::read(&candidate.definition).ok();
            let steps: Vec<_> = definition
                .iter()
                .flat_map(|workflow| blocks::all(&workflow.steps))
                .collect();
            let has_inputs = !inputs.is_empty();
            let uses_tasks = has_inputs
                && steps
                    .iter()
                    .any(|step| matches!(step.kind, StepKind::Task(_) | StepKind::FindTasks(_)));
            let uses_seen = has_inputs
                && steps
                    .iter()
                    .any(|step| matches!(step.kind, StepKind::Seen(_)));
            let state = if has_inputs {
                let rows = state_rows(
                    tx,
                    uses_tasks,
                    uses_seen,
                    &candidate.workflow_id,
                    filter.as_deref(),
                )?;
                if rows > MAX_REPLAY_STATE_ROWS as i64 {
                    return Ok(ReplaySnapshotOutcome::StateTooLarge);
                }
                ReplayState {
                    tasks: if uses_tasks {
                        load_table(tx, "task", "ORDER BY id", &[])?
                    } else {
                        ReplayTable::default()
                    },
                    waiting_keys: if uses_tasks {
                        load_table(tx, "waiting_task_key", "ORDER BY task_id,key", &[])?
                    } else {
                        ReplayTable::default()
                    },
                    seen_keys: if uses_seen {
                        load_table(
                            tx,
                            "seen_key",
                            "WHERE workflow_id=?1 ORDER BY seq",
                            &[&candidate.workflow_id],
                        )?
                    } else {
                        ReplayTable::default()
                    },
                    kind_definitions: load_kind_definitions(tx, filter.as_deref())?,
                }
            } else {
                ReplayState {
                    tasks: ReplayTable::default(),
                    waiting_keys: ReplayTable::default(),
                    seen_keys: ReplayTable::default(),
                    kind_definitions: Vec::new(),
                }
            };
            let ReplayState {
                tasks,
                waiting_keys,
                seen_keys,
                kind_definitions,
            } = state;
            Ok(ReplaySnapshotOutcome::Ready(Box::new(
                ReplayInputSnapshot {
                    proposal,
                    workflow_id: candidate.workflow_id,
                    base_version,
                    proposed_version: candidate.proposed_version,
                    proposed_hash: candidate.proposed_hash,
                    definition: candidate.definition,
                    snapshot_ms: now_ms,
                    inputs,
                    truncated,
                    tasks,
                    waiting_keys,
                    seen_keys,
                    kind_definitions,
                },
            )))
        })
    }
}

/// An open workflow proposal and the approved event kinds its subscriptions name: all a
/// test-case run needs from the live store, read in one transaction.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ProposalSnapshot {
    pub(crate) candidate: ReplayCandidate,
    pub(crate) kind_definitions: Vec<ReplayKindDefinition>,
}

impl Store {
    /// Read the workflow proposal `proposal`, new or modified, with the event kinds it
    /// subscribes to. Read-only: nothing is written or dispatched.
    pub(crate) fn proposal_snapshot(
        &self,
        proposal: String,
        host: Host,
        now_ms: i64,
    ) -> Result<Result<ProposalSnapshot, ReplaySnapshotOutcome>, StoreError> {
        self.read(move |tx| {
            let candidate = match candidate(tx, &proposal, &host, now_ms)? {
                Ok(candidate) => candidate,
                Err(refusal) => return Ok(Err(refusal)),
            };
            let filter = subscription_filter(&candidate_subscriptions(&candidate.definition))?;
            let kind_definitions = load_kind_definitions(tx, filter.as_deref())?;
            Ok(Ok(ProposalSnapshot {
                candidate,
                kind_definitions,
            }))
        })
    }
}

struct ReplayState {
    tasks: ReplayTable,
    waiting_keys: ReplayTable,
    seen_keys: ReplayTable,
    kind_definitions: Vec<ReplayKindDefinition>,
}

/// The stored event time as Unix milliseconds when the engine replay clock can represent it
/// (epoch and after), or `None` when it cannot drive a replay.
pub(crate) fn replay_event_ms(occurred: &str) -> Option<i64> {
    let at = bosco_core::input::event_time(occurred)?;
    if at < time::OffsetDateTime::UNIX_EPOCH {
        return None;
    }
    instant::to_ms(at)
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

/// The JSON filter for the candidate's subscriptions, or `None` when it subscribes to nothing.
fn subscription_filter(subscriptions: &[(String, i64)]) -> rusqlite::Result<Option<String>> {
    if subscriptions.is_empty() {
        return Ok(None);
    }
    let filter = subscriptions
        .iter()
        .map(|(kind, version)| serde_json::json!({"kind": kind, "version": version}))
        .collect::<Vec<_>>();
    serde_json::to_string(&filter)
        .map(Some)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))
}

/// Event `e` lost its payload to the retention purge. It is passed over rather than refused: a
/// workflow that runs weekly would otherwise never be previewed again once its first runs are a
/// month old. A payload missing for any other reason still refuses the preview.
const ERASED: &str = "e.payload IS NULL AND EXISTS (SELECT 1 FROM run_erasure x
    JOIN run o ON o.id=x.run_id WHERE o.event_admission_id=e.admission_id)";

/// The [`REPLAYED_INPUTS`] most recent retained events routed to the candidate's workflow and matching one
/// of the candidate's subscriptions, in ascending admission order, and whether more matched.
fn recent_inputs(
    tx: &Transaction<'_>,
    candidate: &ReplayCandidate,
) -> rusqlite::Result<Result<(Vec<ReplayInput>, bool), ReplaySnapshotOutcome>> {
    let subscriptions = candidate_subscriptions(&candidate.definition);
    let Some(filter) = subscription_filter(&subscriptions)? else {
        return Ok(Ok((Vec::new(), false)));
    };
    // An owner completion event names the task and the revision after the transition; the
    // candidate subscription names the revision before it. Filter before the limit so a
    // completion of another task is never previewed as this candidate's trigger.
    let owner_done_event =
        validator::owner_done_binding(&candidate.definition).map(|(task, before)| {
            before
                .checked_add(1)
                .map(|after| crate::ids::owner_done_event(&task, after))
                .unwrap_or_default()
        });
    let rows = tx
        .prepare(&format!(
            "SELECT e.admission_id, e.admission_sequence, e.source_id, e.event_id,
                    e.kind, e.kind_version, e.occurred, e.payload, e.evidence, e.content_hash
             FROM event e
             WHERE EXISTS (
                 SELECT 1 FROM run r
                 WHERE r.event_admission_id=e.admission_id AND r.workflow_id=?1
             )
               AND EXISTS (
                 SELECT 1 FROM json_each(?2) AS candidate
                 WHERE json_extract(candidate.value,'$.kind')=e.kind
                   AND json_extract(candidate.value,'$.version')=e.kind_version
               )
               AND (?4 IS NULL OR (e.source_id=?5 AND e.event_id=?4))
               AND NOT ({ERASED})
             ORDER BY e.admission_sequence DESC, e.admission_id DESC
             LIMIT ?3"
        ))?
        .query_map(
            params![
                candidate.workflow_id,
                filter,
                i64::from(REPLAYED_INPUTS) + 1,
                owner_done_event,
                crate::owner_done::SOURCE
            ],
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
    // Erased events are older than the ones kept, so they count as history left out.
    let truncated = rows.len() > REPLAYED_INPUTS as usize
        || tx.query_row(
            &format!(
                "SELECT EXISTS(SELECT 1 FROM run r JOIN event e ON e.admission_id=r.event_admission_id
                   JOIN json_each(?2) AS candidate
                     ON json_extract(candidate.value,'$.kind')=e.kind
                    AND json_extract(candidate.value,'$.version')=e.kind_version
                 WHERE r.workflow_id=?1 AND (?3 IS NULL OR (e.source_id=?4 AND e.event_id=?3))
                   AND {ERASED})"
            ),
            params![
                candidate.workflow_id,
                filter,
                owner_done_event,
                crate::owner_done::SOURCE
            ],
            |row| row.get(0),
        )?;
    let mut inputs = Vec::with_capacity(rows.len().min(REPLAYED_INPUTS as usize));
    for row in rows.into_iter().take(REPLAYED_INPUTS as usize).rev() {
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
    if replay_event_ms(&row.occurred).is_none() {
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
        content_hash: row.content_hash,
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
        let value = bosco_core::canonical::parse(&bytes).ok()?;
        let canonical = bosco_core::canonical::encode(&value).ok()?;
        Some(hex::encode(canonical.sha256))
    };
    let matches =
        |candidate: Option<String>| candidate.as_deref() == Some(row.content_hash.as_str());
    match &row.evidence {
        Some(text) => matches(digest(Some(Some(text)))),
        None => matches(digest(None)) || matches(digest(Some(None))),
    }
}

/// The number of current-state rows the snapshot would copy, checked before loading so an
/// oversized state is refused explicitly rather than silently truncated.
fn state_rows(
    tx: &Transaction<'_>,
    uses_tasks: bool,
    uses_seen: bool,
    workflow_id: &str,
    filter: Option<&str>,
) -> rusqlite::Result<i64> {
    let mut total = 0i64;
    if uses_tasks {
        let tasks: i64 = tx.query_row("SELECT COUNT(*) FROM task", [], |row| row.get(0))?;
        let waiting: i64 = tx.query_row("SELECT COUNT(*) FROM waiting_task_key", [], |row| {
            row.get(0)
        })?;
        total = total.saturating_add(tasks).saturating_add(waiting);
    }
    if uses_seen {
        let seen: i64 = tx.query_row(
            "SELECT COUNT(*) FROM seen_key WHERE workflow_id=?1",
            [workflow_id],
            |row| row.get(0),
        )?;
        total = total.saturating_add(seen);
    }
    if let Some(filter) = filter {
        let kinds: i64 = tx.query_row(
            "SELECT COUNT(*) FROM definition_version
             WHERE target_kind='event_kind'
               AND EXISTS (
                 SELECT 1 FROM json_each(?1) AS candidate
                 WHERE json_extract(candidate.value,'$.kind')=target_id
                   AND json_extract(candidate.value,'$.version')=version
               )",
            [filter],
            |row| row.get(0),
        )?;
        total = total.saturating_add(kinds);
    }
    Ok(total)
}

fn load_table(
    tx: &Transaction<'_>,
    table: &str,
    filter: &str,
    parameters: &[&dyn rusqlite::ToSql],
) -> rusqlite::Result<ReplayTable> {
    let mut statement = tx.prepare(&format!("SELECT * FROM {table} {filter}"))?;
    let columns: Vec<String> = statement.column_names().map(str::to_owned).collect();
    let rows = statement
        .query_map(parameters, |row| {
            (0..columns.len()).map(|index| row.get(index)).collect()
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(ReplayTable { columns, rows })
}

fn load_kind_definitions(
    tx: &Transaction<'_>,
    filter: Option<&str>,
) -> rusqlite::Result<Vec<ReplayKindDefinition>> {
    let Some(filter) = filter else {
        return Ok(Vec::new());
    };
    tx.prepare(
        "SELECT target_id,version,content_hash,definition
         FROM definition_version
         WHERE target_kind='event_kind'
           AND EXISTS (
             SELECT 1 FROM json_each(?1) AS candidate
             WHERE json_extract(candidate.value,'$.kind')=target_id
               AND json_extract(candidate.value,'$.version')=version
           )
         ORDER BY target_id,version",
    )?
    .query_map([filter], |row| {
        Ok(ReplayKindDefinition {
            id: row.get(0)?,
            version: row.get(1)?,
            content_hash: row.get(2)?,
            definition: row.get(3)?,
        })
    })?
    .collect()
}
