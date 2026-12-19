//! A task the Coordinator delegates to another persona's live turn: started under that turn's
//! session as its lock, then closed by the host with the turn's outcome. Every transition is
//! the kanban's own ([`may_transition`]), fenced by the lock the start took.

use super::*;
use crate::kanban::{CreateResult, CreateTask};
use crate::ports::clock::Clock;
use crate::run::clock_ms;
use std::sync::Arc;

pub(crate) const OWNER_TASK_LOCK: &str = "owner-task:";

/// What a delegated task's lock owner starts with, before its session's id: it tells a
/// delegation's lock from a dispatcher reservation's (a bare session id) in the task row
/// itself, so recovery never needs another table to recognise one.
const LOCK_PREFIX: &str = "delegation:";

fn lock_owner(session_id: &str) -> String {
    format!("{LOCK_PREFIX}{session_id}")
}

/// How a delegated turn ended, as the task records it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DelegationClose {
    pub task_id: String,
    /// The session that holds the task's lock, and the lock's generation.
    pub session_id: String,
    pub generation: u64,
    pub target: TaskState,
    pub actor: Actor,
    pub result: Option<serde_json::Value>,
    pub evidence: Vec<String>,
    pub block_reason: Option<String>,
}

/// What inserting and starting a delegated task in one store transaction did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DelegationStart {
    /// The task was inserted and started under the delegation lock at this generation.
    Started(u64),
    /// The drawn id was already taken; nothing was written.
    DuplicateId,
    /// The store refused the checked task; nothing was written.
    Refused(CreateResult),
    /// The lock lease could not be taken; nothing was written.
    NotStarted,
}

