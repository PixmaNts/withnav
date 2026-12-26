//! Task persistence primitives. Caller authority and task fencing are not wired.
#![allow(clippy::disallowed_macros)]

use super::owner_done::{OwnerDoneWake, wake_on_owner_done};
use super::{Store, StoreError};
use crate::kanban::{
    EditTaskOutcome, StateUpdate, TaskFields, TaskFind, UpdateResult, owner_wait_reason,
    valid_owner_wait_reason,
};
use assistant_core::kanban::{
    Actor, Assignee, Creator, TaskState, may_transition, may_transition_as, task::next_revision,
};
use rusqlite::{OptionalExtension, Transaction, params};

/// Insert a coordinator incident within its owning domain transaction.
pub(super) fn insert_incident(
    tx: &Transaction<'_>,
    id: &str,
    creator: &str,
    coordinator: &str,
    title: &str,
    description: &str,
    evidence: &str,
) -> rusqlite::Result<()> {
    if coordinator.is_empty() || !matches!(creator, "effect_recovery" | "workflow_failure") {
        return Err(rusqlite::Error::InvalidQuery);
    }
    let evidence = serde_json::json!([evidence]).to_string();
    tx.execute("INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,required_rights,evidence) VALUES (?1,?2,?3,'incident',?4,'todo','persona',?5,?4,'[]',?6)", params![id,title,description,creator,coordinator,evidence])?;
    Ok(())
}

/// Insert an incident assigned to the owner. `effect_recovery` is the creator the schema keeps for
/// an incident the engine opens on its own; its category says what it is about.
pub(super) fn insert_owner_incident(
    tx: &Transaction<'_>,
    id: &str,
    category: &str,
    title: &str,
    description: &str,
) -> rusqlite::Result<()> {
    tx.execute("INSERT INTO task(id,title,description,kind,category,state,assignee_kind,creator_kind,required_rights,evidence) VALUES (?1,?2,?3,'incident',?4,'todo','owner','effect_recovery','[]','[]')", params![id,title,description,category])?;
    Ok(())
}

mod records;
pub(super) use records::{check_task, insert_task};
mod delegation;
mod dependency;
pub(crate) use delegation::{
    AGENT_LOCK, AgentRecord, AutoTaskBounds, AutoTaskClaim, DelegationClose, DelegationStart,
    MISSION_LOCK, OWNER_TASK_LOCK, auto_task_usage_bucket, started_by,
};
pub(in crate::store) use delegation::{block_auto_tasks, start_locked, task_interruption};

fn index_waiting(
    tx: &Transaction<'_>,
    task_id: &str,
    value: &serde_json::Value,
) -> rusqlite::Result<()> {
    let object = value.as_object().ok_or(rusqlite::Error::InvalidQuery)?;
    for (key, value) in object {
        let value = value.as_str().ok_or(rusqlite::Error::InvalidQuery)?;
        tx.execute(
            "INSERT INTO waiting_task_key(task_id,key,value) VALUES (?1,?2,?3)",
            params![task_id, key, value],
        )?;
    }
    Ok(())
}

fn state_name(state: TaskState) -> &'static str {
    state.name()
}

fn parse_state(state: &str) -> Option<TaskState> {
    TaskState::from_name(state)
}

impl Store {
    /// Internal primitive only. The caller must authenticate the actor.
    /// Running session and recovery writes are refused until fencing is wired.
    pub(crate) async fn update_task_state(
        &self,
        update: StateUpdate,
    ) -> Result<UpdateResult, StoreError> {
        self.write(move |tx| apply_state_update(tx, update)).await
    }

    pub(crate) async fn enter_waiting(
        &self,
        update: StateUpdate,
        waiting_for: serde_json::Value,
    ) -> Result<UpdateResult, StoreError> {
        self.write(move |tx| {
            if update.target != TaskState::Waiting {
                return Ok(UpdateResult::Refused);
            }
            let id = update.task_id.clone();
            let result = apply_state_update_inner(tx, update, Some(&waiting_for), None)?;
            if matches!(result, UpdateResult::Applied { .. }) {
                index_waiting(tx, &id, &waiting_for)?;
            }
            Ok(result)
        })
        .await
    }

