//! Read-only projections of tasks and cards as the web API shows them. Each page is one short
//! read transaction, and its watermark is the change log's highest sequence in that snapshot.
#![allow(clippy::disallowed_macros)]

use super::{Store, StoreError};
use assistant_api::web::{
    CardItem, CardSubject, NoticeTasks, Page, Party, Provenance, TaskAgent, TaskDependencyItem,
    TaskDetail, TaskItem,
};
use rusqlite::{OptionalExtension, Row, Transaction, params, types::Type};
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

/// Validated card list filters.
#[derive(Clone, Debug, Default)]
pub(crate) struct CardFilter {
    pub(crate) state: Option<String>,
    pub(crate) after: Option<i64>,
    pub(crate) limit: u32,
}

// The creation sequence is the row id. Tasks and cards are never deleted, and the store never
// runs a plain VACUUM (only incremental vacuum and VACUUM INTO a backup), the one operation that
// may renumber row ids of a table keyed by text; a renumbering would reorder pages.
const TASK_COLUMNS: &str = "rowid,id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,creator_id,parent_id,due_at,expires_at,source_label,revision,required_rights,evidence,data,result,waiting_for,block_reason,wake_reason,EXISTS(SELECT 1 FROM task_external_text x WHERE x.task_id=task.id),EXISTS(SELECT 1 FROM waiting_task_key WHERE task_id=task.id),lock_owner,EXISTS(SELECT 1 FROM task_auto_start a WHERE a.task_id=task.id),last_lock_generation,EXISTS(SELECT 1 FROM task_result_request r WHERE r.task_id=task.id)";
const CARD_COLUMNS: &str = "card.rowid,card.id,card.state,card.change_id,card.run_id,card.node_id,card.iteration,card.request,card.options,card.urgent,card.binding,card.created_at,card.expires_at,card.answered_at,card.answer,card.surface,card.replaced_by,w.reason,d.target_kind,d.target_id,d.proposed_version,d.base_version,d.proposed_hash,v.content_hash,v.definition,bv.definition,EXISTS(SELECT 1 FROM workflow r WHERE d.target_kind='workflow' AND r.id=d.target_id AND r.state='disabled')";
/// A change card's change and the version it proposes, joined on that exact version; the base
/// version's definition is joined for a modification's card.
const CARD_FROM: &str = "card
     LEFT JOIN card_withdrawal w ON w.card_id=card.id
     LEFT JOIN definition_change d ON d.id=card.change_id
     LEFT JOIN definition_version v ON v.target_kind=d.target_kind AND v.target_id=d.target_id
          AND v.version=d.proposed_version
     LEFT JOIN definition_version bv ON bv.target_kind=d.target_kind AND bv.target_id=d.target_id
          AND bv.version=d.base_version";

/// A change card's change as stored; the engine renders it ([`CardRecord`]).
#[derive(Clone, Debug)]
pub(crate) struct StoredChange {
    pub(crate) target_kind: String,
    pub(crate) target_id: String,
    pub(crate) version: i64,
    pub(crate) base_version: Option<i64>,
    pub(crate) proposed_hash: String,
    pub(crate) stored_hash: String,
    pub(crate) definition: String,
    /// The active version's definition at proposal time, for a modification.
    pub(crate) base_definition: Option<String>,
    /// Whether the workflow the card changes is retired now.
    pub(crate) target_retired: bool,
}

/// A card as stored, with its change for a change card.
#[derive(Clone, Debug)]
pub(crate) struct CardRecord {
    pub(crate) item: CardItem,
    pub(crate) change: Option<StoredChange>,
}

/// Terminal tasks a Telegram notification may tell the owner about, before any already-announced
/// key is dropped: the board started the last attempt, the creation asked for the result on
/// Telegram, or the task was entrusted to an outside agent.
const NOTICEABLE: &str = "state IN ('done','blocked','failure','cancelled')
    AND (EXISTS(SELECT 1 FROM json_each(task.evidence) entry
                WHERE entry.value = 'start:board:' || task.last_lock_generation)
         OR EXISTS(SELECT 1 FROM task_result_request r WHERE r.task_id=task.id)
         OR EXISTS(SELECT 1 FROM task_agent g WHERE g.task_id=task.id))";

