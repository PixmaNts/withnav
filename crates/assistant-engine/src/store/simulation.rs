//! Read-only replay inputs for a pending workflow modification: the candidate definition and its
//! exact binding, the recent retained events routed to that workflow that match the candidate's
//! subscriptions, and the relevant current state copied into the private replay store. One store
//! read transaction takes the snapshot; it is released before any replay executes, and nothing is
//! written, expired or dispatched.
#![allow(clippy::disallowed_macros)]

use std::collections::BTreeSet;

use assistant_core::definitions::{blocks, validator};
use rusqlite::{Transaction, params};
use serde_json::Value;

use super::definitions::Host;
use super::definitions::simulation::{ProposalCandidate, candidate, proposal};
use super::{Store, StoreError};

mod private;

pub(crate) use private::{ReplayCreatedTask, ReplayRunSnapshot};

/// The most recent inputs one replay snapshot may load.
pub(crate) const MAX_REPLAY_INPUTS: u32 = 50;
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

/// One current task row copied into the private replay store.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ReplayTaskRow {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) description: String,
    pub(crate) kind: String,
    pub(crate) category: String,
    pub(crate) state: String,
    pub(crate) assignee_kind: String,
    pub(crate) assignee_id: Option<String>,
    pub(crate) creator_kind: String,
    pub(crate) creator_id: Option<String>,
    pub(crate) parent_id: Option<String>,
    pub(crate) required_rights: String,
    pub(crate) due_at: Option<i64>,
    pub(crate) expires_at: Option<i64>,
    pub(crate) data: Option<String>,
    pub(crate) source_label: Option<String>,
    pub(crate) result: Option<String>,
    pub(crate) evidence: String,
    pub(crate) waiting_for: Option<String>,
    pub(crate) block_reason: Option<String>,
    pub(crate) wake_reason: Option<String>,
    pub(crate) lock_owner: Option<String>,
    pub(crate) lock_expiry: Option<i64>,
    pub(crate) last_lock_generation: i64,
    pub(crate) ever_terminal: i64,
    pub(crate) revision: i64,
    pub(crate) interrupted_task_id: Option<String>,
    pub(crate) interrupted_generation: Option<i64>,
}

/// One current waiting-index row copied with its task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReplayWaitingKey {
    pub(crate) task_id: String,
    pub(crate) key: String,
    pub(crate) value: String,
}

/// One current seen key of the candidate workflow, preserving its insertion order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReplaySeenKey {
    pub(crate) seq: i64,
    pub(crate) workflow_id: String,
    pub(crate) set_name: String,
    pub(crate) key: String,
    pub(crate) added_at: String,
    pub(crate) run_id: String,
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
    pub(crate) card_id: String,
    pub(crate) binding: String,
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
    /// Relevant current state for the private overlay: tasks, their waiting index, the
    /// workflow's seen keys and the event kind schemas the retained inputs need.
    pub(crate) tasks: Vec<ReplayTaskRow>,
    pub(crate) waiting_keys: Vec<ReplayWaitingKey>,
    pub(crate) seen_keys: Vec<ReplaySeenKey>,
    pub(crate) kind_definitions: Vec<ReplayKindDefinition>,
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
    StateTooLarge,
    InputUnavailable {
        admission_id: i64,
        reason: ReplayInputUnavailable,
    },
}