    pub(crate) async fn close_with_receipt(
        &self,
        update: StateUpdate,
        receipt: String,
    ) -> Result<UpdateResult, StoreError> {
        self.write(move |tx| {
            if update.target != TaskState::Done {
                return Ok(UpdateResult::Refused);
            }
            let id = update.task_id.clone();
            let result = apply_state_update(tx, update)?;
            if matches!(result, UpdateResult::Applied { .. }) {
                tx.execute(
                    "INSERT INTO task_receipt(task_id,evidence) VALUES (?1,?2)",
                    params![id, receipt],
                )?;
            }
            Ok(result)
        })
        .await
    }
}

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
                    "owner" | "unassigned" => {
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
    /// The owner's request to finish a task: [`Store::update_task_state`] by the owner to done,
    /// and, in the same transaction, the wake of every workflow owed this transition
    /// ([`wake_on_owner_done`]), or nothing of either.
    pub(crate) async fn finish_task_as_owner(
        &self,
        task_id: String,
        expected_revision: u64,
        wake: OwnerDoneWake,
    ) -> Result<UpdateResult, StoreError> {
        self.write(move |tx| {
            let before: Option<(String, String)> = tx
                .query_row(
                    "SELECT kind, state FROM task WHERE id=?1",
                    [&task_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let result = apply_state_update(
                tx,
                StateUpdate {
                    task_id: task_id.clone(),
                    expected_revision,
                    target: TaskState::Done,
                    actor: Actor::Owner,
                },
            )?;
            if let (UpdateResult::Applied { revision }, Some((kind, from))) = (&result, before) {
                wake_on_owner_done(
                    tx,
                    &wake,
                    &task_id,
                    &kind,
                    &from,
                    TaskState::Done,
                    expected_revision,
                    *revision,
                )?;
            }
            Ok(result)
        })
        .await
    }

    /// Writes the owner's edit of an ordinary task, if it is still at the expected revision and
    /// not running, and bumps the revision once. A manual wait is edited as before; a workflow's
    /// structured wait accepts only a move to done, cancelled or todo with its other fields
    /// unchanged, applied through [`apply_state_update_inner`] in the same transaction so its
    /// waiting index rows are removed. An edit from to do to done wakes, in the same transaction,
    /// every workflow owed this transition ([`wake_on_owner_done`]), or writes nothing.
    pub(crate) async fn edit_task(
        &self,
        edit: TaskFields,
        wake: OwnerDoneWake,
    ) -> Result<EditTaskOutcome, StoreError> {
        self.write(move |tx| {
            let row = tx
                .query_row(
                    "SELECT kind, state, revision, waiting_for, lock_owner IS NOT NULL,
                            EXISTS(SELECT 1 FROM waiting_task_key WHERE task_id=task.id),
                            title, description, category, due_at, assignee_kind, assignee_id
                     FROM task WHERE id=?1",
                    [&edit.id],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, i64>(2)?,
                              row.get::<_, Option<String>>(3)?, row.get::<_, bool>(4)?, row.get::<_, bool>(5)?,
                              row.get::<_, String>(6)?, row.get::<_, String>(7)?, row.get::<_, String>(8)?,
                              row.get::<_, Option<i64>>(9)?, row.get::<_, String>(10)?, row.get::<_, Option<String>>(11)?)),
                )
                .optional()?;
            let Some((kind, state, current, waiting, locked, indexed, title, description, category, due_at, assignee_kind, assignee_id)) = row else {
                return Ok(EditTaskOutcome::Updated(UpdateResult::Missing));
            };
            let current = u64::try_from(current)
                .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(2, current))?;
            if current != edit.expected_revision {
                return Ok(EditTaskOutcome::Updated(UpdateResult::Stale));
            }
            let Ok(next) = next_revision(current, edit.expected_revision) else {
                return Ok(EditTaskOutcome::Updated(UpdateResult::RevisionExhausted));
            };
            let next_stored = i64::try_from(next).map_err(|_| rusqlite::Error::InvalidQuery)?;
            let waiting_value = waiting
                .as_deref()
                .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok());
            let manual_marker = waiting_value
                .as_ref()
                .is_some_and(|marker| owner_wait_reason(marker).is_some());
            let manual_wait = state == "waiting" && !indexed && manual_marker;
            let workflow_wait = state == "waiting" && indexed && !manual_marker;
            if kind != "task" || locked || state == "running" || edit.state == TaskState::Running {
                return Ok(EditTaskOutcome::Updated(UpdateResult::Refused));
            }
            let stored_assignee = match assignee_kind.as_str() {
                "owner" => Some(Assignee::Owner),
                "unassigned" => Some(Assignee::Unassigned),
                "persona" => assignee_id.as_deref().map(|id| Assignee::Persona(id.to_owned())),
                _ => None,
            };
            let assignee_changed = stored_assignee.as_ref() != Some(&edit.assignee);
            // Work given to an outside agent is never asked of it again, and a failed task of a
            // persona is relaunched (which warns first), never reopened to todo; giving it to
            // someone else is allowed and reopens it.
            if matches!(edit.state, TaskState::Todo | TaskState::Waiting)
                && state_name(edit.state) != state
                && (delegation::entrusted(tx, &edit.id)?
                    || (state == "failure"
                        && edit.state == TaskState::Todo
                        && matches!(stored_assignee, Some(Assignee::Persona(_)))
                        && !assignee_changed))
            {
                return Ok(EditTaskOutcome::Updated(UpdateResult::Refused));
            }
            if state == "waiting" && !manual_wait && !workflow_wait {
                return Ok(EditTaskOutcome::Updated(UpdateResult::Refused));
            }
            if workflow_wait {
                let fields_unchanged = edit.title == title
                    && edit.description == description
                    && edit.category == category
                    && edit.due_at_ms == due_at
                    && stored_assignee.as_ref() == Some(&edit.assignee);
                if !fields_unchanged
                    || edit.after.is_some()
                    || edit.owner_wait_reason.is_some()
                    || !matches!(
                        edit.state,
                        TaskState::Done | TaskState::Cancelled | TaskState::Todo
                    )
                {
                    return Ok(EditTaskOutcome::Updated(UpdateResult::Refused));
                }
                // No workflow is woken here: the owner-done wake is owed only for a task that
                // goes from to do to done, and this one leaves a wait.
                return apply_state_update_inner(
                    tx,
                    StateUpdate {
                        task_id: edit.id.clone(),
                        expected_revision: current,
                        target: edit.state,
                        actor: Actor::Owner,
                    },
                    None,
                    None,
                )
                .map(EditTaskOutcome::Updated);
            }
            let entering_or_editing_wait = edit.state == TaskState::Waiting;
            if (entering_or_editing_wait && (indexed || !(state == "todo" || manual_wait)))
                || entering_or_editing_wait != edit.owner_wait_reason.as_deref().is_some_and(valid_owner_wait_reason)
            {
                return Ok(EditTaskOutcome::Updated(UpdateResult::Refused));
            }
            if let Some(after) = &edit.after
                && let Some(refusal) = dependency::check_dependencies(tx, &edit.id, after)?
            {
                return Ok(EditTaskOutcome::Dependency(refusal));
            }
            let (assignee_kind, assignee_id) = match &edit.assignee {
                Assignee::Owner => ("owner", None),
                Assignee::Unassigned => ("unassigned", None),
                Assignee::Persona(id) => ("persona", Some(id.as_str())),
            };
            let changed = tx.execute(
                "UPDATE task SET title=?1, description=?2, category=?3, due_at=?4,
                    assignee_kind=?5, assignee_id=?6, state=?7, revision=?8,
                    waiting_for=CASE WHEN ?11 THEN ?12 ELSE waiting_for END,
                    block_reason=CASE WHEN ?7 NOT IN ('blocked','failure') THEN NULL ELSE block_reason END,
                    ever_terminal=CASE WHEN ?7 IN ('done','failure','cancelled') THEN 1 ELSE ever_terminal END
                 WHERE id=?9 AND revision=?10",
                params![
                    edit.title,
                    edit.description,
                    edit.category,
                    edit.due_at_ms,
                    assignee_kind,
                    assignee_id,
                    state_name(edit.state),
                    next_stored,
                    edit.id,
                    i64::try_from(current).expect("stored revision"),
                    manual_wait || entering_or_editing_wait,
                    edit.owner_wait_reason.map(|reason| serde_json::json!({"kind":"owner", "reason":reason}).to_string()),
                ],
            )?;
            if changed != 1 {
                return Ok(EditTaskOutcome::Updated(UpdateResult::Stale));
            }
            if let Some(after) = &edit.after {
                dependency::replace_dependencies(tx, &edit.id, after)?;
            }
            wake_on_owner_done(tx, &wake, &edit.id, &kind, &state, edit.state, current, next)?;
            Ok(EditTaskOutcome::Updated(UpdateResult::Applied {
                revision: next,
            }))
        })
        .await
    }
}

