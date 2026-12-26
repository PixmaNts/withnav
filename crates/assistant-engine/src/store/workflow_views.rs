//! Read-only projections of workflows and runs as the web API shows them. Each page is one short
//! read transaction with its change-log watermark, like the task and card pages ([`super::views`]).
//!
//! A run shows its path (node id, iteration, duration), its declared outputs and its effects with
//! their outcome and numeric model usage; never a node's input or result, nor the event's payload.
#![allow(clippy::disallowed_macros)]

use super::effects::tool::{NEEDS_RULE, TEXT_TRUNCATED};
use super::views::{instant, invalid, page};
use super::{Store, StoreError};
use crate::history::projection::NodeHistory;
use crate::ids::sql_cron_occurrence;
use crate::ids::sql_hand_marker;
use crate::ids::sql_once_event;
use crate::ids::sql_owner_done_event;
use assistant_api::web::{
    FinishedRun, ModelUsage, Page, Provenance, RunEffect, RunItem, RunOutput, StalledRun,
    WorkflowOutage,
};
use rusqlite::{OptionalExtension, Row, params, types::Type};
use std::collections::{BTreeMap, HashSet};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// Whether `text` is a run's stable failure code: lowercase letters, digits and underscores. A
/// `decide` step's failed result also carries an `error` field, but as the `ModelError` variant's
/// debug text (`"Timeout"`, `"InvalidResponse"`), which this filter refuses, so no arbitrary or
/// internal text crosses the run path — only the closed vocabulary the driver writes
/// (`task_not_found`, `transform_error`, ...).
pub(crate) fn is_stable_code(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// Validated workflow list filters. `after` is the creation sequence of the last item read.
#[derive(Clone, Debug, Default)]
pub(crate) struct WorkflowFilter {
    pub(crate) after: Option<i64>,
    pub(crate) limit: u32,
}

/// Validated run list filters.
#[derive(Clone, Debug, Default)]
pub(crate) struct RunFilter {
    pub(crate) workflow: Option<String>,
    pub(crate) state: Option<String>,
    pub(crate) after: Option<i64>,
    pub(crate) limit: u32,
    /// A running run whose claim expiry is before this instant (Unix milliseconds) is stalled.
    pub(crate) stalled_before: i64,
}

/// A workflow row with its subscriptions and its active version's stored definition.
#[derive(Clone, Debug)]
pub(crate) struct WorkflowRow {
    pub(crate) id: String,
    pub(crate) state: String,
    pub(crate) mode: String,
    pub(crate) active_version: Option<u64>,
    pub(crate) failure_streak: u64,
    pub(crate) subscriptions: Vec<(String, u64)>,
    /// `(content hash, canonical definition text)` of the active version.
    pub(crate) definition: Option<(String, String)>,
    /// The persona the workflow is linked to, when recorded.
    pub(crate) persona: Option<String>,
    /// The run its active version's clock instant started, with its state, once admitted.
    pub(crate) clock_run: Option<(String, String)>,
    /// The run the owner's completion of the task its active version names started, with its
    /// state, once admitted.
    pub(crate) owner_done_run: Option<(String, String)>,
    /// Whether that task is still an ordinary task to do at the revision named: `None` when the
    /// version names no task or the task is gone.
    pub(crate) owner_done_pending: Option<bool>,
    /// The id of the last occurrence its active version's recurring schedule admitted.
    pub(crate) cron_last_event: Option<String>,
    /// The run of that occurrence, with its state.
    pub(crate) cron_last_run: Option<(String, String)>,
    /// When the approving card of the active version was applied, in Unix milliseconds.
    pub(crate) cron_activated_ms: Option<i64>,
    /// Whether the workflow's persona is paused, which holds the workflow's occurrences.
    pub(crate) persona_paused: bool,
    pub(crate) cron_skipped_through_ms: Option<i64>,
    /// Whether its active version's clock instant was marked never to run.
    pub(crate) clock_skipped: bool,
}

/// One stored version of a workflow with the card that proposed it.
#[derive(Clone, Debug)]
pub(crate) struct VersionRow {
    pub(crate) version: u64,
    pub(crate) hash: String,
    /// The canonical definition text as stored.
    pub(crate) definition: String,
    pub(crate) base_version: Option<u64>,
    pub(crate) card_id: Option<String>,
    pub(crate) card_state: Option<String>,
    pub(crate) card_created_at: Option<String>,
}

/// A workflow's versions, newest first, and the one that is active.
#[derive(Clone, Debug)]
pub(crate) struct WorkflowVersionRows {
    pub(crate) active_version: Option<u64>,
    pub(crate) rows: Vec<VersionRow>,
}

/// A run with what its detail shows.
#[derive(Clone, Debug)]
pub(crate) struct RunRecord {
    pub(crate) item: RunItem,
    pub(crate) nodes: Vec<NodeHistory>,
    pub(crate) outputs: Vec<RunOutput>,
    pub(crate) effects: Vec<RunEffect>,
}

/// The task an active version's `kanban.owner_done@1` subscription names, or NULL. A stored
/// definition that is not JSON (legacy rows exist) reads as NULL instead of failing the whole
/// list: SQLite's CASE evaluates its THEN only once json_valid held.
macro_rules! owner_done_task {
    () => {
        "(CASE WHEN json_valid(v.definition) THEN CASE
           WHEN json_extract(v.definition,'$.subscribe[0].event')='kanban.owner_done@1'
             AND json_type(v.definition,'$.subscribe[0].revision')='integer'
           THEN json_extract(v.definition,'$.subscribe[0].task_id') END END)"
    };
}