/// Starts the `todo` task `task_id`, assigned to a persona, under `session_id`'s lock from
/// `now` for `lease_ms`, in `tx`: the dispatcher's transition, taken for one turn the host runs
/// now. Returns the lock's generation, or `None` when the task is not a persona's task to do.
pub(in crate::store) fn start_locked(
    tx: &Transaction<'_>,
    task_id: &str,
    session_id: &str,
    now: i64,
    lease_ms: i64,
) -> rusqlite::Result<Option<u64>> {
    let expiry = now
        .checked_add(lease_ms)
        .filter(|_| lease_ms > 0 && !session_id.is_empty())
        .ok_or(rusqlite::Error::InvalidQuery)?;
    if !may_transition(Actor::Dispatcher, TaskState::Todo, TaskState::Running) {
        return Ok(None);
    }
    let row: Option<(i64, i64)> = tx
        .query_row(
            "SELECT last_lock_generation, revision FROM task WHERE id=?1 AND state='todo' AND kind='task' AND assignee_kind='persona'",
            [task_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((generation, revision)) = row else {
        return Ok(None);
    };
    let generation = u64::try_from(generation)
        .ok()
        .and_then(|g| crate::run::next_generation(g).ok())
        .ok_or(rusqlite::Error::InvalidQuery)?;
    let stored = i64::try_from(generation).map_err(|_| rusqlite::Error::InvalidQuery)?;
    let next = revision
        .checked_add(1)
        .ok_or(rusqlite::Error::InvalidQuery)?;
    let changed = tx.execute(
        "UPDATE task SET state='running',lock_owner=?1,lock_expiry=?2,last_lock_generation=?3,revision=?4 WHERE id=?5 AND state='todo' AND revision=?6",
        params![lock_owner(session_id), expiry, stored, next, task_id, revision],
    )?;
    Ok((changed == 1).then_some(generation))
}

impl Store {
    /// Claims the existing ordinary `todo` task `id` at `revision`, assigned to `persona`
    /// (not paused), with no required rights, whoever created it, under `lock` for `lease_ms`.
    /// Returns the lock's generation, or `None` when the task is not eligible.
    pub(crate) async fn claim_owner_task(
        &self,
        id: String,
        revision: u64,
        persona: String,
        lock: String,
        lease_ms: i64,
        clock: Arc<dyn Clock>,
    ) -> Result<Option<u64>, StoreError> {
        self.write(move |tx| {
            let eligible: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM task t WHERE t.id=?1 AND t.revision=?2 AND t.kind='task'
                  AND t.state='todo' AND t.assignee_kind='persona'
                  AND t.assignee_id=?3 AND t.required_rights='[]' AND t.lock_owner IS NULL
                  AND NOT EXISTS(SELECT 1 FROM persona p WHERE p.id=?3 AND p.state='paused'))",
                params![id, i64::try_from(revision).map_err(|_| rusqlite::Error::InvalidQuery)?, persona],
                |row| row.get(0),
            )?;
            if !eligible {
                return Ok(None);
            }
            let now = clock_ms(clock.as_ref()).map_err(|_| rusqlite::Error::InvalidQuery)?;
            start_locked(tx, &id, &lock, now, lease_ms)
        }).await
    }

    /// Inserts `input`, checked as at creation, as a `todo` task and starts it under
    /// `session_id`'s delegation lock from the clock's time for `lease_ms`, in one
    /// transaction, returning the lock's generation. Nothing is written when the store
    /// refuses the task, the drawn id is taken, or the lease cannot be taken.
    pub(crate) async fn create_delegated_task(
        &self,
        input: CreateTask,
        session_id: String,
        lease_ms: i64,
        clock: Arc<dyn Clock>,
    ) -> Result<DelegationStart, StoreError> {
        let checked = match check_task(input, false) {
            Ok(checked) => checked,
            Err(result) => return Ok(DelegationStart::Refused(result)),
        };
        self.write(move |tx| {
            let now = clock_ms(clock.as_ref()).map_err(|_| rusqlite::Error::InvalidQuery)?;
            if lease_ms <= 0 || session_id.is_empty() || now.checked_add(lease_ms).is_none() {
                return Ok(DelegationStart::NotStarted);
            }
            match insert_task(tx, &checked)? {
                CreateResult::Created => {}
                CreateResult::DuplicateId => return Ok(DelegationStart::DuplicateId),
                other => return Ok(DelegationStart::Refused(other)),
            }
            let generation = start_locked(tx, checked.id(), &session_id, now, lease_ms)?
                .ok_or(rusqlite::Error::InvalidQuery)?;
            Ok(DelegationStart::Started(generation))
        })
        .await
    }

    /// Closes a delegated task as `close` says, if `close.session_id` still holds its lock at
    /// `close.generation` and `close.actor` may move a running task to `close.target`.
    pub(crate) async fn close_delegation(
        &self,
        close: DelegationClose,
    ) -> Result<UpdateResult, StoreError> {
        self.write(move |tx| {
            let generation =
                i64::try_from(close.generation).map_err(|_| rusqlite::Error::InvalidQuery)?;
            let current: Option<(i64, Option<String>, String)> = tx
                .query_row(
                    "SELECT revision,result,evidence FROM task WHERE id=?1 AND state='running' AND lock_owner=?2 AND last_lock_generation=?3",
                    params![close.task_id, lock_owner(&close.session_id), generation],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let Some((revision, prior_result, prior_evidence)) = current else {
                return Ok(UpdateResult::Stale);
            };
            if !may_transition(close.actor, TaskState::Running, close.target) {
                return Ok(UpdateResult::Refused);
            }
            let next = revision.checked_add(1).ok_or(rusqlite::Error::InvalidQuery)?;
            let terminal = matches!(
                close.target,
                TaskState::Done | TaskState::Failure | TaskState::Cancelled
            );
            let mut result = close.result.as_ref().map(serde_json::Value::to_string);
            let mut reason = close.block_reason;
            let evidence = if close.session_id.starts_with(OWNER_TASK_LOCK) {
                let mut evidence = serde_json::from_str::<Vec<String>>(&prior_evidence)
                    .map_err(|_| rusqlite::Error::InvalidQuery)?;
                if let Some(prior) = prior_result
                    && close.target != TaskState::Done
                {
                    reason = reason.or_else(|| close.result.as_ref()?.get("error")?.as_str().map(str::to_owned));
                    result = Some(prior);
                }
                for item in close.evidence {
                    if !evidence.contains(&item) {
                        evidence.push(item);
                    }
                }
                evidence
            } else {
                close.evidence
            };
            let evidence = serde_json::Value::from(evidence).to_string();
            tx.execute(
                "UPDATE task SET state=?1,lock_owner=NULL,lock_expiry=NULL,result=?2,evidence=?3,block_reason=?4,ever_terminal=CASE WHEN ?5 THEN 1 ELSE ever_terminal END,revision=?6 WHERE id=?7 AND revision=?8",
                params![
                    state_name(close.target),
                    result,
                    evidence,
                    reason,
                    terminal,
                    next,
                    close.task_id,
                    revision
                ],
            )?;
            Ok(UpdateResult::Applied {
                revision: u64::try_from(next).map_err(|_| rusqlite::Error::InvalidQuery)?,
            })
        })
        .await
    }

    /// Fails, as the system, every delegated task still running: called by the engine's
    /// exclusive owner before any delegation of its own can start, it finds only delegations a
    /// stopped host left running, whatever their lease. Only a delegation's lock
    /// ([`LOCK_PREFIX`]) is matched: a dispatcher's running task and every other task are left
    /// as they are. Returns how many were failed.
    pub(crate) async fn fail_interrupted_delegations(
        &self,
        reason: String,
    ) -> Result<usize, StoreError> {
        self.write(move |tx| {
            if !may_transition(Actor::System, TaskState::Running, TaskState::Failure) {
                return Ok(0);
            }
            tx.execute(
                "UPDATE task SET state='failure',lock_owner=NULL,lock_expiry=NULL,
                 result=CASE WHEN instr(lock_owner,?4)=1 THEN coalesce(result,?1) ELSE ?1 END,
                 block_reason=CASE WHEN instr(lock_owner,?4)=1 THEN ?5 ELSE block_reason END,
                 ever_terminal=1,revision=revision+1 WHERE state='running' AND kind='task' AND substr(lock_owner,1,?2)=?3",
                params![
                    serde_json::json!({"error": reason}).to_string(),
                    i64::try_from(LOCK_PREFIX.len()).map_err(|_| rusqlite::Error::InvalidQuery)?,
                    LOCK_PREFIX, lock_owner(OWNER_TASK_LOCK), "the assistant stopped before the task turn ended"
                ],
            )
        })
        .await
    }

    /// Sets task `task_id` running under `session_id`'s lock, already expired, as a dispatcher
    /// reservation leaves it: a running task recovery of delegations must leave alone.
    #[cfg(test)]
    pub(crate) async fn run_as_dispatched(
        &self,
        task_id: String,
        session_id: String,
    ) -> Result<usize, StoreError> {
        self.write(move |tx| {
            tx.execute(
                "UPDATE task SET state='running',lock_owner=?1,lock_expiry=1,last_lock_generation=1,revision=revision+1 WHERE id=?2 AND state='todo'",
                params![session_id, task_id],
            )
        })
        .await
    }
}