impl Store {
    /// Terminal tasks a Telegram notification may tell the owner about: those [`NOTICEABLE`],
    /// newest created first, at most `limit`, each with the lock generation of its last attempt,
    /// and every attempt key the page covers (`task-end:<id>:<generation>` and its sibling)
    /// whether or not it was already announced.
    ///
    /// `announced` holds the keys the channel already said. They are filtered inside the query,
    /// before the limit, so a task that ends after fifty newer ones were announced is still read;
    /// filtering them afterwards left it out of the page and the owner was told nothing (measured
    /// 2026-12-26). The covered keys come back too because the channel keeps an announced key
    /// while its event is still in the page: dropped, the event would be announced again.
    ///
    /// The table records no ended instant, so creation order is the only available order.
    pub(crate) fn terminal_notice_tasks(
        &self,
        limit: u32,
        announced: &[String],
    ) -> Result<NoticeTasks, StoreError> {
        let said = serde_json::Value::from(announced).to_string();
        self.read(move |tx| {
            let limit = i64::from(limit);
            let mut items = tx
                .prepare(&format!(
                    "SELECT {TASK_COLUMNS} FROM task
                     WHERE {NOTICEABLE}
                       AND NOT EXISTS(SELECT 1 FROM json_each(?2) said
                                      WHERE said.value = 'task-end:' || task.id || ':' || task.last_lock_generation
                                         OR said.value = 'task-result:' || task.id || ':' || task.last_lock_generation)
                     ORDER BY rowid DESC LIMIT ?1"
                ))?
                .query_map(params![limit, said], |row| {
                    let generation = u64::try_from(row.get::<_, i64>(27)?)
                        .map_err(|_| invalid(27, "negative lock generation"))?;
                    Ok((task_item(row)?, generation))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (item, _) in &mut items {
                relate(tx, item)?;
            }
            let covered = tx
                .prepare(&format!(
                    "SELECT id,last_lock_generation FROM task
                     WHERE {NOTICEABLE} ORDER BY rowid DESC LIMIT ?1"
                ))?
                .query_map([limit], |row| {
                    let id: String = row.get(0)?;
                    let generation = u64::try_from(row.get::<_, i64>(1)?)
                        .map_err(|_| invalid(1, "negative lock generation"))?;
                    Ok([
                        format!("task-end:{id}:{generation}"),
                        format!("task-result:{id}:{generation}"),
                    ])
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok((items, covered.into_iter().flatten().collect()))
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
                            required_rights: strings(row, 16)?,
                            evidence: strings(row, 17)?,
                            data: optional_json(row, 18)?,
                            result: optional_json(row, 19)?,
                            waiting_for: optional_json(row, 20)?,
                            block_reason: row.get(21)?,
                            wake_reason: row.get(22)?,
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

    pub(crate) fn card_page(&self, filter: CardFilter) -> Result<Page<CardRecord>, StoreError> {
        self.read(move |tx| {
            let rows = tx
                .prepare(&format!(
                    "SELECT {CARD_COLUMNS} FROM {CARD_FROM}
                     WHERE (?1 IS NULL OR card.state=?1) AND (?2 IS NULL OR card.rowid<?2)
                     ORDER BY card.rowid DESC LIMIT ?3"
                ))?
                .query_map(
                    params![filter.state, filter.after, i64::from(filter.limit) + 1],
                    |row| Ok((row.get::<_, i64>(0)?, card_item(row)?)),
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            page(tx, rows, filter.limit)
        })
    }

    pub(crate) fn card_detail(&self, id: String) -> Result<Option<CardRecord>, StoreError> {
        self.read(move |tx| card_record(tx, &id))
    }
}

/// Card `id` as `tx` sees it: a writer reads the card it just wrote in the same transaction.
pub(super) fn card_record(tx: &Transaction<'_>, id: &str) -> rusqlite::Result<Option<CardRecord>> {
    tx.query_row(
        &format!("SELECT {CARD_COLUMNS} FROM {CARD_FROM} WHERE card.id=?1"),
        [id],
        card_item,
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

/// Milliseconds since the epoch as RFC 3339 in UTC.
/// One stored Unix-millisecond instant as RFC 3339, for a body that shows when something happened.
pub(crate) fn instant_text(ms: i64) -> String {
    time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
        .ok()
        .and_then(|instant| {
            instant
                .format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .unwrap_or_default()
}

pub(super) fn instant(row: &Row<'_>, column: usize) -> rusqlite::Result<Option<String>> {
    row.get::<_, Option<i64>>(column)?
        .map(|ms| {
            time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
                .ok()
                .and_then(|t| {
                    t.format(&time::format_description::well_known::Rfc3339)
                        .ok()
                })
                .ok_or_else(|| invalid(column, "instant out of range"))
        })
        .transpose()
}

fn json(row: &Row<'_>, column: usize) -> rusqlite::Result<serde_json::Value> {
    serde_json::from_str(&row.get::<_, String>(column)?)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(column, Type::Text, Box::new(e)))
}

fn strings(row: &Row<'_>, column: usize) -> rusqlite::Result<Vec<String>> {
    serde_json::from_str(&row.get::<_, String>(column)?)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(column, Type::Text, Box::new(e)))
}

fn optional_json(row: &Row<'_>, column: usize) -> rusqlite::Result<Option<serde_json::Value>> {
    row.get::<_, Option<String>>(column)?
        .map(|text| {
            serde_json::from_str(&text).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(column, Type::Text, Box::new(e))
            })
        })
        .transpose()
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

/// The tasks `task_id` waits for, at most [`assistant_core::kanban::MAX_DEPENDENCIES`], in id
/// order with each predecessor's current state.
fn dependencies(tx: &Transaction<'_>, task_id: &str) -> rusqlite::Result<Vec<TaskDependencyItem>> {
    let limit = i64::try_from(assistant_core::kanban::MAX_DEPENDENCIES)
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
    let creator_kind: String = row.get(9)?;
    let external: bool = row.get(23)?;
    let provenance = match creator_kind.as_str() {
        // Text taken from an event is outside text, whoever wrote the task.
        _ if external => Provenance::External,
        "owner" => Provenance::Owner,
        "persona" => Provenance::Persona,
        // Workflows and the engine's own incident writers.
        _ => Provenance::Workflow,
    };
    let revision: i64 = row.get(15)?;
    let kind: String = row.get(4)?;
    let state: String = row.get(6)?;
    let task_waiting = kind == "task" && state == "waiting";
    let stored_wait = if task_waiting {
        row.get::<_, Option<String>>(20)?
            .and_then(|text| serde_json::from_str(&text).ok())
    } else {
        None
    };
    let wait_reason = if task_waiting && !row.get::<_, bool>(24)? {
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
        row.get::<_, Option<String>>(25)?
            .as_deref()
            .and_then(crate::store::kanban::started_by)
            .map(str::to_owned)
    } else {
        None
    };
    let last_generation = u64::try_from(row.get::<_, i64>(27)?)
        .map_err(|_| invalid(27, "negative lock generation"))?;
    let board_mark = format!("start:board:{last_generation}");
    let board_start = strings(row, 17)?
        .contains(&board_mark)
        .then_some(last_generation);
    Ok(TaskItem {
        id: row.get(1)?,
        title: row.get(2)?,
        description: row.get(3)?,
        kind,
        category: row.get(5)?,
        state,
        assignee: Party {
            kind: row.get(7)?,
            id: row.get(8)?,
        },
        creator: Party {
            kind: creator_kind,
            id: row.get(10)?,
        },
        parent_id: row.get(11)?,
        due_at: instant(row, 12)?,
        expires_at: instant(row, 13)?,
        source_label: row.get(14)?,
        wait_reason,
        waiting_pairs,
        provenance,
        started_by,
        board_start,
        auto_start: row.get(26)?,
        result_request: row.get(28)?,
        after: Vec::new(),
        agent: None,
        revision: u64::try_from(revision).map_err(|_| invalid(15, "negative revision"))?,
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

fn card_item(row: &Row<'_>) -> rusqlite::Result<CardRecord> {
    let change_id: Option<String> = row.get(3)?;
    let subject = match change_id {
        Some(change_id) => CardSubject::Change { change_id },
        None => {
            let iteration: i64 = row.get(6)?;
            CardSubject::Step {
                run_id: row.get(4)?,
                node_id: row.get(5)?,
                iteration: u64::try_from(iteration)
                    .map_err(|_| invalid(6, "negative iteration"))?,
            }
        }
    };
    let change = match row.get::<_, Option<String>>(18)? {
        Some(target_kind) => Some(StoredChange {
            target_kind,
            target_id: row.get(19)?,
            version: row.get(20)?,
            base_version: row.get(21)?,
            proposed_hash: row.get(22)?,
            stored_hash: row.get(23)?,
            definition: row.get(24)?,
            base_definition: row.get(25)?,
            target_retired: row.get(26)?,
        }),
        None => None,
    };
    let item = CardItem {
        id: row.get(1)?,
        state: row.get(2)?,
        subject,
        request: json(row, 7)?,
        options: strings(row, 8)?,
        urgent: row.get::<_, i64>(9)? != 0,
        binding: row.get(10)?,
        created_at: instant(row, 11)?.ok_or_else(|| invalid(11, "missing creation"))?,
        expires_at: instant(row, 12)?.ok_or_else(|| invalid(12, "missing deadline"))?,
        answered_at: instant(row, 13)?,
        answer: row.get(14)?,
        surface: row.get(15)?,
        replaced_by: row.get(16)?,
        withdrawal: row.get(17)?,
        change: None,
        display: None,
    };
    Ok(CardRecord { item, change })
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
                    "INSERT INTO change_log(entity_type,revision,projection) VALUES ('task',1,'{}'),('card',1,'{}');",
                )
            })
            .await
            .unwrap();
        assert_eq!(store.task_page(filter()).unwrap().watermark, 2);
        let cards = store
            .card_page(CardFilter {
                limit: 50,
                ..CardFilter::default()
            })
            .unwrap();
        assert_eq!(cards.watermark, 2);
    }
}
