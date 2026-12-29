//! The writes of a task: incidents, a find step's read, the owner's change and a workflow's move.
//! Each reads, decides and writes in one transaction.
#![allow(clippy::disallowed_macros)]

use super::owner_done::{OwnerDoneTrigger, wake_on_owner_done};
use super::{Store, StoreError};
use crate::kanban::{
    ASK_AGAIN, OwnerChange, OwnerOutcome, TaskFields, TaskFind, TaskStepUpdate, TaskUpdateRefusal,
};
use bosco_core::api::web::TaskItem;
use bosco_core::kanban::{Assignee, TaskState, workflow_may_move};
use rusqlite::{OptionalExtension, Transaction, params};

/// What the owner reads when a failed persona task is put back to todo instead of being
/// relaunched: it may already have called an outside tool.
const RELAUNCH_NOT_REOPEN: &str = "une tâche échouée d’un persona se relance, elle ne redevient pas « à faire » : utilisez « Relancer ».";
const BUSY: &str = "a running or waiting task belongs to its session or to the event it waits on";

/// A task the engine opens on its own to report what needs attention.
pub(super) struct Incident<'a> {
    pub id: &'a str,
    /// `watchdog`, `effect_recovery` or `workflow_failure`.
    pub creator: &'a str,
    /// The persona it is assigned to; `None` for the owner.
    pub persona: Option<&'a str>,
    pub category: &'a str,
    pub title: &'a str,
    pub description: &'a str,
    pub evidence: &'a [String],
    /// The task attempt that was interrupted: one incident each.
    pub interrupted: Option<(&'a str, i64)>,
}

/// Insert `incident` within its owning domain transaction.
pub(super) fn insert_incident(
    tx: &Transaction<'_>,
    incident: Incident<'_>,
) -> rusqlite::Result<()> {
    let evidence = serde_json::json!(incident.evidence).to_string();
    let (task, generation) = incident.interrupted.unzip();
    tx.execute(
        "INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,evidence,interrupted_task_id,interrupted_generation)
         VALUES (?1,?2,?3,'incident',?4,'todo',?5,?6,?7,?8,?9,?10)",
        params![
            incident.id,
            incident.title,
            incident.description,
            incident.category,
            if incident.persona.is_some() { "persona" } else { "owner" },
            incident.persona,
            incident.creator,
            evidence,
            task,
            generation
        ],
    )?;
    Ok(())
}

mod records;
pub(super) use records::insert_task;
mod delegation;
mod dependency;
pub(crate) use delegation::{
    AGENT_LOCK, AgentRecord, AutoTaskBounds, AutoTaskClaim, DelegationClose, DelegationStart,
    OWNER_TASK_LOCK, SCHEDULED_TASK_LOCK, auto_task_usage_bucket, started_by,
};
pub(in crate::store) use delegation::{block_auto_tasks, start_locked, task_interruption};

impl Store {
    /// The ids of the ordinary tasks a find step's literal fields select, in id order, at most
    /// [`MAX_FIND`] of them. The read never picks one: a definition that names a task this way is
    /// answered by the driver, which refuses none and several rather than choosing.
    /// The ordinary tasks `find` selects, as `(id, revision)` in id order, so a later update can
    /// quote the revision it actually read instead of overwriting a concurrent change.
    pub(crate) fn find_task_ids(&self, find: TaskFind) -> Result<Vec<(String, u64)>, StoreError> {
        self.read(move |tx| {
            let mut sql = String::from("SELECT id, revision FROM task WHERE kind='task'");
            let mut values: Vec<String> = Vec::new();
            if let Some(state) = find.state {
                sql.push_str(" AND state=?");
                values.push(state);
            }
            if let Some(assignee) = find.assignee {
                // A persona's id is any text; the two named assignees are the domain's own.
                match assignee.as_str() {
                    "owner" => {
                        sql.push_str(" AND assignee_kind=?");
                        values.push(assignee);
                    }
                    _ => {
                        sql.push_str(" AND assignee_kind='persona' AND assignee_id=?");
                        values.push(assignee);
                    }
                }
            }
            if let Some(category) = find.category {
                sql.push_str(" AND category=?");
                values.push(category);
            }
            if !find.waiting_for.is_empty() {
                // A find by what it waits for selects waiting tasks only; every named pair must be
                // one of the task's indexed rows, matched exactly. Pairs are bound parameters and
                // apply before the limit.
                sql.push_str(" AND state='waiting'");
                for (key, value) in find.waiting_for {
                    sql.push_str(
                        " AND EXISTS(SELECT 1 FROM waiting_task_key k WHERE k.task_id=task.id AND k.key=? AND k.value=?)",
                    );
                    values.push(key);
                    values.push(value);
                }
            }
            sql.push_str(&format!(" ORDER BY id LIMIT {MAX_FIND}"));
            tx.prepare(&sql)?
                .query_map(rusqlite::params_from_iter(values), |row| {
                    let revision: i64 = row.get(1)?;
                    let revision = u64::try_from(revision).map_err(|_| {
                        rusqlite::Error::FromSqlConversionFailure(
                            1,
                            rusqlite::types::Type::Integer,
                            Box::new(std::io::Error::other("negative task revision")),
                        )
                    })?;
                    Ok((row.get(0)?, revision))
                })?
                .collect()
        })
    }
}

