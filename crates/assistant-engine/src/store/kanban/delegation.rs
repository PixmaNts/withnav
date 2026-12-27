//! A task the Coordinator delegates to another persona's live turn: started under that turn's
//! session as its lock, then closed by the host with the turn's outcome. Every transition is
//! the kanban's own ([`may_transition`]), fenced by the lock the start took.

use super::*;
use crate::kanban::{CreateResult, CreateTask, IncidentIdentity};
use crate::ports::clock::Clock;
use crate::run::clock_ms;
use assistant_api::web::{TaskInterruption, UncertainCall};
use assistant_core::kanban::may_claim;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

fn append_evidence(evidence: &mut Vec<String>, item: String) {
    if !evidence.contains(&item) {
        evidence.push(item);
    }
}

pub(crate) const OWNER_TASK_LOCK: &str = "owner-task:";
/// The prefix of an automatic start's lock, after the delegation prefix. An automatic claim
/// takes `owner-task:auto:<attempt>`, stored as `delegation:owner-task:auto:<attempt>`.
pub(crate) const AUTO_TASK_LOCK: &str = "owner-task:auto:";

/// What a delegated task's lock owner starts with, before its session's id: it tells a
/// delegation's lock from any other lock owner in the task row itself, so recovery never
/// needs another table to recognise one.
pub(crate) const LOCK_PREFIX: &str = "delegation:";

/// The lock prefix of a scheduled task firing's task, before its task id, after [`LOCK_PREFIX`].
pub(crate) const SCHEDULED_TASK_LOCK: &str = "scheduled_task:";

/// The lock of a task entrusted to an outside agent, after [`LOCK_PREFIX`].
pub(crate) const AGENT_LOCK: &str = "agent:";

/// What a task entrusted to an outside agent is failed with when Bosco lost track of it: the
/// agent may have acted, and may still be acting where it runs.
pub(crate) const AGENT_UNKNOWN: &str = "Résultat inconnu : Bosco a perdu le lien avec l’agent pendant le travail. Le travail peut continuer là où tourne l’agent ; vérifiez avant de redemander.";

/// The agent a new task is entrusted to, as recorded with the task.
#[derive(Clone, Debug)]
pub(crate) struct AgentRecord {
    pub id: String,
    pub name: String,
    pub mode_wanted: String,
}

/// Whether the task was entrusted to an outside agent: such a task is never started again.
pub(super) fn entrusted(tx: &Transaction<'_>, task: &str) -> rusqlite::Result<bool> {
    tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM task_agent WHERE task_id=?1)",
        [task],
        |r| r.get(0),
    )
}

/// The UTC-hour bucket a start is counted under, measured in Unix milliseconds. The table it
/// names, `dispatcher_usage`, comes from an earlier design; it counts automatic starts.
pub(crate) fn auto_task_usage_bucket(now_ms: i64) -> String {
    format!("hour:{}", now_ms / 3_600_000)
}

/// Who started the running turn under `lock_owner`, read from the lock alone: `board` for an
/// automatic start, `owner` for a manual one, `scheduled task` for a scheduled task firing, and `coordinator`
/// for the Coordinator's delegation, whose lock uses the conversation id after the prefix.
pub(crate) fn started_by(lock_owner: &str) -> Option<&'static str> {
    let owner = lock_owner.strip_prefix(LOCK_PREFIX)?;
    if owner.starts_with(AUTO_TASK_LOCK) {
        Some("board")
    } else if owner.starts_with(OWNER_TASK_LOCK) {
        Some("owner")
    } else if owner.starts_with(SCHEDULED_TASK_LOCK) {
        Some("scheduled_task")
    } else if owner.is_empty() {
        None
    } else {
        Some("coordinator")
    }
}

/// A task an automatic claim started: its id, the lock it holds, that generation and the
/// persona assigned to it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct AutoTaskClaim {
    pub task_id: String,
    pub lock: String,
    pub generation: u64,
    pub persona: String,
}

/// The automatic-task counts read in one transaction: across personas and per persona, the
/// starts counted in `dispatcher_usage` for the current UTC hour and the paused personas.
#[derive(Clone, Debug, Default)]
pub(crate) struct AutoTaskCountsRow {
    pub(crate) total_running: usize,
    pub(crate) running: BTreeMap<String, usize>,
    pub(crate) started_this_hour: BTreeMap<String, usize>,
    pub(crate) paused: BTreeSet<String>,
}

/// The bounds of an automatic start: running automatic tasks across personas, and the
/// resolved `(concurrent, per_hour)` limits by persona id, one entry per persona the claim
/// may take.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct AutoTaskBounds {
    pub total: usize,
    pub personas: BTreeMap<String, (usize, usize)>,
}

fn lock_owner(session_id: &str) -> String {
    format!("{LOCK_PREFIX}{session_id}")
}

/// The Coordinator incident task of an attempt whose outside effect is in doubt: one per task and
/// attempt, so a second closing of the same attempt finds it instead of raising another.
fn incident_task_id(task: &str, generation: i64) -> String {
    format!("persona-attempt:{task}:{generation}")
}

