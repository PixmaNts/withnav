//! Read-only projections of tasks and questions as the web API shows them. Each page is one short
//! read transaction, and its watermark is the change log's highest sequence in that snapshot.
#![allow(clippy::disallowed_macros)]

use super::{Store, StoreError};
use bosco_core::api::web::{
    Page, Party, Provenance, RunQuestion, RunQuestionSubject, TaskAgent, TaskDependencyItem,
    TaskDetail, TaskItem,
};
use bosco_core::time::instant;
use rusqlite::{OptionalExtension, Row, RowIndex, Transaction, params, types::Type};
use std::collections::BTreeMap;

/// Validated task list filters. `after` is the creation sequence of the last item already read.
#[derive(Clone, Debug, Default)]
pub(crate) struct TaskFilter {
    pub(crate) state: Option<String>,
    /// Assignee kind, with the persona id for `persona`.
    pub(crate) assignee: Option<(String, Option<String>)>,
    pub(crate) category: Option<String>,
    pub(crate) after: Option<i64>,
    pub(crate) limit: u32,
}

/// Validated question list filters.
#[derive(Clone, Debug, Default)]
pub(crate) struct QuestionFilter {
    pub(crate) state: Option<String>,
    pub(crate) after: Option<i64>,
    pub(crate) limit: u32,
}

// The creation sequence is the row id. Tasks and questions are never deleted, and the store never
// runs a plain VACUUM (only incremental vacuum and VACUUM INTO a backup), the one operation that
// may renumber row ids of a table keyed by text; a renumbering would reorder pages.
const TASK_COLUMNS: &str =
    "rowid,id,title,description,kind,category,state,assignee_kind,assignee_id,
    creator_kind,creator_id,due_at,source_label,revision,evidence,data,result,waiting_for,
    block_reason,lock_owner,last_lock_generation,
    EXISTS(SELECT 1 FROM task_external_text x WHERE x.task_id=task.id) AS external,
    EXISTS(SELECT 1 FROM waiting_task_key WHERE task_id=task.id) AS indexed,
    EXISTS(SELECT 1 FROM task_auto_start a WHERE a.task_id=task.id) AS auto_start,
    EXISTS(SELECT 1 FROM task_result_request r WHERE r.task_id=task.id) AS result_request,
    EXISTS(SELECT 1 FROM delegation_attempt a
           JOIN delegation_attempt_call c ON c.task_id=a.task_id AND c.generation=a.generation
           WHERE a.task_id=task.id AND a.outcome<>'completed'
             AND a.generation=(SELECT max(generation) FROM delegation_attempt l WHERE l.task_id=task.id)
             AND c.read_only=0 AND c.outcome IS NOT 'not_started') AS may_have_sent";
const QUESTION_COLUMNS: &str = "run_question.rowid,run_question.id,run_question.state,run_question.run_id,run_question.node_id,run_question.iteration,run_question.request,run_question.options,run_question.binding,run_question.created_at,run_question.expires_at,run_question.answered_at,run_question.answer,run_question.client,w.reason";
const QUESTION_FROM: &str =
    "run_question LEFT JOIN run_question_withdrawal w ON w.question_id=run_question.id";

/// Terminal tasks whose creation asked for their result on Telegram.
const ASKED: &str = "state IN ('done','blocked','failure','cancelled')
    AND EXISTS(SELECT 1 FROM task_result_request r WHERE r.task_id=task.id)";