/// The most ids a find step reads: enough to tell none from one from several, never a listing.
const MAX_FIND: usize = 33;

impl Store {
    /// Applies the owner's `change` to task `id` if it is still at `expected_revision`, bumping the
    /// revision once. A move from to do to done wakes, in the same transaction, every workflow
    /// owed this transition ([`wake_on_owner_done`]), or writes nothing.
    pub(crate) async fn change_task_as_owner(
        &self,
        id: String,
        expected_revision: u64,
        change: OwnerChange,
        wake: OwnerDoneTrigger,
    ) -> Result<OwnerOutcome, StoreError> {
        self.write(move |tx| {
            let Some(task) = super::views::task_by_id(tx, &id)? else {
                return Ok(OwnerOutcome::Missing);
            };
            if task.revision != expected_revision {
                return Ok(OwnerOutcome::Changed);
            }
            let fields = match change {
                OwnerChange::Finish => {
                    if !is_waiting_on_owner(&task)
                        && !matches!(task.state.as_str(), "todo" | "blocked")
                    {
                        return Ok(OwnerOutcome::Refused("the task cannot be finished".into()));
                    }
                    TaskFields {
                        state: Some(TaskState::Done),
                        ..TaskFields::default()
                    }
                }
                OwnerChange::Edit(Err(errors)) => return Ok(OwnerOutcome::Invalid(errors)),
                OwnerChange::Edit(Ok(fields)) => {
                    if let Some(refusal) = refused_edit(&task, &fields) {
                        return Ok(OwnerOutcome::Refused(refusal));
                    }
                    fields
                }
            };
            if let Some(after) = &fields.after
                && let Some(refusal) = dependency::check_dependencies(tx, &id, after)?
            {
                return Ok(OwnerOutcome::Dependency(refusal));
            }
            write_owner_change(tx, &task, &fields, &wake)?;
            Ok(OwnerOutcome::Applied)
        })
        .await
    }
}

/// Whether the task waits on the owner's say: his own manual wait, or a workflow's wait he may
/// end himself.
fn is_waiting_on_owner(task: &TaskItem) -> bool {
    task.wait_reason.is_some()
        || task
            .waiting_pairs
            .as_ref()
            .is_some_and(|pairs| !pairs.is_empty())
}

/// Why the owner may not make this edit of `task` now.
fn refused_edit(task: &TaskItem, fields: &TaskFields) -> Option<String> {
    if task.kind != "task" {
        return Some("only an ordinary task is edited here, not an incident".into());
    }
    let waiting = task.state == "waiting";
    if task.state == "running" || (waiting && !is_waiting_on_owner(task)) {
        return Some(BUSY.into());
    }
    // A workflow's wait only moves to done, cancelled or todo, its other fields untouched.
    if waiting && task.wait_reason.is_none() {
        let only_state = fields.title.is_none()
            && fields.description.is_none()
            && fields.category.is_none()
            && fields.due_at_ms.is_none()
            && fields.assignee.is_none()
            && fields.after.is_none();
        let leaves = matches!(
            fields.state,
            Some(TaskState::Done | TaskState::Cancelled | TaskState::Todo)
        );
        if !only_state || !leaves {
            return Some(BUSY.into());
        }
    }
    let target = fields
        .state
        .filter(|target| target.name() != task.state)
        .filter(|target| matches!(target, TaskState::Todo | TaskState::Waiting))?;
    if task.agent.is_some() {
        return Some(ASK_AGAIN.into());
    }
    // To do, automatic tasks would start a failed persona task again without a word.
    let to_persona = match &fields.assignee {
        Some(assignee) => matches!(assignee, Assignee::Persona(_)),
        None => task.assignee.kind == "persona",
    };
    if target == TaskState::Todo && task.state == "failure" && to_persona {
        return Some(RELAUNCH_NOT_REOPEN.into());
    }
    if target == TaskState::Waiting && task.state != "todo" {
        return Some(format!(
            "a task cannot go from {} to {}",
            task.state,
            target.name()
        ));
    }
    None
}