/// This partial operation rejects running session/recovery writes even when a
/// caller has checked a fence. Future fenced operations must replace that check.
fn apply_state_update(tx: &Transaction<'_>, update: StateUpdate) -> rusqlite::Result<UpdateResult> {
    apply_state_update_inner(tx, update, None, None)
}

/// The one state-transition write both the owner's and the workflow's paths use: it reads the
/// stored revision, checks the domain's actor/state matrix and writes the next revision, so a
/// caller never re-implements a transition rule. A stale expected revision writes nothing.
pub(super) fn apply_state_update_inner(
    tx: &Transaction<'_>,
    update: StateUpdate,
    waiting: Option<&serde_json::Value>,
    acting_persona: Option<&str>,
) -> rusqlite::Result<UpdateResult> {
    let row: Option<(String, i64, String, Option<String>)> = tx
        .query_row(
            "SELECT state, revision, creator_kind, creator_id FROM task WHERE id=?1",
            [&update.task_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((state, current, creator_kind, creator_id)) = row else {
        return Ok(UpdateResult::Missing);
    };
    let current =
        u64::try_from(current).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(1, current))?;
    if current != update.expected_revision {
        return Ok(UpdateResult::Stale);
    }
    let Ok(next) = next_revision(current, update.expected_revision) else {
        return Ok(UpdateResult::RevisionExhausted);
    };
    let Ok(next_stored) = i64::try_from(next) else {
        return Ok(UpdateResult::RevisionExhausted);
    };
    let Some(from) = parse_state(&state) else {
        return Err(rusqlite::Error::InvalidQuery);
    };
    // A creator kind the schema allows but the domain has no variant for means the row is
    // corrupt; refuse it rather than guess a creator the transition rules would read.
    let Some(creator) = Creator::from_stored(&creator_kind, creator_id) else {
        return Err(rusqlite::Error::InvalidQuery);
    };
    if update.target == TaskState::Running
        || update.target == TaskState::Blocked
        || (update.target == TaskState::Waiting && waiting.is_none())
        || (from == TaskState::Running
            && matches!(update.actor, Actor::AssignedPersona | Actor::Recovery))
        || !may_transition_as(update.actor, from, update.target, &creator, acting_persona)
        // Work given to an outside agent is never asked of it again: it may have been done.
        || (matches!(update.target, TaskState::Todo | TaskState::Waiting)
            && delegation::entrusted(tx, &update.task_id)?)
    {
        return Ok(UpdateResult::Refused);
    }
    let changed = tx.execute(
                "UPDATE task SET state=?1, revision=?4,
                    block_reason=CASE WHEN ?1 NOT IN ('blocked','failure') THEN NULL ELSE block_reason END,
                    ever_terminal=CASE WHEN ?1 IN ('done','failure','cancelled') THEN 1 ELSE ever_terminal END,
                    lock_owner=CASE WHEN state='running' THEN NULL ELSE lock_owner END,
                    lock_expiry=CASE WHEN state='running' THEN NULL ELSE lock_expiry END
                 WHERE id=?2 AND revision=?3",
                params![state_name(update.target), update.task_id, i64::try_from(current).expect("stored revision"), next_stored],
            )?;
    if changed == 1 && from == TaskState::Waiting && update.target != TaskState::Waiting {
        tx.execute(
            "DELETE FROM waiting_task_key WHERE task_id=?1",
            [&update.task_id],
        )?;
    }
    if changed == 1 && update.target == TaskState::Waiting {
        tx.execute(
            "DELETE FROM waiting_task_key WHERE task_id=?1",
            [&update.task_id],
        )?;
        tx.execute(
            "UPDATE task SET waiting_for=?1 WHERE id=?2",
            params![waiting.map(serde_json::Value::to_string), update.task_id],
        )?;
    }
    Ok(if changed == 1 {
        UpdateResult::Applied { revision: next }
    } else {
        UpdateResult::Stale
    })
}

#[cfg(test)]
mod tests;