impl Store {
    /// The [`ASKED`] tasks the channel looks at: the `limit` newest created and the `limit` whose
    /// last attempt ended last, newest created first, each with the lock generation of that
    /// attempt. Creation order alone missed a task that ends long after `limit` newer ones. A
    /// start that failed before its conversation opened dates no end: only its creation counts.
    ///
    /// The page does not depend on what was already sent. The channel forgets its oldest keys, so
    /// a page that skipped the sent tasks would reach the forgotten ones and send them again, at
    /// every poll (seen past 250 ended tasks on 2026-12-26).
    pub(crate) fn asked_results(&self, limit: u32) -> Result<Vec<(TaskItem, u64)>, StoreError> {
        self.read(move |tx| {
            // The attempts are sorted before their tasks are read (`LIMIT -1` keeps SQLite from
            // merging the two), so the scan stops at the page instead of reading every task.
            let mut items = tx
                .prepare(&format!(
                    "SELECT {TASK_COLUMNS} FROM task
                     WHERE rowid IN (SELECT rowid FROM task WHERE {ASKED}
                                     ORDER BY rowid DESC LIMIT ?1)
                        OR rowid IN (SELECT task.rowid
                                     FROM (SELECT rowid AS started,task_id,generation,ended_at
                                           FROM delegation_attempt WHERE ended_at IS NOT NULL
                                           ORDER BY ended_at DESC,rowid DESC LIMIT -1) attempt
                                     CROSS JOIN task ON task.id=attempt.task_id
                                       AND task.last_lock_generation=attempt.generation
                                     WHERE {ASKED}
                                     ORDER BY attempt.ended_at DESC,attempt.started DESC LIMIT ?1)
                     ORDER BY rowid DESC"
                ))?
                .query_map([i64::from(limit)], |row| {
                    Ok((task_item(row)?, unsigned(row, "last_lock_generation")?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (item, _) in &mut items {
                relate(tx, item)?;
            }
            Ok(items)
        })
    }

    pub(crate) fn task_page(&self, filter: TaskFilter) -> Result<Page<TaskItem>, StoreError> {
        self.read(move |tx| {
            let (assignee_kind, assignee_id) = filter.assignee.clone().unzip();
            let mut rows = tx
                .prepare(&format!(
                    "SELECT {TASK_COLUMNS} FROM task
                     WHERE (?1 IS NULL OR state=?1)
                       AND (?2 IS NULL OR (assignee_kind=?2 AND assignee_id IS ?3))
                       AND (?4 IS NULL OR category=?4)
                       AND (?5 IS NULL OR rowid<?5)
                     ORDER BY rowid DESC LIMIT ?6"
                ))?
                .query_map(
                    params![
                        filter.state,
                        assignee_kind,
                        assignee_id.flatten(),
                        filter.category,
                        filter.after,
                        i64::from(filter.limit) + 1
                    ],
                    |row| Ok((row.get::<_, i64>(0)?, task_item(row)?)),
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (_, item) in &mut rows {
                relate(tx, item)?;
            }
            page(tx, rows, filter.limit)
        })
    }

    pub(crate) fn task_detail(&self, id: String) -> Result<Option<TaskDetail>, StoreError> {
        self.read(move |tx| {
            let mut detail = tx
                .query_row(
                    &format!("SELECT {TASK_COLUMNS} FROM task WHERE id=?1"),
                    [&id],
                    |row| {
                        Ok(TaskDetail {
                            item: task_item(row)?,
                            evidence: strings(row, "evidence")?,
                            data: optional_json(row, "data")?,
                            result: optional_json(row, "result")?,
                            waiting_for: optional_json(row, "waiting_for")?,
                            block_reason: row.get("block_reason")?,
                            interruption: None,
                        })
                    },
                )
                .optional()?;
            if let Some(detail) = &mut detail {
                relate(tx, &mut detail.item)?;
                detail.interruption = super::kanban::task_interruption(tx, &detail.item.id)?;
            }
            Ok(detail)
        })
    }

    pub(crate) fn question_page(
        &self,
        filter: QuestionFilter,
    ) -> Result<Page<RunQuestion>, StoreError> {
        self.read(move |tx| {
            let rows = tx
                .prepare(&format!(
                    "SELECT {QUESTION_COLUMNS} FROM {QUESTION_FROM}
                     WHERE (?1 IS NULL OR run_question.state=?1) AND (?2 IS NULL OR run_question.rowid<?2)
                     ORDER BY run_question.rowid DESC LIMIT ?3"
                ))?
                .query_map(
                    params![filter.state, filter.after, i64::from(filter.limit) + 1],
                    |row| Ok((row.get::<_, i64>(0)?, question_item(row)?)),
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            page(tx, rows, filter.limit)
        })
    }

    pub(crate) fn question_detail(&self, id: String) -> Result<Option<RunQuestion>, StoreError> {
        self.read(move |tx| question_by_id(tx, &id))
    }
}

/// Question `id` as `tx` sees it: a writer reads the question it just wrote in the same transaction.
pub(super) fn question_by_id(
    tx: &Transaction<'_>,
    id: &str,
) -> rusqlite::Result<Option<RunQuestion>> {
    tx.query_row(
        &format!("SELECT {QUESTION_COLUMNS} FROM {QUESTION_FROM} WHERE run_question.id=?1"),
        [id],
        question_item,
    )
    .optional()
}

pub(super) fn page<T>(
    tx: &Transaction<'_>,
    mut rows: Vec<(i64, T)>,
    limit: u32,
) -> rusqlite::Result<Page<T>> {
    let watermark: i64 = tx.query_row(
        "SELECT COALESCE(MAX(sequence),0) FROM change_log",
        [],
        |r| r.get(0),
    )?;
    let more = rows.len() > limit as usize;
    rows.truncate(limit as usize);
    let next_cursor = more
        .then(|| rows.last().map(|(sequence, _)| sequence.to_string()))
        .flatten();
    Ok(Page {
        items: rows.into_iter().map(|(_, item)| item).collect(),
        next_cursor,
        watermark: u64::try_from(watermark)
            .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(0, watermark))?,
    })
}

pub(super) fn invalid(column: usize, message: &str) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(column, Type::Text, message.into())
}

/// The `occurred` of an event admitted at `now`.
pub(super) fn occurred_text(now: i64) -> rusqlite::Result<String> {
    instant::text(now).ok_or(rusqlite::Error::InvalidQuery)
}

/// A revision or generation column, never negative.
fn unsigned(row: &Row<'_>, column: &str) -> rusqlite::Result<u64> {
    u64::try_from(row.get::<_, i64>(column)?).map_err(|_| invalid(0, "negative counter"))
}

pub(super) fn instant(row: &Row<'_>, column: impl RowIndex) -> rusqlite::Result<Option<String>> {
    row.get::<_, Option<i64>>(column)?
        .map(|ms| instant::text(ms).ok_or_else(|| invalid(0, "instant out of range")))
        .transpose()
}

fn json(row: &Row<'_>, column: usize) -> rusqlite::Result<serde_json::Value> {
    serde_json::from_str(&row.get::<_, String>(column)?)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(column, Type::Text, Box::new(e)))
}

fn strings(row: &Row<'_>, column: impl RowIndex) -> rusqlite::Result<Vec<String>> {
    serde_json::from_str(&row.get::<_, String>(column)?)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, Type::Text, Box::new(e)))
}

fn optional_json(row: &Row<'_>, column: &str) -> rusqlite::Result<Option<serde_json::Value>> {
    row.get::<_, Option<String>>(column)?
        .map(|text| {
            serde_json::from_str(&text)
                .map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, Type::Text, Box::new(e)))
        })
        .transpose()
}

