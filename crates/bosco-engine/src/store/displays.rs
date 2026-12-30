//! The displays the owner keeps: one row each, with what is shown and what makes a new one. The
//! scheduled task that asks one again is stored, and stopped, in the same transaction as its display.
#![allow(clippy::disallowed_macros)]

use bosco_core::api::display::Answer;
use bosco_core::api::web::{AnswerRef, KeptDisplay, RefreshFailure};
use rusqlite::{OptionalExtension, Row, Transaction, params};
use serde_json::Value;

use super::scheduled_tasks::{
    NewScheduledTaskRow, insert_scheduled_task, scheduled_task_of_display,
};
use super::views::instant;
use super::{Store, StoreError};

/// A display as it is stored when kept.
#[derive(Clone, Debug)]
pub(crate) struct NewKeptRow {
    pub id: String,
    pub name: String,
    pub place: String,
    pub mode: String,
    pub answer: Answer,
    pub recipe: Option<Value>,
    pub source: AnswerRef,
    pub at: i64,
    /// When its figures were read, which is before it was kept.
    pub read_at: i64,
}

/// Why a display was not kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Full {
    Displays,
    ScheduledTasks,
}

const COLUMNS: &str =
    "id,name,place,mode,answer,persona,conversation,call,created_at,read_at,failed_at,failure";

fn kept(tx: &Transaction<'_>, row: &Row<'_>) -> rusqlite::Result<KeptDisplay> {
    let id: String = row.get(0)?;
    let answer: String = row.get(4)?;
    // One damaged row used to fail the whole list, and Aujourd'hui with it (23 December 2026): it
    // is named instead, so that the owner can remove it.
    let answer: Option<Answer> = serde_json::from_str(&answer).ok();
    let failed: Option<i64> = row.get(10)?;
    let reason: Option<String> = row.get(11)?;
    Ok(KeptDisplay {
        scheduled_task: scheduled_task_of_display(tx, &id)?,
        id,
        name: row.get(1)?,
        place: row.get(2)?,
        mode: row.get(3)?,
        unreadable: answer.is_none(),
        answer: answer.unwrap_or_default(),
        source: AnswerRef {
            persona: row.get(5)?,
            conversation: row.get(6)?,
            call: row.get(7)?,
        },
        created_at: instant(row, 8)?.unwrap_or_default(),
        read_at: instant(row, 9)?.unwrap_or_default(),
        failure: failed.zip(reason).map(|(at, reason)| RefreshFailure {
            at: bosco_core::time::instant::text_or_empty(at),
            reason,
        }),
        refreshing: false,
    })
}

fn by_id(tx: &Transaction<'_>, id: &str) -> rusqlite::Result<Option<KeptDisplay>> {
    tx.query_row(
        &format!("SELECT {COLUMNS} FROM kept_display WHERE id=?1"),
        [id],
        |row| kept(tx, row),
    )
    .optional()
}

fn text(answer: &Answer) -> rusqlite::Result<String> {
    serde_json::to_string(answer).map_err(|_| rusqlite::Error::InvalidQuery)
}

impl Store {
    /// Keeps `row`, with the scheduled task that asks it again; nothing when either list is full.
    pub(crate) async fn keep_display(
        &self,
        row: NewKeptRow,
        scheduled_task: Option<NewScheduledTaskRow>,
        max_kept: i64,
        max_scheduled_tasks: i64,
    ) -> Result<Result<KeptDisplay, Full>, StoreError> {
        self.write(move |tx| {
            let count: i64 = tx.query_row("SELECT count(*) FROM kept_display", [], |r| r.get(0))?;
            if count >= max_kept {
                return Ok(Err(Full::Displays));
            }
            if let Some(scheduled_task) = &scheduled_task
                && insert_scheduled_task(tx, scheduled_task, max_scheduled_tasks)?.is_none()
            {
                return Ok(Err(Full::ScheduledTasks));
            }
            tx.execute(
                "INSERT INTO kept_display(id,name,place,mode,answer,recipe,persona,conversation,
                                          call,created_at,read_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
                params![
                    row.id,
                    row.name,
                    row.place,
                    row.mode,
                    text(&row.answer)?,
                    row.recipe.as_ref().map(Value::to_string),
                    row.source.persona,
                    row.source.conversation,
                    row.source.call,
                    row.at,
                    row.read_at
                ],
            )?;
            by_id(tx, &row.id)?
                .ok_or(rusqlite::Error::InvalidQuery)
                .map(Ok)
        })
        .await
    }

    /// Every kept display, in the order they were kept.
    pub(crate) fn kept_displays(&self) -> Result<Vec<KeptDisplay>, StoreError> {
        self.read(|tx| {
            tx.prepare(&format!(
                "SELECT {COLUMNS} FROM kept_display ORDER BY created_at, id"
            ))?
            .query_map([], |row| kept(tx, row))?
            .collect()
        })
    }

    /// A kept display with what makes a new one of it; none for a copy, or when it is damaged.
    pub(crate) fn kept_display(
        &self,
        id: &str,
    ) -> Result<Option<(KeptDisplay, Option<Value>)>, StoreError> {
        self.read(|tx| {
            let Some(display) = by_id(tx, id)? else {
                return Ok(None);
            };
            let recipe: Option<String> =
                tx.query_row("SELECT recipe FROM kept_display WHERE id=?1", [id], |r| {
                    r.get(0)
                })?;
            let recipe = recipe.and_then(|recipe| serde_json::from_str(&recipe).ok());
            Ok(Some((display, recipe)))
        })
    }

    pub(crate) async fn change_kept_display(
        &self,
        id: String,
        name: Option<String>,
        place: Option<String>,
    ) -> Result<Option<KeptDisplay>, StoreError> {
        self.write(move |tx| {
            tx.execute(
                "UPDATE kept_display SET name=coalesce(?2,name), place=coalesce(?3,place) WHERE id=?1",
                params![id, name, place],
            )?;
            by_id(tx, &id)
        })
        .await
    }

    /// Removes a kept display and stops what asks it again; whether there was one.
    pub(crate) async fn remove_kept_display(&self, id: String) -> Result<bool, StoreError> {
        self.write(move |tx| {
            tx.execute(
                "UPDATE scheduled_task SET state='stopped', next_due=NULL 
                 WHERE state='active' AND id IN (SELECT scheduled_task_id FROM scheduled_task_display WHERE display_id=?1)",
                [&id],
            )?;
            Ok(tx.execute("DELETE FROM kept_display WHERE id=?1", [&id])? > 0)
        })
        .await
    }

    /// Replaces what a kept display shows, whole: figures and words of one reading. Nothing when it
    /// was removed meanwhile.
    pub(crate) async fn refresh_kept_display(
        &self,
        id: String,
        answer: Answer,
        at: i64,
    ) -> Result<Option<KeptDisplay>, StoreError> {
        self.write(move |tx| {
            tx.execute(
                "UPDATE kept_display SET answer=?2, read_at=?3, failed_at=NULL, failure=NULL WHERE id=?1",
                params![id, text(&answer)?, at],
            )?;
            by_id(tx, &id)
        })
        .await
    }

    pub(crate) async fn kept_display_failed(
        &self,
        id: String,
        reason: String,
        at: i64,
    ) -> Result<(), StoreError> {
        self.write(move |tx| {
            tx.execute(
                "UPDATE kept_display SET failed_at=?2, failure=?3 WHERE id=?1",
                params![id, at, reason],
            )?;
            Ok(())
        })
        .await
    }
}