/// Calls of an attempt whose outside effect is in doubt: able to act outside, and either never
/// settled or settled as interrupted. The classification and its readers share this one rule.
const UNCERTAIN_CALLS: &str = "SELECT tool_name,call_id FROM delegation_attempt_call
    WHERE task_id=?1 AND generation=?2 AND read_only=0
      AND (settled_at IS NULL OR outcome='interrupted') ORDER BY seq";

/// How the task's latest attempt ended when it did not complete, for the task card: stopped, or
/// outcome unknown with the calls in doubt and the incident raised for them. `None` while the
/// latest attempt runs, completed, or does not exist.
pub(in crate::store) fn task_interruption(
    tx: &Transaction<'_>,
    task: &str,
) -> rusqlite::Result<Option<TaskInterruption>> {
    let latest: Option<(i64, String)> = tx
        .query_row(
            "SELECT generation,outcome FROM delegation_attempt
             WHERE task_id=?1 AND ended_at IS NOT NULL ORDER BY generation DESC LIMIT 1",
            [task],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((generation, outcome)) = latest else {
        return Ok(None);
    };
    if outcome == "completed" {
        return Ok(None);
    }
    // A newer attempt that has not ended yet supersedes the last interruption.
    let running: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM delegation_attempt WHERE task_id=?1 AND ended_at IS NULL AND generation>?2)",
        params![task, generation],
        |r| r.get(0),
    )?;
    if running {
        return Ok(None);
    }
    let mut uncertain_calls = Vec::new();
    let mut incident_id = None;
    if outcome == "outcome_unknown" {
        uncertain_calls = tx
            .prepare(UNCERTAIN_CALLS)?
            .query_map(params![task, generation], |r| {
                Ok(UncertainCall {
                    tool: r.get(0)?,
                    call_id: r.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let id = incident_task_id(task, generation);
        incident_id = tx
            .query_row("SELECT id FROM task WHERE id=?1", [&id], |r| r.get(0))
            .optional()?;
    }
    Ok(Some(TaskInterruption {
        attempt: u64::try_from(generation).map_err(|_| rusqlite::Error::InvalidQuery)?,
        outcome,
        uncertain_calls,
        incident_id,
    }))
}

fn close_attempt(
    tx: &Transaction<'_>,
    task: &str,
    generation: i64,
    now: i64,
    interrupted: bool,
) -> rusqlite::Result<Option<String>> {
    let attempt: Option<(String, String, String)> = tx.query_row(
        "SELECT a.persona,a.conversation_id,t.title FROM delegation_attempt a JOIN task t ON t.id=a.task_id
         WHERE a.task_id=?1 AND a.generation=?2 AND a.ended_at IS NULL",
        params![task, generation],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    ).optional()?;
    let Some((persona, conversation, title)) = attempt else {
        return Ok(None);
    };
    let mut calls = Vec::new();
    if interrupted {
        let mut stmt = tx.prepare(UNCERTAIN_CALLS)?;
        calls = stmt
            .query_map(params![task, generation], |r| {
                Ok(format!(
                    "{} ({})",
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
    }
    let outcome = if !interrupted {
        "completed"
    } else if calls.is_empty() {
        "stopped"
    } else {
        "outcome_unknown"
    };
    tx.execute("UPDATE delegation_attempt SET ended_at=?3,outcome=?4 WHERE task_id=?1 AND generation=?2 AND ended_at IS NULL",
        params![task,generation,now,outcome])?;
    if calls.is_empty() {
        return Ok(Some(outcome.into()));
    }
    let conversation = format!("conversation:{persona}/{conversation}");
    let detail = format!(
        "outcome_unknown: {}. Check outside before relaunching by hand.",
        calls.join(", ")
    );
    let coordinator = "coordinator";
    let creator = Creator::Watchdog;
    let incident = check_task(CreateTask {
        task: assistant_core::kanban::task::Task {
            id: incident_task_id(task, generation),
            title: format!("Outcome unknown: {title} ({task}, {persona}, attempt {generation})"),
            description: format!("Task {title} ({task}), persona {persona}, attempt {generation}; {conversation}. {detail}"),
            category: "persona_attempt".into(),
            kind: assistant_core::kanban::TaskKind::Incident,
            state: TaskState::Todo,
            assignee: Assignee::Persona(coordinator.into()),
            creator: creator.clone(),
            parent: None,
            required_rights: vec![],
            due_at_ms: None,
            expires_at_ms: None,
            data: None,
            source_label: None,
            result: None,
            evidence: vec![conversation],
            waiting_for: None,
            block_reason: None,
            wake_reason: None,
            lock: None,
            last_lock_generation: 0,
            ever_terminal: false,
            revision: 0,
        },
        creator,
        coordinator: coordinator.into(),
        incident: Some(IncidentIdentity::TaskInterruption { task_id: task.into(), generation: u64::try_from(generation).map_err(|_| rusqlite::Error::InvalidQuery)? }),
        result_request: false,
        after: vec![],
    }, false, false).map_err(|_| rusqlite::Error::InvalidQuery)?;
    if !matches!(
        insert_task(tx, &incident)?,
        CreateResult::Created | CreateResult::DuplicateIncident
    ) {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(Some(detail))
}

/// Fails, as the system, every running ordinary task under a delegation lock, with `reason`
/// as its result. When `expired_before` is given only tasks whose lock expired before it are
/// failed. An owner-task lock keeps the last result and records `block_reason` as before.
pub(in crate::store) fn fail_running_delegations(
    tx: &Transaction<'_>,
    reason: &str,
    block_reason: &str,
    expired_before: Option<i64>,
    alive: &[String],
    now: i64,
) -> rusqlite::Result<usize> {
    if !may_transition(Actor::System, TaskState::Running, TaskState::Failure) {
        return Ok(0);
    }
    let spared = serde_json::json!(alive).to_string();
    let running = {
        let mut stmt = tx.prepare(
            "SELECT id,last_lock_generation,evidence,lock_owner FROM task
          WHERE state='running' AND kind='task' AND instr(lock_owner,?1)=1
          AND (?2 IS NULL OR lock_expiry < ?2)
          AND id NOT IN (SELECT value FROM json_each(?3))",
        )?;
        stmt.query_map(params![LOCK_PREFIX, expired_before, spared], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let changed = tx.execute(
        "UPDATE task SET state='failure',lock_owner=NULL,lock_expiry=NULL,
         result=CASE WHEN instr(lock_owner,?4)=1 THEN coalesce(result,?1) ELSE ?1 END,
         block_reason=CASE WHEN instr(lock_owner,?4)=1 THEN ?5 ELSE block_reason END,
         ever_terminal=1,revision=revision+1
         WHERE state='running' AND kind='task' AND substr(lock_owner,1,?2)=?3
           AND (?6 IS NULL OR lock_expiry < ?6)
           AND id NOT IN (SELECT value FROM json_each(?7))",
        params![
            serde_json::json!({"error": reason}).to_string(),
            i64::try_from(LOCK_PREFIX.len()).map_err(|_| rusqlite::Error::InvalidQuery)?,
            LOCK_PREFIX,
            lock_owner(OWNER_TASK_LOCK),
            block_reason,
            expired_before,
            spared,
        ],
    )?;
    for (task, generation, prior, owner) in running {
        if owner.starts_with(&lock_owner(AGENT_LOCK)) {
            tx.execute(
                "UPDATE task SET result=?2,block_reason=?3 WHERE id=?1",
                params![
                    task,
                    serde_json::json!({"error": AGENT_UNKNOWN}).to_string(),
                    AGENT_UNKNOWN
                ],
            )?;
        }
        if let Some(outcome) = close_attempt(tx, &task, generation, now, true)? {
            let mut evidence: Vec<String> =
                serde_json::from_str(&prior).map_err(|_| rusqlite::Error::InvalidQuery)?;
            append_evidence(&mut evidence, format!("attempt:{generation}:{outcome}"));
            tx.execute(
                "UPDATE task SET evidence=?2,block_reason=?3 WHERE id=?1",
                params![
                    task,
                    serde_json::Value::from(evidence).to_string(),
                    format!("{block_reason}; {outcome}")
                ],
            )?;
        }
    }
    Ok(changed)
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
    /// The mode and version an outside agent told, kept beside the task it was entrusted to.
    pub agent_seen: Option<(Option<String>, Option<String>)>,
    pub now: i64,
}

/// What inserting and starting a delegated task in one store transaction did.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum DelegationStart {
    /// The task was inserted and started under the delegation lock at this generation.
    Started(u64),
    /// The drawn id was already taken; nothing was written.
    DuplicateId,
    /// The store refused the checked task; nothing was written.
    Refused(CreateResult),
    /// The lock lease could not be taken; nothing was written.
    NotStarted,
    /// The persona it is assigned to is paused; nothing was written.
    PersonaPaused,
    /// The agent already works on this task; nothing was written.
    AgentBusy(String),
}

/// Starts the `todo` task `task_id`, assigned to a persona, under `session_id`'s lock from
/// `now` for `lease_ms`, in `tx`: the dispatcher's transition, taken for one turn the host runs
/// now. Returns the lock's generation, or `None` when the task is not a persona's task to do, or
/// its persona is paused.
pub(in crate::store) fn start_locked(
    tx: &Transaction<'_>,
    task_id: &str,
    session_id: &str,
    now: i64,
    lease_ms: i64,
) -> rusqlite::Result<Option<u64>> {
    start_from_locked(tx, task_id, TaskState::Todo, session_id, now, lease_ms)
}

/// The shared start write: moves `task_id` from `from` to running under `session_id`'s lock,
/// bumping the revision and lock generation once. A manual relaunch uses `Failure` so a failed
/// task never passes through `todo`, where the automatic dispatcher could claim it before the
/// owner confirms or after a cancel (observed 2026-12-20). Returns the lock's generation, or
/// `None` when the row no longer matches; nothing is written then.
fn start_from_locked(
    tx: &Transaction<'_>,
    task_id: &str,
    from: TaskState,
    session_id: &str,
    now: i64,
    lease_ms: i64,
) -> rusqlite::Result<Option<u64>> {
    let expiry = now
        .checked_add(lease_ms)
        .filter(|_| lease_ms > 0 && !session_id.is_empty())
        .ok_or(rusqlite::Error::InvalidQuery)?;
    if !may_claim(Actor::Dispatcher, from) {
        return Ok(None);
    }
    if entrusted(tx, task_id)? {
        return Ok(None);
    }
    let row: Option<(i64, i64)> = tx
        .query_row(
            "SELECT last_lock_generation, revision FROM task WHERE id=?1 AND state=?2 AND kind='task' AND assignee_kind='persona'
             AND NOT EXISTS(SELECT 1 FROM persona p WHERE p.id=task.assignee_id AND p.state='paused')",
            params![task_id, state_name(from)],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((generation, revision)) = row else {
        return Ok(None);
    };
    let generation = u64::try_from(generation)
        .ok()
        .and_then(|g| g.checked_add(1))
        .ok_or(rusqlite::Error::InvalidQuery)?;
    let stored = i64::try_from(generation).map_err(|_| rusqlite::Error::InvalidQuery)?;
    let next = revision
        .checked_add(1)
        .ok_or(rusqlite::Error::InvalidQuery)?;
    let changed = tx.execute(
        "UPDATE task SET state='running',lock_owner=?1,lock_expiry=?2,last_lock_generation=?3,revision=?4 WHERE id=?5 AND state=?6 AND revision=?7",
        params![
            lock_owner(session_id),
            expiry,
            stored,
            next,
            task_id,
            state_name(from),
            revision
        ],
    )?;
    Ok((changed == 1).then_some(generation))
}

/// Checks the owner's manual claim preconditions in `tx` and takes the task from `from` to
/// running under `lock`. The revision, state, kind, persona assignment, declared rights,
/// unfinished predecessors and paused persona are all read in the same transaction that writes
/// the lock, so a concurrent edit cannot slip between the check and the claim.
#[allow(clippy::too_many_arguments)]
fn claim_owner_task_from(
    tx: &Transaction<'_>,
    id: &str,
    revision: u64,
    persona: &str,
    lock: &str,
    lease_ms: i64,
    from: TaskState,
    now: i64,
) -> rusqlite::Result<Option<u64>> {
    let eligible: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM task t WHERE t.id=?1 AND t.revision=?2 AND t.kind='task'
          AND t.state=?3 AND t.assignee_kind='persona'
          AND t.assignee_id=?4 AND t.required_rights='[]' AND t.lock_owner IS NULL
          AND NOT EXISTS(SELECT 1 FROM task_dependency d JOIN task p ON p.id=d.depends_on
                         WHERE d.task_id=t.id AND p.state<>'done')
          AND NOT EXISTS(SELECT 1 FROM persona p WHERE p.id=?4 AND p.state='paused'))",
        params![
            id,
            i64::try_from(revision).map_err(|_| rusqlite::Error::InvalidQuery)?,
            state_name(from),
            persona
        ],
        |row| row.get(0),
    )?;
    if !eligible {
        return Ok(None);
    }
    start_from_locked(tx, id, from, lock, now, lease_ms)
}

/// A task `t` the automatic loop may start by itself, its persona, its predecessors and the bounds
/// aside.
const STARTS_ALONE: &str = "t.kind='task' AND t.state='todo' AND t.lock_owner IS NULL
    AND t.required_rights='[]' AND t.assignee_kind='persona'
    AND NOT EXISTS(SELECT 1 FROM task_agent g WHERE g.task_id=t.id)
    AND (t.creator_kind IN ('owner','persona')
         OR (t.creator_kind='workflow'
             AND EXISTS(SELECT 1 FROM task_auto_start a WHERE a.task_id=t.id)))";

/// Blocks, for `reason`, the tasks to do that the automatic loop would start for `personas`, now
/// or once their predecessors are done: the owner puts back to do those he still wants. Their
/// titles, oldest first.
pub(in crate::store) fn block_auto_tasks(
    tx: &Transaction<'_>,
    personas: &[String],
    reason: &str,
) -> rusqlite::Result<Vec<String>> {
    let personas = serde_json::json!(personas).to_string();
    let tasks: Vec<(String, String)> = tx
        .prepare(&format!(
            "SELECT t.id, t.title FROM task t WHERE {STARTS_ALONE}
               AND t.assignee_id IN (SELECT value FROM json_each(?1)) ORDER BY t.rowid"
        ))?
        .query_map([&personas], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut titles = Vec::with_capacity(tasks.len());
    for (id, title) in tasks {
        tx.execute(
            "UPDATE task SET state='blocked', block_reason=?2, revision=revision+1 WHERE id=?1",
            params![id, reason],
        )?;
        titles.push(title);
    }
    Ok(titles)
}

impl Store {
    #[cfg(test)]
    pub(crate) async fn delegation_attempt_outcome(
        &self,
        task: String,
        generation: u64,
    ) -> Result<(String, i64), StoreError> {
        self.write(move |tx| {
            let generation = i64::try_from(generation).map_err(|_| rusqlite::Error::InvalidQuery)?;
            tx.query_row(
                "SELECT outcome,ended_at FROM delegation_attempt WHERE task_id=?1 AND generation=?2",
                params![task, generation],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
        }).await
    }

    pub(crate) async fn record_attempt_call_dispatched(
        &self,
        task: String,
        generation: u64,
        call_id: String,
        tool: String,
        read_only: bool,
        now: i64,
    ) -> Result<bool, StoreError> {
        self.write(move |tx| {
            let generation = i64::try_from(generation).map_err(|_| rusqlite::Error::InvalidQuery)?;
            Ok(tx.execute(
                "INSERT INTO delegation_attempt_call(task_id,generation,seq,call_id,tool_name,read_only,dispatched_at)
                 SELECT a.task_id,a.generation,(SELECT coalesce(max(seq),0)+1 FROM delegation_attempt_call WHERE task_id=?1 AND generation=?2),?3,?4,?5,?6 FROM delegation_attempt a JOIN task t ON t.id=a.task_id
                 WHERE a.task_id=?1 AND a.generation=?2 AND a.ended_at IS NULL
                 AND t.state='running' AND t.last_lock_generation=a.generation AND t.lock_expiry>?6",
                params![task,generation,call_id,tool,read_only,now],
            )? == 1)
        }).await
    }

    pub(crate) async fn settle_attempt_call(
        &self,
        task: String,
        generation: u64,
        call_id: String,
        outcome: &'static str,
        now: i64,
    ) -> Result<(), StoreError> {
        self.write(move |tx| {
            let generation = i64::try_from(generation).map_err(|_| rusqlite::Error::InvalidQuery)?;
            tx.execute(
                "UPDATE delegation_attempt_call SET outcome=?4,settled_at=?5
                 WHERE task_id=?1 AND generation=?2 AND seq=(SELECT min(seq) FROM delegation_attempt_call
                    WHERE task_id=?1 AND generation=?2 AND call_id=?3 AND settled_at IS NULL)
                 AND EXISTS(SELECT 1 FROM delegation_attempt WHERE task_id=?1 AND generation=?2 AND ended_at IS NULL)",
                params![task,generation,call_id,outcome,now],
            )?;
            Ok(())
        }).await
    }

    pub(crate) async fn open_delegation_attempt(
        &self,
        task: String,
        generation: u64,
        session: String,
        conversation: String,
        now: i64,
    ) -> Result<bool, StoreError> {
        self.write(move |tx| {
            let generation = i64::try_from(generation).map_err(|_| rusqlite::Error::InvalidQuery)?;
            let inserted = tx.execute(
                "INSERT INTO delegation_attempt(task_id,generation,persona,conversation_id,started_at)
                 SELECT id,last_lock_generation,assignee_id,?4,?5 FROM task
                 WHERE id=?1 AND last_lock_generation=?2 AND lock_owner=?3 AND state='running'
                   AND assignee_kind='persona'
                 ON CONFLICT(task_id,generation) DO NOTHING",
                params![task, generation, lock_owner(&session), conversation, now],
            )? == 1;
            if inserted {
                let (persona, evidence): (String, String) = tx.query_row(
                    "SELECT assignee_id,evidence FROM task WHERE id=?1", [&task],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?;
                let mut evidence: Vec<String> = serde_json::from_str(&evidence)
                    .map_err(|_| rusqlite::Error::InvalidQuery)?;
                append_evidence(&mut evidence, format!("conversation:{persona}/{conversation}"));
                tx.execute("UPDATE task SET evidence=?1 WHERE id=?2",
                    params![serde_json::Value::from(evidence).to_string(), task])?;
            }
            Ok(inserted)
        })
        .await
    }
    /// Reads the automatic-task counts in one transaction: tasks running under automatic locks
    /// in total and per persona, counted starts in `dispatcher_usage` for `bucket`, and the
    /// paused personas.
    pub(crate) fn auto_task_counts(&self, bucket: String) -> Result<AutoTaskCountsRow, StoreError> {
        self.read(move |tx| {
            let auto_prefix = format!("{LOCK_PREFIX}{AUTO_TASK_LOCK}");
            let to_usize = |value: i64| {
                usize::try_from(value)
                    .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(0, value))
            };
            let total: i64 = tx.query_row(
                "SELECT count(*) FROM task
                 WHERE state='running' AND lock_owner IS NOT NULL
                   AND substr(lock_owner,1,length(?1))=?1",
                [&auto_prefix],
                |row| row.get(0),
            )?;
            let mut running = BTreeMap::new();
            let mut statement = tx.prepare(
                "SELECT assignee_id, count(*) FROM task
                 WHERE state='running' AND assignee_kind='persona' AND assignee_id IS NOT NULL
                   AND lock_owner IS NOT NULL
                   AND substr(lock_owner,1,length(?1))=?1
                 GROUP BY assignee_id",
            )?;
            let rows = statement.query_map([&auto_prefix], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?;
            for row in rows {
                let (persona, count) = row?;
                running.insert(persona, count);
            }
            let mut started_this_hour = BTreeMap::new();
            let mut statement =
                tx.prepare("SELECT persona_id, deliveries FROM dispatcher_usage WHERE bucket=?1")?;
            let rows = statement.query_map([&bucket], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?;
            for row in rows {
                let (persona, deliveries) = row?;
                started_this_hour.insert(persona, deliveries);
            }
            let paused = tx
                .prepare("SELECT id FROM persona WHERE state='paused'")?
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<BTreeSet<_>>>()?;
            let running = running
                .into_iter()
                .map(|(persona, count)| Ok((persona, to_usize(count)?)))
                .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
            let started_this_hour = started_this_hour
                .into_iter()
                .map(|(persona, deliveries)| Ok((persona, to_usize(deliveries)?)))
                .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
            Ok(AutoTaskCountsRow {
                total_running: usize::try_from(total)
                    .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(0, total))?,
                running,
                started_this_hour,
                paused,
            })
        })
    }

    /// Starts at most one eligible task for the personas in `bounds` in one transaction,
    /// within the global `total` automatic starts running at once and each persona's resolved
    /// concurrent and UTC-hour bounds. A workflow-created task is eligible only when its
    /// workflow asked for an automatic start (`task_auto_start`); every other task carries its
    /// creator as before. Takes the oldest eligible task across personas, under
    /// `owner-task:auto:<attempt>`, and counts the committed start in `dispatcher_usage`.
    /// Nothing is written when no task starts.
    pub(crate) async fn claim_auto_task(
        &self,
        bounds: AutoTaskBounds,
        attempt: String,
        lease_ms: i64,
        clock: Arc<dyn Clock>,
    ) -> Result<Option<AutoTaskClaim>, StoreError> {
        self.write(move |tx| {
            if attempt.is_empty() || bounds.personas.is_empty() {
                return Ok(None);
            }
            let now = clock_ms(clock.as_ref()).map_err(|_| rusqlite::Error::InvalidQuery)?;
            let bucket = auto_task_usage_bucket(now);
            let auto_prefix = format!("{LOCK_PREFIX}{AUTO_TASK_LOCK}");
            let total_limit =
                i64::try_from(bounds.total).map_err(|_| rusqlite::Error::InvalidQuery)?;
            let total_running: i64 = tx.query_row(
                "SELECT count(*) FROM task
                 WHERE state='running' AND lock_owner IS NOT NULL
                   AND substr(lock_owner,1,length(?1))=?1",
                [&auto_prefix],
                |row| row.get(0),
            )?;
            if total_running >= total_limit {
                return Ok(None);
            }
            let mut unique: Vec<(String, i64, i64)> = Vec::with_capacity(bounds.personas.len());
            for (persona, (concurrent, per_hour)) in bounds.personas {
                unique.push((
                    persona,
                    i64::try_from(concurrent).map_err(|_| rusqlite::Error::InvalidQuery)?,
                    i64::try_from(per_hour).map_err(|_| rusqlite::Error::InvalidQuery)?,
                ));
            }
            let bounds_values = (0..unique.len())
                .map(|at| {
                    let base = at * 3 + 1;
                    format!("(?{},?{},?{})", base, base + 1, base + 2)
                })
                .collect::<Vec<_>>()
                .join(",");
            let prefix_at = unique.len() * 3 + 1;
            let bucket_at = prefix_at + 1;
            let sql = format!(
                "WITH bounds(persona_id, concurrent_limit, per_hour_limit) AS (VALUES {bounds_values})
                 SELECT t.id, t.assignee_id FROM task t
                 JOIN bounds b ON b.persona_id=t.assignee_id
                 WHERE {STARTS_ALONE}
                   AND NOT EXISTS(SELECT 1 FROM task_dependency d JOIN task p ON p.id=d.depends_on
                                  WHERE d.task_id=t.id AND p.state<>'done')
                   AND NOT EXISTS(SELECT 1 FROM persona p
                                  WHERE p.id=t.assignee_id AND p.state='paused')
                   AND (SELECT count(*) FROM task r
                        WHERE r.state='running' AND r.assignee_id=t.assignee_id
                          AND r.lock_owner IS NOT NULL
                          AND substr(r.lock_owner,1,length(?{prefix_at}))=?{prefix_at}) < b.concurrent_limit
                   AND coalesce((SELECT d.deliveries FROM dispatcher_usage d
                                 WHERE d.persona_id=t.assignee_id AND d.bucket=?{bucket_at}),0) < b.per_hour_limit
                 ORDER BY t.rowid LIMIT 1"
            );
            let mut values: Vec<rusqlite::types::Value> = Vec::new();
            for (persona, concurrent, per_hour) in unique {
                values.push(persona.into());
                values.push(concurrent.into());
                values.push(per_hour.into());
            }
            values.push(auto_prefix.into());
            values.push(bucket.clone().into());
            let chosen: Option<(String, String)> = tx
                .query_row(&sql, rusqlite::params_from_iter(values.iter()), |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })
                .optional()?;
            let Some((task_id, persona)) = chosen else {
                return Ok(None);
            };
            let lock = format!("{AUTO_TASK_LOCK}{attempt}");
            let Some(generation) = start_locked(tx, &task_id, &lock, now, lease_ms)? else {
                return Ok(None);
            };
            // The attempt records in its evidence that the board started it at this lock
            // generation, so a turn's close, recovery or sweep keeps the mark and a later manual
            // start of the reopened task (a new generation) is never read as a board start.
            let evidence_text: String = tx.query_row(
                "SELECT evidence FROM task WHERE id=?1",
                [&task_id],
                |row| row.get(0),
            )?;
            let mut evidence: Vec<String> = serde_json::from_str(&evidence_text)
                .map_err(|_| rusqlite::Error::InvalidQuery)?;
            let mark = format!("start:board:{generation}");
            if !evidence.contains(&mark) {
                evidence.push(mark);
                tx.execute(
                    "UPDATE task SET evidence=?1 WHERE id=?2",
                    params![serde_json::Value::from(evidence).to_string(), task_id],
                )?;
            }
            tx.execute(
                "INSERT INTO dispatcher_usage(persona_id,bucket,deliveries) VALUES (?1,?2,1)
                 ON CONFLICT(persona_id,bucket) DO UPDATE SET deliveries=deliveries+1",
                params![persona, bucket],
            )?;
            tx.execute(
                "DELETE FROM dispatcher_usage WHERE persona_id=?1 AND bucket<>?2",
                params![persona, bucket],
            )?;
            Ok(Some(AutoTaskClaim {
                task_id,
                lock,
                generation,
                persona,
            }))
        })
        .await
    }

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
            let now = clock_ms(clock.as_ref()).map_err(|_| rusqlite::Error::InvalidQuery)?;
            claim_owner_task_from(
                tx,
                &id,
                revision,
                &persona,
                &lock,
                lease_ms,
                TaskState::Todo,
                now,
            )
        })
        .await
    }

    /// Claims the failed ordinary task `id` at `revision` for an owner's confirmed relaunch,
    /// assigned to `persona` (not paused), with no required rights and every predecessor done,
    /// under `lock` for `lease_ms`. Identity, failure state, revision, rights, predecessors,
    /// pause state and the lock write are checked and written in one transaction. Returns the
    /// lock's generation, or `None` when the task is not eligible (nothing written).
    pub(crate) async fn claim_owner_relaunch(
        &self,
        id: String,
        revision: u64,
        persona: String,
        lock: String,
        lease_ms: i64,
        clock: Arc<dyn Clock>,
    ) -> Result<Option<u64>, StoreError> {
        self.write(move |tx| {
            let now = clock_ms(clock.as_ref()).map_err(|_| rusqlite::Error::InvalidQuery)?;
            claim_owner_task_from(
                tx,
                &id,
                revision,
                &persona,
                &lock,
                lease_ms,
                TaskState::Failure,
                now,
            )
        })
        .await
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
        agent: Option<AgentRecord>,
        clock: Arc<dyn Clock>,
    ) -> Result<DelegationStart, StoreError> {
        let assignee = match &input.task.assignee {
            Assignee::Persona(id) => Some(id.clone()),
            _ => None,
        };
        let checked = match check_task(input, false, false) {
            Ok(checked) => checked,
            Err(result) => return Ok(DelegationStart::Refused(result)),
        };
        self.write(move |tx| {
            if let Some(assignee) = &assignee
                && crate::store::persona::paused(tx, assignee)?
            {
                return Ok(DelegationStart::PersonaPaused);
            }
            let now = clock_ms(clock.as_ref()).map_err(|_| rusqlite::Error::InvalidQuery)?;
            if lease_ms <= 0 || session_id.is_empty() || now.checked_add(lease_ms).is_none() {
                return Ok(DelegationStart::NotStarted);
            }
            // Asked and written in one transaction: two calls at once give one work.
            if let Some(agent) = &agent {
                let running: Option<String> = tx
                    .query_row(
                        "SELECT t.id FROM task_agent g JOIN task t ON t.id=g.task_id
                         WHERE g.agent_id=?1 AND t.state='running'",
                        [&agent.id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(running) = running {
                    return Ok(DelegationStart::AgentBusy(running));
                }
            }
            match insert_task(tx, &checked)? {
                CreateResult::Created => {}
                CreateResult::DuplicateId => return Ok(DelegationStart::DuplicateId),
                other => return Ok(DelegationStart::Refused(other)),
            }
            let generation = start_locked(tx, checked.id(), &session_id, now, lease_ms)?
                .ok_or(rusqlite::Error::InvalidQuery)?;
            // After the start, which refuses a task already entrusted. What the agent answers
            // is outside text: every reader of the task sees it quoted and tainted.
            if let Some(agent) = &agent {
                tx.execute(
                    "INSERT INTO task_agent(task_id,agent_id,agent_name,mode_wanted)
                     VALUES (?1,?2,?3,?4)",
                    params![checked.id(), agent.id, agent.name, agent.mode_wanted],
                )?;
                tx.execute(
                    "INSERT INTO task_external_text(task_id) VALUES (?1)",
                    [checked.id()],
                )?;
            }
            Ok(DelegationStart::Started(generation))
        })
        .await
    }

    /// Moves the end of a running task's lock to `lease_ms` from now, if `session_id` still
    /// holds it at `generation`. Not an edit of the task: its revision stays.
    pub(crate) async fn renew_delegation_lock(
        &self,
        task_id: String,
        session_id: String,
        generation: u64,
        lease_ms: i64,
        clock: Arc<dyn Clock>,
    ) -> Result<bool, StoreError> {
        self.write(move |tx| {
            let now = clock_ms(clock.as_ref()).map_err(|_| rusqlite::Error::InvalidQuery)?;
            let generation =
                i64::try_from(generation).map_err(|_| rusqlite::Error::InvalidQuery)?;
            Ok(tx.execute(
                "UPDATE task SET lock_expiry=?4 WHERE id=?1 AND state='running'
                 AND lock_owner=?2 AND last_lock_generation=?3",
                params![
                    task_id,
                    lock_owner(&session_id),
                    generation,
                    now.saturating_add(lease_ms)
                ],
            )? == 1)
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
            let mut evidence = if close.session_id.starts_with(OWNER_TASK_LOCK) {
                let mut evidence = serde_json::from_str::<Vec<String>>(&prior_evidence)
                    .map_err(|_| rusqlite::Error::InvalidQuery)?;
                if let Some(prior) = prior_result
                    && close.target != TaskState::Done
                {
                    reason = reason.or_else(|| close.result.as_ref()?.get("error")?.as_str().map(str::to_owned));
                    result = Some(prior);
                }
                for item in close.evidence {
                    append_evidence(&mut evidence, item);
                }
                evidence
            } else {
                close.evidence
            };
            let interrupted = matches!(close.target, TaskState::Failure | TaskState::Cancelled);
            if let Some(outcome) = close_attempt(tx, &close.task_id, generation, close.now, interrupted)? {
                for item in serde_json::from_str::<Vec<String>>(&prior_evidence)
                    .map_err(|_| rusqlite::Error::InvalidQuery)? {
                    append_evidence(&mut evidence, item);
                }
                if interrupted {
                    append_evidence(&mut evidence, format!("attempt:{generation}:{outcome}"));
                    reason = Some(match reason.or_else(|| close.result.as_ref()?.get("error")?.as_str().map(str::to_owned)) {
                        Some(prior) => format!("{prior}; {outcome}"),
                        None => outcome,
                    });
                }
            }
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
            if let Some((mode, version)) = &close.agent_seen {
                tx.execute(
                    "UPDATE task_agent SET mode_real=?2,version=?3 WHERE task_id=?1",
                    params![close.task_id, mode, version],
                )?;
            }
            Ok(UpdateResult::Applied {
                revision: u64::try_from(next).map_err(|_| rusqlite::Error::InvalidQuery)?,
            })
        })
        .await
    }

    /// Fails, as the system, every delegated task still running: called by the engine's
    /// exclusive owner before any delegation of its own can start, it finds only delegations a
    /// stopped host left running, whatever their lease. Only a delegation's lock
    /// ([`LOCK_PREFIX`]) is matched: a task running under any other lock owner, and every
    /// other task, is left as it is. Returns how many were failed.
    pub(crate) async fn fail_interrupted_delegations(
        &self,
        reason: String,
        now: i64,
    ) -> Result<usize, StoreError> {
        self.write(move |tx| {
            fail_running_delegations(
                tx,
                &reason,
                "Bosco stopped before the task turn ended",
                None,
                &[],
                now,
            )
        })
        .await
    }

    /// Fails, as the system, every running task under a delegation lock whose expiry is
    /// earlier than `margin_ms` before `clock`'s time, with `reason` as its result and reason.
    /// A task whose lock expired within the margin or has not expired is left running. Returns
    /// how many were failed.
    pub(crate) async fn fail_expired_delegations(
        &self,
        reason: String,
        margin_ms: i64,
        alive: Vec<String>,
        clock: Arc<dyn Clock>,
    ) -> Result<usize, StoreError> {
        self.write(move |tx| {
            let now = clock_ms(clock.as_ref()).map_err(|_| rusqlite::Error::InvalidQuery)?;
            let cutoff = now
                .checked_sub(margin_ms)
                .ok_or(rusqlite::Error::InvalidQuery)?;
            fail_running_delegations(tx, &reason, &reason, Some(cutoff), &alive, now)
        })
        .await
    }

    /// Sets task `task_id` running under a bare `session_id` lock, already expired, as an
    /// earlier worker design left it: a running task recovery of delegations must leave alone.
    #[cfg(test)]
    pub(crate) async fn run_under_bare_session_lock(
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