/// Task `id` as `tx` sees it, so that a write decides on what it is about to change.
pub(super) fn task_by_id(tx: &Transaction<'_>, id: &str) -> rusqlite::Result<Option<TaskItem>> {
    let mut item = tx
        .query_row(
            &format!("SELECT {TASK_COLUMNS} FROM task WHERE id=?1"),
            [id],
            task_item,
        )
        .optional()?;
    if let Some(item) = &mut item {
        relate(tx, item)?;
    }
    Ok(item)
}

/// Fills what of a task lives in other tables: what it waits for and whom it was given to.
fn relate(tx: &Transaction<'_>, item: &mut TaskItem) -> rusqlite::Result<()> {
    item.after = dependencies(tx, &item.id)?;
    item.agent = tx
        .query_row(
            "SELECT agent_id,agent_name,mode_wanted,mode_real,version FROM task_agent
             WHERE task_id=?1",
            [&item.id],
            |r| {
                Ok(TaskAgent {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    mode_wanted: r.get(2)?,
                    mode: r.get(3)?,
                    version: r.get(4)?,
                })
            },
        )
        .optional()?;
    Ok(())
}

/// The tasks `task_id` waits for, at most [`bosco_core::kanban::MAX_DEPENDENCIES`], in id
/// order with each predecessor's current state.
fn dependencies(tx: &Transaction<'_>, task_id: &str) -> rusqlite::Result<Vec<TaskDependencyItem>> {
    let limit = i64::try_from(bosco_core::kanban::MAX_DEPENDENCIES)
        .map_err(|_| rusqlite::Error::InvalidQuery)?;
    tx.prepare(
        "SELECT p.id, p.title, p.state FROM task_dependency d
         JOIN task p ON p.id=d.depends_on
         WHERE d.task_id=?1 ORDER BY p.id LIMIT ?2",
    )?
    .query_map(params![task_id, limit], |row| {
        Ok(TaskDependencyItem {
            id: row.get(0)?,
            title: row.get(1)?,
            state: row.get(2)?,
        })
    })?
    .collect()
}

