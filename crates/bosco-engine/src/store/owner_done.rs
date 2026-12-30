//! The admission of the owner finishing an ordinary task, inside the task write that finishes it,
//! for the workflows whose approved version names that task at the revision it left.
//!
//! With no eligible workflow it writes nothing and the write is exactly what it was. With one or
//! more, one event and one run per eligible workflow are stored with the task's new revision, or
//! the whole write is rolled back: a task is never left done without the wakes it owed.
#![allow(clippy::disallowed_macros)]

use bosco_core::api::web::TaskItem;
use bosco_core::kanban::TaskState;
use rusqlite::{Transaction, params};

use super::admission::store_for;
use super::views::occurred_text;
use crate::owner_done::{KIND, KIND_VERSION};

/// The workflows, each with its active version, the owner's finishing of `task`, to do at `before`, wakes now: enabled at an
/// active version whose one subscription is `kanban.owner_done@1` naming that task at that
/// revision, with their persona not paused and the workflow not paused by the owner. A disabled
/// workflow, a paused persona or a paused workflow is not woken and gets no held run: the
/// transition it missed is not replayed later. A stored definition that is not JSON is never
/// read past `json_valid` (SQLite's CASE is lazy), so a legacy row cannot fail the owner's task
/// write.
fn eligible(
    tx: &Transaction<'_>,
    task: &str,
    before: i64,
    now: i64,
) -> rusqlite::Result<Vec<(String, i64)>> {
    let mut statement = tx.prepare(
        "SELECT w.id, w.active_version FROM workflow w
           JOIN subscription s ON s.workflow_id=w.id AND s.kind=?1 AND s.kind_version=?2
           JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=w.id AND v.version=w.active_version
           LEFT JOIN persona p ON p.id=w.persona_id
         WHERE w.state='enabled' AND (p.state IS NULL OR p.state<>'paused')
           AND CASE WHEN json_valid(v.definition) THEN
                 json_array_length(v.definition,'$.subscribe')=1
                 AND json_extract(v.definition,'$.subscribe[0].event')=?1 || '@' || ?2
                 AND json_extract(v.definition,'$.subscribe[0].task_id')=?3
                 AND json_type(v.definition,'$.subscribe[0].revision')='integer'
                 AND json_extract(v.definition,'$.subscribe[0].revision')=?4
               END
         ORDER BY w.id",
    )?;
    let candidates: Vec<(String, i64)> = statement
        .query_map(params![KIND, KIND_VERSION, task, before], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    drop(statement);
    let mut eligible = Vec::with_capacity(candidates.len());
    for (workflow, version) in candidates {
        if super::pause::paused(tx, &workflow)? {
            continue;
        }
        if super::limits::stopped_by_cap(tx, &workflow, now)? {
            continue;
        }
        eligible.push((workflow, version));
    }
    Ok(eligible)
}

/// Admits the owner's move of ordinary task `task` from to do to done at `now`, from revision
/// it holds to the next, in `tx`, the task write's own transaction, for every workflow it is owed
/// to; any other move (another kind, another state, another target) admits nothing.
pub(super) fn wake_on_owner_done(
    tx: &Transaction<'_>,
    now: i64,
    task: &TaskItem,
    target: TaskState,
) -> rusqlite::Result<()> {
    if task.kind != "task" || task.state != "todo" || target != TaskState::Done {
        return Ok(());
    }
    let before = i64::try_from(task.revision).map_err(|_| rusqlite::Error::InvalidQuery)?;
    let workflows = eligible(tx, &task.id, before, now)?;
    if workflows.is_empty() {
        return Ok(());
    }
    let event = crate::owner_done::event(&task.id, task.revision + 1, occurred_text(now)?);
    store_for(tx, &event, now, &workflows)?;
    Ok(())
}