/// The revision that subscription names, or NULL, read as [`owner_done_task`] is.
macro_rules! owner_done_revision {
    () => {
        "(CASE WHEN json_valid(v.definition) THEN CASE
           WHEN json_extract(v.definition,'$.subscribe[0].event')='kanban.owner_done@1'
             AND json_type(v.definition,'$.subscribe[0].revision')='integer'
           THEN json_extract(v.definition,'$.subscribe[0].revision') END END)"
    };
}

/// The id of the last occurrence an active version's recurring schedule admitted, or NULL: the
/// greatest id of its prefix with one 20-character instant after it (see `store::cron`).
macro_rules! cron_last_event {
    () => {
        concat!(
            "(SELECT MAX(e.event_id) FROM event e WHERE e.source_id='cron' AND ",
            sql_cron_occurrence!("e.event_id", "w.id", "w.active_version"),
            ")"
        )
    };
}

// Creation sequences are row ids, as for tasks and cards: workflows and runs are never deleted
// and the store never runs a plain VACUUM, so the order of a page never changes.
const WORKFLOW_COLUMNS: &str = concat!(
    "w.rowid,w.id,w.state,w.mode,w.active_version,w.failure_streak,v.content_hash,v.definition,w.persona_id,
    (SELECT r.id FROM event e JOIN run r ON r.event_admission_id=e.admission_id AND r.workflow_id=w.id
       WHERE e.source_id='clock' AND e.event_id=", sql_once_event!("w.id", "w.active_version"), "),
    (SELECT r.state FROM event e JOIN run r ON r.event_admission_id=e.admission_id AND r.workflow_id=w.id
       WHERE e.source_id='clock' AND e.event_id=", sql_once_event!("w.id", "w.active_version"), "),
    (SELECT r.id || char(31) || r.state FROM event e JOIN run r ON r.event_admission_id=e.admission_id AND r.workflow_id=w.id
       WHERE e.source_id='kanban' AND e.event_id=", sql_owner_done_event!(owner_done_task!(), concat!("(", owner_done_revision!(), " + 1)")), "),
    (SELECT t.kind='task' AND t.state='todo' AND t.revision=",
    owner_done_revision!(),
    " FROM task t WHERE t.id=",
    owner_done_task!(),
    "),
    ",
    cron_last_event!(),
    ",
    (SELECT r.id || char(31) || r.state FROM event e JOIN run r ON r.event_admission_id=e.admission_id AND r.workflow_id=w.id
       WHERE e.source_id='cron' AND e.event_id=",
    cron_last_event!(),
    "),
    (SELECT MAX(c.applied_at) FROM card c JOIN definition_change ch ON ch.id=c.change_id
       WHERE ch.target_kind='workflow' AND ch.target_id=w.id AND ch.proposed_hash=v.content_hash AND c.state='approved'),
    COALESCE((SELECT p.state='paused' FROM persona p WHERE p.id=w.persona_id), 0),
    (SELECT CAST(k.value AS INTEGER) FROM kv_entry k WHERE k.owner_kind='cron.skip'
       AND k.owner_id=w.id AND k.key=CAST(w.active_version AS TEXT)),
    EXISTS(SELECT 1 FROM kv_entry k WHERE k.owner_kind='clock.skip'
       AND k.owner_id=w.id AND k.key=CAST(w.active_version AS TEXT))"
);
const WORKFLOW_FROM: &str = "workflow w LEFT JOIN definition_version v
    ON v.target_kind='workflow' AND v.target_id=w.id AND v.version=w.active_version";
const RUN_COLUMNS: &str = concat!(
    "r.rowid,r.id,r.workflow_id,r.definition_version,r.state,e.kind,e.kind_version,e.occurred,r.finished_at,r.failure_cause,e.trust,r.claim_expiry,(SELECT x.erased_at FROM run_erasure x WHERE x.run_id=r.id),r.cancel_requested<>0 AND r.state IN ('held','queued','running','waiting'),COALESCE(e.source_id IN ('clock','cron') AND instr(e.event_id, ",
    sql_hand_marker!("r.workflow_id", "r.definition_version"),
    ")>0, 0)"
);
const RUN_FROM: &str = "run r LEFT JOIN event e ON e.admission_id=r.event_admission_id";

fn unsigned(row: &Row<'_>, column: usize) -> rusqlite::Result<u64> {
    u64::try_from(row.get::<_, i64>(column)?).map_err(|_| invalid(column, "negative value"))
}

fn optional_unsigned(row: &Row<'_>, column: usize) -> rusqlite::Result<Option<u64>> {
    row.get::<_, Option<i64>>(column)?
        .map(|value| u64::try_from(value).map_err(|_| invalid(column, "negative value")))
        .transpose()
}

fn workflow_row(row: &Row<'_>) -> rusqlite::Result<WorkflowRow> {
    let hash: Option<String> = row.get(6)?;
    let text: Option<String> = row.get(7)?;
    Ok(WorkflowRow {
        id: row.get(1)?,
        state: row.get(2)?,
        mode: row.get(3)?,
        active_version: optional_unsigned(row, 4)?,
        failure_streak: unsigned(row, 5)?,
        subscriptions: vec![],
        definition: hash.zip(text),
        persona: row.get(8)?,
        clock_run: row
            .get::<_, Option<String>>(9)?
            .zip(row.get::<_, Option<String>>(10)?),
        owner_done_run: row.get::<_, Option<String>>(11)?.and_then(|joined| {
            let (id, state) = joined.split_once('\u{1f}')?;
            Some((id.to_owned(), state.to_owned()))
        }),
        owner_done_pending: row.get(12)?,
        cron_last_event: row.get(13)?,
        cron_last_run: row.get::<_, Option<String>>(14)?.and_then(|joined| {
            let (id, state) = joined.split_once('\u{1f}')?;
            Some((id.to_owned(), state.to_owned()))
        }),
        cron_activated_ms: row.get(15)?,
        persona_paused: row.get(16)?,
        cron_skipped_through_ms: row.get(17)?,
        clock_skipped: row.get(18)?,
    })
}

/// The sender's event time as RFC 3339 in UTC; absent when it is not an RFC 3339 instant.
fn utc(text: Option<String>) -> Option<String> {
    let parsed = OffsetDateTime::parse(&text?, &Rfc3339).ok()?;
    parsed.to_offset(time::UtcOffset::UTC).format(&Rfc3339).ok()
}

fn run_item(row: &Row<'_>, stalled_before: i64) -> rusqlite::Result<RunItem> {
    let kind: Option<String> = row.get(5)?;
    let version: Option<i64> = row.get(6)?;
    let state: String = row.get(4)?;
    let claim_expiry: Option<i64> = row.get(11)?;
    let stalled = state == "running" && claim_expiry.is_none_or(|expiry| expiry < stalled_before);
    Ok(RunItem {
        id: row.get(1)?,
        workflow_id: row.get(2)?,
        definition_version: optional_unsigned(row, 3)?,
        state,
        event_kind: kind
            .zip(version)
            .map(|(kind, version)| format!("{kind}@{version}")),
        occurred_at: utc(row.get(7)?),
        finished_at: instant(row, 8)?,
        failure_cause: row.get(9)?,
        cancel_requested: row.get(13)?,
        by_hand: row.get(14)?,
        stalled,
        detail_erased_at: instant(row, 12)?,
    })
}

impl Store {
    pub(crate) fn workflow_page(
        &self,
        filter: WorkflowFilter,
    ) -> Result<Page<WorkflowRow>, StoreError> {
        self.read(move |tx| {
            let mut rows = tx
                .prepare(&format!(
                    "SELECT {WORKFLOW_COLUMNS} FROM {WORKFLOW_FROM}
                     WHERE (?1 IS NULL OR w.rowid<?1) ORDER BY w.rowid DESC LIMIT ?2"
                ))?
                .query_map(params![filter.after, i64::from(filter.limit) + 1], |row| {
                    Ok((row.get::<_, i64>(0)?, workflow_row(row)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (_, workflow) in &mut rows {
                workflow.subscriptions = subscriptions(tx, &workflow.id)?;
            }
            page(tx, rows, filter.limit)
        })
    }

    pub(crate) fn workflow_detail(&self, id: String) -> Result<Option<WorkflowRow>, StoreError> {
        self.read(move |tx| {
            let Some(mut workflow) = tx
                .query_row(
                    &format!("SELECT {WORKFLOW_COLUMNS} FROM {WORKFLOW_FROM} WHERE w.id=?1"),
                    [&id],
                    workflow_row,
                )
                .optional()?
            else {
                return Ok(None);
            };
            workflow.subscriptions = subscriptions(tx, &id)?;
            Ok(Some(workflow))
        })
    }

    /// Every stored version of workflow `id`, newest first, with the change card that proposed
    /// it. `None` when no workflow row has this id: a proposal not yet approved has versions but
    /// is no workflow. A pending card past its deadline reads as expired, as answering it would
    /// find it. Read in one transaction, so the active version and the rows agree.
    pub(crate) fn workflow_versions(
        &self,
        id: String,
        now_ms: i64,
    ) -> Result<Option<WorkflowVersionRows>, StoreError> {
        self.read(move |tx| {
            let active: Option<Option<i64>> = tx
                .query_row("SELECT active_version FROM workflow WHERE id=?1", [&id], |row| {
                    row.get(0)
                })
                .optional()?;
            let Some(active) = active else {
                return Ok(None);
            };
            let rows = tx
                .prepare(
                    "SELECT v.version,v.content_hash,v.definition,ch.base_version,c.id,
                            CASE WHEN c.state='pending' AND c.expires_at<=?2 THEN 'expired' ELSE c.state END,
                            c.created_at
                     FROM definition_version v
                     LEFT JOIN definition_change ch ON ch.target_kind=v.target_kind
                          AND ch.target_id=v.target_id AND ch.proposed_version=v.version
                     LEFT JOIN card c ON c.change_id=ch.id
                     WHERE v.target_kind='workflow' AND v.target_id=?1 ORDER BY v.version DESC",
                )?
                .query_map(params![id, now_ms], |row| {
                    Ok(VersionRow {
                        version: unsigned(row, 0)?,
                        hash: row.get(1)?,
                        definition: row.get(2)?,
                        base_version: optional_unsigned(row, 3)?,
                        card_id: row.get(4)?,
                        card_state: row.get(5)?,
                        card_created_at: instant(row, 6)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(Some(WorkflowVersionRows {
                active_version: active.and_then(|v| u64::try_from(v).ok()),
                rows,
            }))
        })
    }

    pub(crate) fn run_page(&self, filter: RunFilter) -> Result<Page<RunItem>, StoreError> {
        self.read(move |tx| {
            let rows = tx
                .prepare(&format!(
                    "SELECT {RUN_COLUMNS} FROM {RUN_FROM}
                     WHERE (?1 IS NULL OR r.workflow_id=?1) AND (?2 IS NULL OR r.state=?2)
                       AND (?3 IS NULL OR r.rowid<?3)
                     ORDER BY r.rowid DESC LIMIT ?4"
                ))?
                .query_map(
                    params![
                        filter.workflow,
                        filter.state,
                        filter.after,
                        i64::from(filter.limit) + 1
                    ],
                    |row| Ok((row.get::<_, i64>(0)?, run_item(row, filter.stalled_before)?)),
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            page(tx, rows, filter.limit)
        })
    }

    /// Running runs whose claim expired before `stalled_before`, or that carry no claim, oldest
    /// expiry first then id. Waiting runs are excluded.
    pub(crate) fn stalled_runs(&self, stalled_before: i64) -> Result<Vec<StalledRun>, StoreError> {
        self.read(move |tx| {
            tx.prepare(
                "SELECT id,workflow_id,claim_expiry FROM run
                 WHERE state='running' AND (claim_expiry IS NULL OR claim_expiry<?1)
                 ORDER BY claim_expiry IS NULL, claim_expiry, id",
            )?
            .query_map([stalled_before], |row| {
                Ok(StalledRun {
                    id: row.get(0)?,
                    workflow_id: row.get(1)?,
                    claim_expiry: row.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
    }

    /// The enabled workflows whose last finished run ended because an outside service did not
    /// answer, ordered by id, each since the first run of that series. The runs are walked back
    /// from the last finished, along the index of their finish order, until each workflow has a
    /// run that ended otherwise: all of them are read only when an enabled workflow has none.
    /// Run rows are never deleted, so an outage keeps its start through the retention purge.
    pub(crate) fn workflow_outages(&self) -> Result<Vec<WorkflowOutage>, StoreError> {
        self.read(|tx| {
            let mut open = tx
                .prepare("SELECT id FROM workflow WHERE state='enabled'")?
                .query_map([], |row| row.get(0))?
                .collect::<rusqlite::Result<HashSet<String>>>()?;
            let mut down: BTreeMap<String, WorkflowOutage> = BTreeMap::new();
            let mut runs = tx.prepare(
                "SELECT workflow_id,state='failed' AND failure_cause IS 'outside_service_unavailable',
                   next_node,finished_at
                 FROM run WHERE finished_sequence IS NOT NULL ORDER BY finished_sequence DESC",
            )?;
            let mut runs = runs.query([])?;
            while !open.is_empty()
                && let Some(row) = runs.next()?
            {
                let workflow: String = row.get(0)?;
                if !open.contains(&workflow) {
                    continue;
                }
                if !row.get::<_, bool>(1)? {
                    open.remove(&workflow);
                    continue;
                }
                let since = instant(row, 3)?;
                match down.get_mut(&workflow) {
                    Some(outage) => outage.since = since,
                    None => {
                        let step = row.get(2)?;
                        down.insert(
                            workflow.clone(),
                            WorkflowOutage {
                                workflow_id: workflow,
                                step,
                                since,
                            },
                        );
                    }
                }
            }
            Ok(down.into_values().collect())
        })
    }

    /// Terminal runs with a finished sequence past `sequence`, oldest finish first, at most
    /// `limit`. A run that has not finished carries no sequence and is absent.
    pub(crate) fn finished_runs_after(
        &self,
        sequence: Option<i64>,
        limit: u32,
    ) -> Result<Vec<FinishedRun>, StoreError> {
        self.read(move |tx| {
            tx.prepare(
                "SELECT r.id,r.workflow_id,r.state,r.failure_cause,r.finished_at,r.finished_sequence
                 FROM run r
                 WHERE r.finished_sequence IS NOT NULL
                   AND (?1 IS NULL OR r.finished_sequence>?1)
                 ORDER BY r.finished_sequence ASC LIMIT ?2",
            )?
            .query_map(
                params![sequence, i64::from(limit)],
                |row| {
                    Ok(FinishedRun {
                        id: row.get(0)?,
                        workflow_id: row.get(1)?,
                        state: row.get(2)?,
                        failure_cause: row.get(3)?,
                        finished_at: instant(row, 4)?,
                        finished_sequence: row.get(5)?,
                    })
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
    }

    /// The highest finished sequence in the store, or `None` when no run has finished.
    pub(crate) fn latest_finished_sequence(&self) -> Result<Option<i64>, StoreError> {
        self.read(|tx| {
            tx.query_row(
                "SELECT MAX(finished_sequence) FROM run WHERE finished_sequence IS NOT NULL",
                [],
                |row| row.get(0),
            )
        })
    }

    /// One run with at most `nodes` finished nodes in commit order, its outputs and its effects.
    pub(crate) fn run_detail(
        &self,
        id: String,
        nodes: usize,
        stalled_before: i64,
    ) -> Result<Option<RunRecord>, StoreError> {
        let nodes = i64::try_from(nodes).unwrap_or(i64::MAX);
        self.read(move |tx| {
            let Some((item, external)) = tx
                .query_row(
                    &format!("SELECT {RUN_COLUMNS} FROM {RUN_FROM} WHERE r.id=?1"),
                    [&id],
                    |row| {
                        Ok((
                            run_item(row, stalled_before)?,
                            row.get::<_, Option<String>>(10)?,
                        ))
                    },
                )
                .optional()?
            else {
                return Ok(None);
            };
            // Workflows compute outputs from their event; an outside event makes them outside data.
            let provenance = if external.as_deref() == Some("external") {
                Provenance::External
            } else {
                Provenance::Workflow
            };
            // Only numeric usage from a pinned decision node is exposed; no model output or
            // event data crosses this projection.
            let definition: Option<String> = tx.query_row(
                "SELECT d.definition FROM definition_version d JOIN run r ON d.target_kind='workflow' AND d.target_id=r.workflow_id AND d.version=r.definition_version WHERE r.id=?1",
                [&id], |row| row.get(0),
            ).optional()?;
            let definition = definition.and_then(|d| serde_json::from_str::<serde_json::Value>(&d).ok());
            let nodes = tx
                .prepare("SELECT node_id,iteration,duration_ms,result,input_tokens,output_tokens FROM node_result WHERE run_id=?1 ORDER BY rowid LIMIT ?2")?
                .query_map(params![id, nodes], |row| {
                    let node_id: String = row.get(0)?;
                    let decide = definition.as_ref().and_then(|v| assistant_core::definitions::blocks::locate(&v["steps"], &node_id)).and_then(|s| s.step.get("decide"));
                    let result = row.get::<_, Option<String>>(3)?.and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok());
                    // Only numeric usage and the validated branch of a decision node are exposed;
                    // no model output or event data crosses this projection.
                    let decide_result = decide.is_some().then_some(result.as_ref()).flatten();
                    let usage = decide_result.and_then(|result| {
                        let usage = result.get("usage")?.as_object()?;
                        Some(ModelUsage { input_tokens: usage.get("input_tokens").and_then(serde_json::Value::as_u64), output_tokens: usage.get("output_tokens").and_then(serde_json::Value::as_u64) })
                    });
                    // An erased step keeps only its counts, copied out of the result it had.
                    let usage = match (usage, row.get::<_, Option<i64>>(4)?, row.get::<_, Option<i64>>(5)?) {
                        (None, None, None) => None,
                        (None, input, output) => Some(ModelUsage {
                            input_tokens: input.and_then(|n| u64::try_from(n).ok()),
                            output_tokens: output.and_then(|n| u64::try_from(n).ok()),
                        }),
                        (usage, _, _) => usage,
                    };
                    let decision = decide_result.as_ref().and_then(|r| r.get("decision")).and_then(serde_json::Value::as_str)
                        .filter(|name| decide.and_then(|d| d.get("answers")).and_then(serde_json::Value::as_object).is_some_and(|a| a.contains_key(*name)))
                        .map(str::to_owned);
                    let failure = result.as_ref()
                        .and_then(|r| r.get("error"))
                        .and_then(serde_json::Value::as_str)
                        .filter(|code| is_stable_code(code))
                        .map(str::to_owned);
                    let nothing_found = result.as_ref().and_then(|r| r.get("found"))
                        .and_then(serde_json::Value::as_u64) == Some(0)
                        && definition.as_ref().and_then(|v| assistant_core::definitions::blocks::locate(&v["steps"], &node_id)).is_some_and(|s| s.step.pointer("/ask/choose").is_some());
                    Ok(NodeHistory {
                        node_id,
                        iteration: unsigned(row, 1)?,
                        duration_ms: optional_unsigned(row, 2)?,
                        usage,
                        decision,
                        failure,
                        nothing_found,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let outputs = tx
                .prepare("SELECT name,value,triggering_time FROM output WHERE run_id=?1 ORDER BY id")?
                .query_map([&id], |row| {
                    let value: Option<String> = row.get(1)?;
                    let value = match value {
                        Some(text) => serde_json::from_str(&text).map_err(|e| {
                            rusqlite::Error::FromSqlConversionFailure(1, Type::Text, Box::new(e))
                        })?,
                        None => serde_json::Value::Null,
                    };
                    Ok(RunOutput {
                        name: row.get(0)?,
                        value,
                        triggering_time: instant(row, 2)?
                            .ok_or_else(|| invalid(2, "missing triggering time"))?,
                        provenance,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let effects = tx
                .prepare("SELECT node_id,iteration,attempt,effect_class,state,incident_task_id,outcome IS ?2,outcome FROM effect WHERE run_id=?1 ORDER BY rowid")?
                .query_map([id.as_str(), TEXT_TRUNCATED], |row| {
                    Ok(RunEffect {
                        node_id: row.get(0)?,
                        iteration: unsigned(row, 1)?,
                        attempt: unsigned(row, 2)?,
                        class: row.get(3)?,
                        state: row.get(4)?,
                        incident_task_id: row.get(5)?,
                        text_truncated: row.get(6)?,
                        needed_rule: row.get::<_, Option<String>>(7)?.and_then(|outcome| outcome.strip_prefix(NEEDS_RULE).map(str::to_owned)),
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(Some(RunRecord {
                item,
                nodes,
                outputs,
                effects,
            }))
        })
    }
}

fn subscriptions(
    tx: &rusqlite::Transaction<'_>,
    workflow: &str,
) -> rusqlite::Result<Vec<(String, u64)>> {
    tx.prepare(
        "SELECT kind,kind_version FROM subscription WHERE workflow_id=?1 ORDER BY kind,kind_version",
    )?
    .query_map([workflow], |row| Ok((row.get(0)?, unsigned(row, 1)?)))?
    .collect()
}
