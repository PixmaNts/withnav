//! The state of a whole persona: its pause, the runs that pause held, the scheduled tasks it puts off,
//! and its retirement before its data is erased. Each write is one transaction, so a persona is
//! never seen retired with a task or a right left behind.
#![allow(clippy::disallowed_macros)]

use bosco_core::definitions::blocks;
use bosco_core::definitions::workflow::{StepKind, Task, Workflow};
use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;

use super::admission::pinned_allowance_ms;
use super::{Store, StoreError};
use crate::engine::{NamedUse, PersonaResumed, PersonaRetired, PersonaUse};

/// A recurring scheduled task's first occurrence after `?1`, those it missed skipped.
pub(super) const NEXT_DUE_AFTER: &str = "next_due+((?1-next_due)/interval_ms+1)*interval_ms";

/// The `kv_entry` owner kind and key keeping when a pause began, in Unix milliseconds. Runs held
/// before that instant were held for another reason (an invalid workflow) and are never released
/// by a resume.
const PAUSE: &str = "persona.pause";
const SINCE: &str = "since";

/// The `kv_entry` owner kind and key keeping what the host still has to erase of a retired
/// persona, written with the retirement itself and dropped once it is done.
const DELETION: &str = "persona.deletion";
const RECORD: &str = "record";

/// How long a due one-shot scheduled task of a paused persona is put off, again and again, until the
/// persona is resumed.
const PUT_OFF_MS: i64 = 60_000;

fn set_state(tx: &Transaction<'_>, id: &str, state: &str) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO persona(id,state) VALUES (?1,?2)
         ON CONFLICT(id) DO UPDATE SET state=excluded.state",
        params![id, state],
    )?;
    Ok(())
}

pub(super) fn paused(tx: &Transaction<'_>, id: &str) -> rusqlite::Result<bool> {
    tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM persona WHERE id=?1 AND state='paused')",
        [id],
        |r| r.get(0),
    )
}

/// The assignees the steps of the workflow `definition`, at any depth, create or find tasks
/// for, as written.
pub(super) fn assignees(definition: &Value) -> Vec<String> {
    let Ok(workflow) = Workflow::read(definition) else {
        return Vec::new();
    };
    blocks::all(&workflow.steps)
        .into_iter()
        .filter_map(|step| match &step.kind {
            StepKind::Task(Task::Create(create)) => Some(create.assignee.clone()),
            StepKind::Task(Task::Find(find)) => find.assignee.clone(),
            StepKind::FindTasks(find) => find.criteria.assignee.clone(),
            _ => None,
        })
        .collect()
}

/// Whether a step of `definition` creates or finds tasks assigned to persona `id`.
fn assigns(definition: &Value, id: &str) -> bool {
    assignees(definition)
        .iter()
        .any(|text| text.strip_prefix("persona:").unwrap_or(text) == id)
}

fn named(tx: &Transaction<'_>, sql: &str, id: &str) -> rusqlite::Result<Vec<NamedUse>> {
    tx.prepare(sql)?
        .query_map([id], |r| {
            Ok(NamedUse {
                id: r.get(0)?,
                title: r.get(1)?,
            })
        })?
        .collect()
}

/// The tasks a retirement gives to the owner: neither finished nor held by a turn.
const OPEN: &str =
    "assignee_kind='persona' AND assignee_id=?1 AND state IN ('todo','waiting','blocked')";