impl Store {
    /// Read the replay input snapshot for pending workflow modification card `card_id`, naming
    /// binding `binding`, at most `limit` inputs. Every check, the input selection and the
    /// relevant current state are read in one read transaction; an expired pending card is
    /// refused without being expired, and nothing is written.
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
            let subscriptions = candidate_subscriptions(&candidate.definition);
            let filter = subscription_filter(&subscriptions)?;
            let steps = blocks::all(&candidate.definition["steps"]);
            let has_inputs = !inputs.is_empty();
            let uses_tasks = has_inputs
                && steps
                    .iter()
                    .any(|step| step.get("task").is_some() || step.get("find_tasks").is_some());
            let uses_seen = has_inputs && steps.iter().any(|step| step.get("seen").is_some());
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
                        load_tasks(tx)?
                    } else {
                        Vec::new()
                    },
                    waiting_keys: if uses_tasks {
                        load_waiting_keys(tx)?
                    } else {
                        Vec::new()
                    },
                    seen_keys: if uses_seen {
                        load_seen_keys(tx, &candidate.workflow_id)?
                    } else {
                        Vec::new()
                    },
                    kind_definitions: load_kind_definitions(tx, filter.as_deref())?,
                }
            } else {
                ReplayState {
                    tasks: Vec::new(),
                    waiting_keys: Vec::new(),
                    seen_keys: Vec::new(),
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
                    card_id,
                    binding,
                    workflow_id: candidate.workflow_id,
                    base_version: candidate.base_version,
                    base_hash: candidate.base_hash,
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

/// A pending workflow proposal and the approved event kinds its subscriptions name: all a
/// test-case run needs from the live store, read in one transaction.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ProposalSnapshot {
    pub(crate) candidate: ProposalCandidate,
    pub(crate) kind_definitions: Vec<ReplayKindDefinition>,
}

impl Store {
    /// Read the proposal pending card `card_id` stands for, new or modified, with the event
    /// kinds it subscribes to. Read-only: nothing is written, expired or dispatched.
    pub(crate) fn proposal_snapshot(
        &self,
        card_id: String,
        host: Host,
        now_ms: i64,
    ) -> Result<Result<ProposalSnapshot, ReplaySnapshotOutcome>, StoreError> {
        self.read(move |tx| {
            let candidate = match proposal(tx, &card_id, &host, now_ms)? {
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
    tasks: Vec<ReplayTaskRow>,
    waiting_keys: Vec<ReplayWaitingKey>,
    seen_keys: Vec<ReplaySeenKey>,
    kind_definitions: Vec<ReplayKindDefinition>,
}

/// The stored event time as Unix milliseconds when the engine replay clock can represent it
/// (epoch and after), or `None` when it cannot drive a replay.
pub(crate) fn replay_event_ms(occurred: &str) -> Option<i64> {
    let at = assistant_core::input::event_time(occurred)?;
    let millis = i64::try_from(at.unix_timestamp_nanos().div_euclid(1_000_000)).ok()?;
    (millis >= 0).then_some(millis)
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

/// The most recent `limit` retained events routed to the candidate's workflow and matching one
/// of the candidate's subscriptions, in ascending admission order, and whether more matched.
fn recent_inputs(
    tx: &Transaction<'_>,
    candidate: &ReplayCandidate,
    limit: u32,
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
                .map(|after| crate::owner_done::event_id(&task, after))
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
                i64::from(limit) + 1,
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
    let truncated = rows.len() > limit as usize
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

fn load_tasks(tx: &Transaction<'_>) -> rusqlite::Result<Vec<ReplayTaskRow>> {
    tx.prepare(
        "SELECT id,title,description,kind,category,state,assignee_kind,assignee_id,
                creator_kind,creator_id,parent_id,required_rights,due_at,expires_at,data,
                source_label,result,evidence,waiting_for,block_reason,wake_reason,lock_owner,
                lock_expiry,last_lock_generation,ever_terminal,revision,interrupted_task_id,
                interrupted_generation
         FROM task ORDER BY id",
    )?
    .query_map([], |row| {
        Ok(ReplayTaskRow {
            id: row.get(0)?,
            title: row.get(1)?,
            description: row.get(2)?,
            kind: row.get(3)?,
            category: row.get(4)?,
            state: row.get(5)?,
            assignee_kind: row.get(6)?,
            assignee_id: row.get(7)?,
            creator_kind: row.get(8)?,
            creator_id: row.get(9)?,
            parent_id: row.get(10)?,
            required_rights: row.get(11)?,
            due_at: row.get(12)?,
            expires_at: row.get(13)?,
            data: row.get(14)?,
            source_label: row.get(15)?,
            result: row.get(16)?,
            evidence: row.get(17)?,
            waiting_for: row.get(18)?,
            block_reason: row.get(19)?,
            wake_reason: row.get(20)?,
            lock_owner: row.get(21)?,
            lock_expiry: row.get(22)?,
            last_lock_generation: row.get(23)?,
            ever_terminal: row.get(24)?,
            revision: row.get(25)?,
            interrupted_task_id: row.get(26)?,
            interrupted_generation: row.get(27)?,
        })
    })?
    .collect()
}

fn load_waiting_keys(tx: &Transaction<'_>) -> rusqlite::Result<Vec<ReplayWaitingKey>> {
    tx.prepare("SELECT task_id,key,value FROM waiting_task_key ORDER BY task_id,key")?
        .query_map([], |row| {
            Ok(ReplayWaitingKey {
                task_id: row.get(0)?,
                key: row.get(1)?,
                value: row.get(2)?,
            })
        })?
        .collect()
}

fn load_seen_keys(tx: &Transaction<'_>, workflow_id: &str) -> rusqlite::Result<Vec<ReplaySeenKey>> {
    tx.prepare(
        "SELECT seq,workflow_id,set_name,key,added_at,run_id
         FROM seen_key WHERE workflow_id=?1 ORDER BY seq",
    )?
    .query_map([workflow_id], |row| {
        Ok(ReplaySeenKey {
            seq: row.get(0)?,
            workflow_id: row.get(1)?,
            set_name: row.get(2)?,
            key: row.get(3)?,
            added_at: row.get(4)?,
            run_id: row.get(5)?,
        })
    })?
    .collect()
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