fn write_owner_change(
    tx: &Transaction<'_>,
    task: &TaskItem,
    fields: &TaskFields,
    wake: &OwnerDoneTrigger,
) -> rusqlite::Result<()> {
    let state = match fields.state {
        Some(target) => target.name(),
        None => &task.state,
    };
    // A manual wait's reason is replaced with it and dropped on leaving it; kept when the edit
    // leaves the state alone. A workflow's waiting pairs stay recorded.
    let kept = task
        .wait_reason
        .as_deref()
        .filter(|_| fields.state.is_none());
    let reason = fields.wait_reason.as_deref().or(kept);
    let writes_wait = task.wait_reason.is_some() || state == "waiting";
    let marker =
        reason.map(|reason| serde_json::json!({"kind":"owner", "reason":reason}).to_string());
    let (assignee_kind, assignee_id) = match &fields.assignee {
        None => (None, None),
        Some(Assignee::Owner) => (Some("owner"), None),
        Some(Assignee::Persona(id)) => (Some("persona"), Some(id.as_str())),
    };
    let next = i64::try_from(task.revision + 1).map_err(|_| rusqlite::Error::InvalidQuery)?;
    tx.execute(
        "UPDATE task SET title=COALESCE(?1,title), description=COALESCE(?2,description),
            category=COALESCE(?3,category), due_at=CASE WHEN ?4 THEN ?5 ELSE due_at END,
            assignee_kind=COALESCE(?6,assignee_kind),
            assignee_id=CASE WHEN ?6 IS NULL THEN assignee_id ELSE ?7 END,
            state=?8, revision=?9, waiting_for=CASE WHEN ?10 THEN ?11 ELSE waiting_for END,
            block_reason=CASE WHEN ?8 IN ('blocked','failure') THEN block_reason END,
            ever_terminal=CASE WHEN ?8 IN ('done','failure','cancelled') THEN 1 ELSE ever_terminal END
         WHERE id=?12",
        params![
            fields.title,
            fields.description,
            fields.category,
            fields.due_at_ms.is_some(),
            fields.due_at_ms.flatten(),
            assignee_kind,
            assignee_id,
            state,
            next,
            writes_wait,
            marker,
            task.id,
        ],
    )?;
    if task.state == "waiting" && state != "waiting" {
        tx.execute("DELETE FROM waiting_task_key WHERE task_id=?1", [&task.id])?;
    }
    if let Some(after) = &fields.after {
        dependency::replace_dependencies(tx, &task.id, after)?;
    }
    if let Some(target) = fields.state {
        wake_on_owner_done(
            tx,
            wake,
            &task.id,
            &task.kind,
            &task.state,
            target,
            task.revision,
            task.revision + 1,
        )?;
    }
    Ok(())
}

/// Applies one workflow step's update inside the step's transaction; a move the domain forbids
/// writes nothing.
pub(super) fn move_task_for_workflow(
    tx: &Transaction<'_>,
    update: &TaskStepUpdate,
) -> rusqlite::Result<Result<(), TaskUpdateRefusal>> {
    let row: Option<(String, i64, bool)> = tx
        .query_row(
            "SELECT state, revision, creator_kind='workflow' AND creator_id=?2 FROM task WHERE id=?1",
            params![update.task_id, update.acting_persona],
            |row| Ok((row.get(0)?, row.get(1)?, row.get::<_, Option<bool>>(2)?.unwrap_or(false))),
        )
        .optional()?;
    let Some((state, revision, own)) = row else {
        return Ok(Err(TaskUpdateRefusal::NotFound));
    };
    if i64::try_from(update.expected_revision) != Ok(revision) {
        return Ok(Err(TaskUpdateRefusal::RevisionChanged));
    }
    let from = TaskState::from_name(&state).ok_or(rusqlite::Error::InvalidQuery)?;
    if !workflow_may_move(from, update.target, own) {
        return Ok(Err(TaskUpdateRefusal::TransitionRefused));
    }
    tx.execute(
        "UPDATE task SET state=?2, revision=revision+1,
            ever_terminal=CASE WHEN ?2='done' THEN 1 ELSE ever_terminal END
         WHERE id=?1",
        params![update.task_id, update.target.name()],
    )?;
    if from == TaskState::Waiting {
        tx.execute(
            "DELETE FROM waiting_task_key WHERE task_id=?1",
            [&update.task_id],
        )?;
    }
    if let Some(result) = &update.result {
        tx.execute(
            "UPDATE task SET result=?2 WHERE id=?1",
            params![
                update.task_id,
                serde_json::Value::from(result.as_str()).to_string()
            ],
        )?;
        // Kept for good, as at a creation: the title beside it is then shown as outside text
        // too, which costs the owner nothing and never the reverse.
        if update.external_text {
            tx.execute(
                "INSERT OR IGNORE INTO task_external_text(task_id) VALUES (?1)",
                [&update.task_id],
            )?;
        }
    }
    Ok(Ok(()))
}

#[cfg(test)]
mod tests;