fn persona_use(tx: &Transaction<'_>, id: &str) -> rusqlite::Result<PersonaUse> {
    let running_tasks = named(
        tx,
        "SELECT id,title FROM task WHERE state='running' AND assignee_kind='persona'
         AND assignee_id=?1 ORDER BY id",
        id,
    )?;
    let scheduled_tasks = named(
        tx,
        "SELECT id,title FROM scheduled_task WHERE state='active' AND persona=?1 ORDER BY id",
        id,
    )?;
    let mut workflows = Vec::new();
    let mut statement = tx.prepare(
        "SELECT w.id, w.persona_id, v.definition FROM workflow w
         LEFT JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=w.id
              AND v.version=w.active_version
         WHERE w.active_version IS NOT NULL AND (w.state<>'disabled' OR EXISTS (SELECT 1 FROM run r
              WHERE r.workflow_id=w.id AND r.state IN ('queued','running','waiting')))
         ORDER BY w.id",
    )?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let workflow: String = row.get(0)?;
        let linked: Option<String> = row.get(1)?;
        let definition: Option<String> = row.get(2)?;
        let definition = definition
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .unwrap_or_default();
        if linked.as_deref() == Some(id) || definition["persona"] == *id || assigns(&definition, id)
        {
            workflows.push(workflow);
        }
    }
    let open_tasks: i64 = tx.query_row(
        &format!("SELECT count(*) FROM task WHERE {OPEN}"),
        [id],
        |r| r.get(0),
    )?;
    Ok(PersonaUse {
        running_tasks,
        workflows,
        scheduled_tasks,
        open_tasks: open_tasks.unsigned_abs(),
    })
}