fn task_item(row: &Row<'_>) -> rusqlite::Result<TaskItem> {
    let creator_kind: String = row.get("creator_kind")?;
    let external: bool = row.get("external")?;
    let provenance = match creator_kind.as_str() {
        // Text taken from an event is outside text, whoever wrote the task.
        _ if external => Provenance::External,
        "owner" => Provenance::Owner,
        "persona" => Provenance::Persona,
        // Workflows and the engine's own incident writers.
        _ => Provenance::Workflow,
    };
    let kind: String = row.get("kind")?;
    let state: String = row.get("state")?;
    let task_waiting = kind == "task" && state == "waiting";
    let stored_wait = if task_waiting {
        row.get::<_, Option<String>>("waiting_for")?
            .and_then(|text| serde_json::from_str(&text).ok())
    } else {
        None
    };
    let wait_reason = if task_waiting && !row.get::<_, bool>("indexed")? {
        stored_wait
            .as_ref()
            .and_then(|marker| crate::kanban::owner_wait_reason(marker).map(str::to_owned))
    } else {
        None
    };
    let waiting_pairs = if task_waiting {
        stored_wait.as_ref().and_then(structured_wait)
    } else {
        None
    };
    let started_by = if state == "running" {
        row.get::<_, Option<String>>("lock_owner")?
            .as_deref()
            .and_then(crate::store::kanban::started_by)
            .map(str::to_owned)
    } else {
        None
    };
    let last_generation = unsigned(row, "last_lock_generation")?;
    let board_mark = format!("start:board:{last_generation}");
    let board_start = strings(row, "evidence")?
        .contains(&board_mark)
        .then_some(last_generation);
    Ok(TaskItem {
        id: row.get("id")?,
        title: row.get("title")?,
        description: row.get("description")?,
        kind,
        category: row.get("category")?,
        state,
        assignee: Party {
            kind: row.get("assignee_kind")?,
            id: row.get("assignee_id")?,
        },
        creator: Party {
            kind: creator_kind,
            id: row.get("creator_id")?,
        },
        due_at: instant(row, "due_at")?,
        source_label: row.get("source_label")?,
        wait_reason,
        waiting_pairs,
        provenance,
        started_by,
        board_start,
        auto_start: row.get("auto_start")?,
        result_request: row.get("result_request")?,
        after: Vec::new(),
        agent: None,
        may_have_sent: row.get("may_have_sent")?,
        revision: unsigned(row, "revision")?,
    })
}

/// The structured pairs of a workflow wait, when `value` is an object whose values are all text
/// and is not the owner's manual wait marker.
fn structured_wait(value: &serde_json::Value) -> Option<BTreeMap<String, String>> {
    if crate::kanban::owner_wait_reason(value).is_some() {
        return None;
    }
    value
        .as_object()?
        .iter()
        .map(|(key, value)| Some((key.clone(), value.as_str()?.to_owned())))
        .collect()
}

fn question_item(row: &Row<'_>) -> rusqlite::Result<RunQuestion> {
    let iteration: i64 = row.get(5)?;
    Ok(RunQuestion {
        id: row.get(1)?,
        state: row.get(2)?,
        subject: RunQuestionSubject::Step {
            run_id: row.get(3)?,
            node_id: row.get(4)?,
            iteration: u64::try_from(iteration).map_err(|_| invalid(5, "negative iteration"))?,
        },
        request: json(row, 6)?,
        options: strings(row, 7)?,
        binding: row.get(8)?,
        created_at: instant(row, 9)?.ok_or_else(|| invalid(9, "missing creation"))?,
        expires_at: instant(row, 10)?.ok_or_else(|| invalid(10, "missing deadline"))?,
        answered_at: instant(row, 11)?,
        answer: row.get(12)?,
        client: row.get(13)?,
        withdrawal: row.get(14)?,
        display: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn each_page_carries_the_change_log_watermark_of_its_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("engine.db")).unwrap();
        let filter = || TaskFilter {
            limit: 50,
            ..TaskFilter::default()
        };
        assert_eq!(store.task_page(filter()).unwrap().watermark, 0);
        store
            .write(|tx| {
                tx.execute_batch(
                    "INSERT INTO change_log(entity_type,revision,projection) VALUES ('task',1,'{}'),('question',1,'{}');",
                )
            })
            .await
            .unwrap();
        assert_eq!(store.task_page(filter()).unwrap().watermark, 2);
        let questions = store
            .question_page(QuestionFilter {
                limit: 50,
                ..QuestionFilter::default()
            })
            .unwrap();
        assert_eq!(questions.watermark, 2);
    }
}