/// Queues, on its workflow's active version, each run held for an event received since `since`
/// by an enabled workflow of `id`.
fn release(tx: &Transaction<'_>, id: &str, since: i64) -> rusqlite::Result<PersonaResumed> {
    let held: Vec<(String, String)> = tx
        .prepare(
            "SELECT r.id, r.workflow_id FROM run r
             JOIN workflow w ON w.id=r.workflow_id
             JOIN event e ON e.admission_id=r.event_admission_id
             JOIN subscription s ON s.workflow_id=w.id AND s.kind=e.kind
                  AND s.kind_version=e.kind_version
             WHERE r.state='held' AND w.persona_id=?1 AND w.state='enabled'
               AND w.active_version IS NOT NULL AND e.received>=?2
             ORDER BY r.admission_sequence, r.id",
        )?
        .query_map(params![id, since], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut released_runs = 0;
    for (run, workflow) in held {
        let allowance = pinned_allowance_ms(tx, &workflow)?;
        released_runs += tx.execute(
            "UPDATE run SET state='queued', remaining_allowance_ms=?2,
               definition_version=(SELECT active_version FROM workflow WHERE id=run.workflow_id)
             WHERE id=?1 AND state='held'",
            params![run, allowance],
        )?;
    }
    Ok(PersonaResumed {
        released_runs,
        sources: Vec::new(),
    })
}

impl Store {
    pub(crate) async fn pause_persona(&self, id: String, now: i64) -> Result<(), StoreError> {
        self.write(move |tx| {
            if paused(tx, &id)? {
                return Ok(());
            }
            set_state(tx, &id, "paused")?;
            let since = now.to_string();
            tx.execute(
                "INSERT INTO kv_entry(owner_kind,owner_id,key,size,value)
                 VALUES (?1,?2,?3,length(?4),?4)
                 ON CONFLICT(owner_kind,owner_id,key) DO UPDATE
                 SET size=excluded.size, value=excluded.value",
                params![PAUSE, id, SINCE, since],
            )?;
            Ok(())
        })
        .await
    }

    pub(crate) async fn resume_persona(&self, id: String) -> Result<PersonaResumed, StoreError> {
        self.write(move |tx| {
            if !paused(tx, &id)? {
                return Ok(PersonaResumed::default());
            }
            set_state(tx, &id, "enabled")?;
            let since: Option<i64> = tx
                .query_row(
                    "DELETE FROM kv_entry WHERE owner_kind=?1 AND owner_id=?2 AND key=?3
                     RETURNING CAST(value AS INTEGER)",
                    params![PAUSE, id, SINCE],
                    |r| r.get(0),
                )
                .optional()?;
            let mut resumed = since.map_or(Ok(PersonaResumed::default()), |since| {
                release(tx, &id, since)
            })?;
            // Runs that waited in the queue may start too: their sources are to be driven.
            resumed.sources = tx
                .prepare(
                    "SELECT DISTINCT e.source_id FROM run r JOIN workflow w ON w.id=r.workflow_id
                     JOIN event e ON e.admission_id=r.event_admission_id
                     WHERE r.state='queued' AND w.persona_id=?1 ORDER BY e.source_id",
                )?
                .query_map([&id], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(resumed)
        })
        .await
    }

    pub(crate) fn paused_personas(&self) -> Result<BTreeSet<String>, StoreError> {
        self.read(|tx| {
            tx.prepare("SELECT id FROM persona WHERE state='paused'")?
                .query_map([], |r| r.get(0))?
                .collect()
        })
    }

    pub(crate) fn persona_use(&self, id: String) -> Result<PersonaUse, StoreError> {
        self.read(move |tx| persona_use(tx, &id))
    }

    pub(crate) async fn retire_persona(
        &self,
        id: String,
        record: String,
        now: i64,
    ) -> Result<PersonaRetired, StoreError> {
        self.write(move |tx| {
            let found = persona_use(tx, &id)?;
            if !found.is_free() {
                return Ok(PersonaRetired::InUse(found));
            }
            let tasks = tx.execute(
                &format!(
                    "UPDATE task SET assignee_kind='owner', assignee_id=NULL, revision=revision+1
                     WHERE {OPEN}"
                ),
                [&id],
            )?;
            let grants = tx.execute(
                "UPDATE grant_right SET revoked_at=?2
                 WHERE holder_kind='persona' AND holder_id=?1 AND revoked_at IS NULL",
                params![id, now],
            )?;
            set_state(tx, &id, "paused")?;
            tx.execute(
                "INSERT INTO kv_entry(owner_kind,owner_id,key,size,value)
                 VALUES (?1,?2,?3,length(?4),?4)
                 ON CONFLICT(owner_kind,owner_id,key) DO UPDATE
                 SET size=excluded.size, value=excluded.value",
                params![DELETION, id, RECORD, record],
            )?;
            Ok(PersonaRetired::Done {
                tasks: tasks as u64,
                grants: grants as u64,
            })
        })
        .await
    }

    /// The records of the retired personas, by id.
    pub(crate) fn persona_deletions(&self) -> Result<BTreeMap<String, String>, StoreError> {
        self.read(|tx| {
            tx.prepare("SELECT owner_id,value FROM kv_entry WHERE owner_kind=?1 AND key=?2")?
                .query_map([DELETION, RECORD], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect()
        })
    }

    pub(crate) async fn forget_retired_persona(&self, id: String) -> Result<(), StoreError> {
        self.write(move |tx| {
            // Without a record the persona was not retired: a pause of the owner's stays.
            if tx.execute(
                "DELETE FROM kv_entry WHERE owner_kind=?1 AND owner_id=?2",
                params![DELETION, id],
            )? == 0
            {
                return Ok(());
            }
            tx.execute("UPDATE persona SET state='enabled' WHERE id=?1", [&id])?;
            tx.execute(
                "DELETE FROM kv_entry WHERE owner_kind=?1 AND owner_id=?2",
                params![PAUSE, id],
            )?;
            Ok(())
        })
        .await
    }

    /// Puts off the due scheduled tasks of paused personas so a claim does not see them: a recurring
    /// one moves to its next occurrence after `now`, those it missed skipped; a one-shot, which
    /// has no other occurrence, is asked again shortly. Returns how many were put off.
    pub(crate) async fn put_off_paused_scheduled_tasks(
        &self,
        now: i64,
    ) -> Result<usize, StoreError> {
        let due = "state='active' AND next_due<=?1
             AND EXISTS(SELECT 1 FROM persona p WHERE p.id=scheduled_task.persona AND p.state='paused')";
        // Read first: the scheduled task loop asks at each wake, and a write job for nothing would take
        // the writer's turn.
        let any: bool = self.read(move |tx| {
            tx.query_row(
                &format!("SELECT EXISTS(SELECT 1 FROM scheduled_task WHERE {due})"),
                [now],
                |r| r.get(0),
            )
        })?;
        if !any {
            return Ok(0);
        }
        self.write(move |tx| {
            tx.execute(
                &format!(
                    "UPDATE scheduled_task SET next_due=CASE WHEN interval_ms IS NULL THEN ?1+?2
                       ELSE {NEXT_DUE_AFTER} END
                     WHERE {due}"
                ),
                params![now, PUT_OFF_MS],
            )
        })
        .await
    }
}
