//! Private in-memory storage for one replayed preview: the production schema, seeded with the
//! read snapshot's candidate, inputs and relevant state, then driven and queried through the
//! production store operations. No live path, writer lock, sidecar or live connection is shared.
#![allow(clippy::disallowed_macros)]

use std::collections::BTreeSet;

use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

use super::super::effects::tool::ToolTarget;
use super::super::{Store, StoreError};
use super::{
    ReplayInput, ReplayInputSnapshot, ReplayKindDefinition, ReplaySeenKey, ReplayTaskRow,
    ReplayWaitingKey,
};

/// A private run as its replay report reads it after the driver stopped or finished it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ReplayRunSnapshot {
    pub(crate) state: String,
    pub(crate) next_node: Option<String>,
    pub(crate) iteration: i64,
    pub(crate) failure_cause: Option<String>,
    pub(crate) outputs: Vec<(String, Option<String>)>,
    pub(crate) nodes: Vec<(String, i64, Option<String>)>,
}

/// One task a private run created, as a test case compares it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReplayCreatedTask {
    pub(crate) title: String,
    pub(crate) assignee: String,
    pub(crate) category: String,
}

impl Store {
    /// Open a private in-memory store with the existing schema and seed it directly from one
    /// snapshot, without cloning the snapshot or leaving the memory connection.
    pub(crate) fn replay_private_store(snapshot: &ReplayInputSnapshot) -> Result<Self, StoreError> {
        let store = Self::open_memory()?;
        {
            let memory = store
                .memory
                .as_ref()
                .ok_or(StoreError::Input("not an in-memory store"))?;
            let mut connection = memory.lock().unwrap_or_else(|e| e.into_inner());
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            seed_replay(&transaction, snapshot)?;
            transaction.commit()?;
        }
        Ok(store)
    }

    /// Add one queued run of the candidate version for the retained input `input`. The event
    /// rows were seeded once, so a second run pointing at the same input would still reuse the
    /// one stored event row rather than admitting or copying it again.
    pub(crate) async fn enqueue_replay_run(
        &self,
        admission_id: i64,
        admission_sequence: i64,
        workflow_id: String,
        version: i64,
        allowance_ms: i64,
    ) -> Result<String, StoreError> {
        self.write(move |tx| {
            let run_id = format!("replay:{admission_id}:{workflow_id}");
            tx.execute(
                "INSERT INTO run(id,event_admission_id,workflow_id,definition_version,
                                 state,admission_sequence,remaining_allowance_ms)
                 VALUES (?1,?2,?3,?4,'queued',?5,?6)",
                params![
                    run_id,
                    admission_id,
                    workflow_id,
                    version,
                    admission_sequence,
                    allowance_ms
                ],
            )?;
            Ok(run_id)
        })
        .await
    }

    /// Stop a replay run that reached an unsupported or interactive step before executing it.
    /// The run leaves the queue without failing, so later events see the same workflow enabled.
    pub(crate) async fn stop_replay_run(
        &self,
        run_id: String,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        self.write(move |tx| {
            tx.execute(
                "UPDATE run SET state='stopped', claim_owner=NULL, claim_expiry=NULL,
                        finished_at=?1
                 WHERE id=?2 AND state='running'",
                params![now_ms, run_id],
            )?;
            Ok(())
        })
        .await
    }

    /// Reset the private workflow's failure streak after one event so a simulated failure never
    /// invalidates the workflow or creates an incident for later events.
    pub(crate) async fn reset_replay_workflow(
        &self,
        workflow_id: String,
    ) -> Result<(), StoreError> {
        self.write(move |tx| {
            tx.execute(
                "UPDATE workflow SET state='enabled', failure_streak=0 WHERE id=?1",
                [workflow_id],
            )?;
            Ok(())
        })
        .await
    }

    /// Give the private workflow version the right to call each tool its steps name, as an
    /// approval would. A test-case run goes through the production dispatch check, which refuses
    /// a call without it; the canned tool port answers instead of any host tool.
    pub(crate) async fn grant_replay_tool_rights(
        &self,
        workflow_id: String,
        version: i64,
        tools: Vec<ToolTarget>,
    ) -> Result<(), StoreError> {
        self.write(move |tx| {
            for target in tools {
                let (target_kind, tool) = target.right();
                tx.execute(
                    "INSERT INTO grant_right(id,holder_kind,holder_id,target_kind,target_id,
                                             right_name,provenance,definition_kind,definition_id,
                                             definition_version)
                     VALUES (?1,'workflow',?2,?3,?4,?5,'definition','workflow',?2,?6)",
                    params![
                        format!("workflow:{workflow_id}@{version}:{tool}"),
                        workflow_id,
                        target_kind,
                        tool,
                        crate::store::effects::tool::CALL,
                        version
                    ],
                )?;
            }
            Ok(())
        })
        .await
    }

    /// The tasks the private run created, in creation order: title, assignee (`owner` or
    /// `persona:<id>`) and category. The private store starts empty, so every task is the run's.
    pub(crate) fn replay_created_tasks(&self) -> Result<Vec<ReplayCreatedTask>, StoreError> {
        self.read(|tx| {
            tx.prepare("SELECT title,assignee_kind,assignee_id,category FROM task ORDER BY rowid")?
                .query_map([], |row| {
                    let kind: String = row.get(1)?;
                    let id: Option<String> = row.get(2)?;
                    Ok(ReplayCreatedTask {
                        title: row.get(0)?,
                        assignee: match id {
                            Some(id) => format!("{kind}:{id}"),
                            None => kind,
                        },
                        category: row.get(3)?,
                    })
                })?
                .collect()
        })
    }

    /// Read the run row, declared outputs and committed node results of `run_id`, in one private
    /// read transaction.
    pub(crate) fn replay_run_snapshot(
        &self,
        run_id: String,
    ) -> Result<Option<ReplayRunSnapshot>, StoreError> {
        self.read(move |tx| {
            let row: Option<(String, Option<String>, Option<String>, i64)> = tx
                .query_row(
                    "SELECT state,next_node,failure_cause,iteration FROM run WHERE id=?1",
                    [&run_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            let Some((state, next_node, failure_cause, iteration)) = row else {
                return Ok(None);
            };
            let outputs = tx
                .prepare("SELECT name,value FROM output WHERE run_id=?1 ORDER BY id")?
                .query_map([&run_id], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let nodes = tx
                .prepare("SELECT node_id,iteration,result FROM node_result WHERE run_id=?1 ORDER BY rowid")?
                .query_map([&run_id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(Some(ReplayRunSnapshot {
                state,
                next_node,
                iteration,
                failure_cause,
                outputs,
                nodes,
            }))
        })
    }
}

/// Seed the private store from one read snapshot. All copied data is bounded to the snapshot's
/// own fields; no live table is read here.
fn seed_replay(tx: &Transaction<'_>, snapshot: &ReplayInputSnapshot) -> rusqlite::Result<()> {
    // Task rows may reference their parent in any order; defer only that check inside this
    // private seeding transaction.
    tx.execute_batch("PRAGMA defer_foreign_keys=ON;")?;
    let persona = snapshot.definition["persona"].as_str().unwrap_or_default();
    tx.execute(
        "INSERT INTO persona(id,state) VALUES (?1,'enabled') ON CONFLICT(id) DO NOTHING",
        [persona],
    )?;
    // Store the exact canonical bytes the proposed hash binds, not a re-spelled encoding.
    let canonical = assistant_core::canonical::encode(&snapshot.definition)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
    let definition_text = String::from_utf8(canonical.bytes)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
    tx.execute(
        "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition)
         VALUES ('workflow',?1,?2,?3,?4)",
        params![
            snapshot.workflow_id,
            snapshot.proposed_version,
            snapshot.proposed_hash,
            definition_text
        ],
    )?;
    for kind in &snapshot.kind_definitions {
        seed_kind(tx, kind)?;
    }
    let mode = snapshot.definition["mode"].as_str().unwrap_or("parallel");
    tx.execute(
        "INSERT INTO workflow(id,persona_id,mode,state,active_version)
         VALUES (?1,?2,?3,'enabled',?4)",
        params![
            snapshot.workflow_id,
            persona,
            mode,
            snapshot.proposed_version
        ],
    )?;
    let mut sources = BTreeSet::new();
    for input in &snapshot.inputs {
        sources.insert(input.source_id.as_str());
    }
    for source in sources {
        tx.execute(
            "INSERT INTO source(id,kind) VALUES (?1,'replay') ON CONFLICT(id) DO NOTHING",
            [source],
        )?;
    }
    for task in &snapshot.tasks {
        seed_task(tx, task)?;
    }
    for key in &snapshot.waiting_keys {
        seed_waiting_key(tx, key)?;
    }
    for key in &snapshot.seen_keys {
        seed_seen_key(tx, key)?;
    }
    for input in &snapshot.inputs {
        seed_event(tx, input, snapshot.snapshot_ms)?;
    }
    Ok(())
}

fn seed_kind(tx: &Transaction<'_>, kind: &ReplayKindDefinition) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition)
         VALUES ('event_kind',?1,?2,?3,?4)
         ON CONFLICT(target_kind,target_id,version) DO NOTHING",
        params![kind.id, kind.version, kind.content_hash, kind.definition],
    )?;
    Ok(())
}

fn seed_task(tx: &Transaction<'_>, task: &ReplayTaskRow) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,
                          creator_kind,creator_id,parent_id,required_rights,due_at,expires_at,
                          data,source_label,result,evidence,waiting_for,block_reason,wake_reason,
                          lock_owner,lock_expiry,last_lock_generation,ever_terminal,revision,
                          interrupted_task_id,interrupted_generation)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,
                 ?22,?23,?24,?25,?26,?27,?28)",
        params![
            task.id,
            task.title,
            task.description,
            task.kind,
            task.category,
            task.state,
            task.assignee_kind,
            task.assignee_id,
            task.creator_kind,
            task.creator_id,
            task.parent_id,
            task.required_rights,
            task.due_at,
            task.expires_at,
            task.data,
            task.source_label,
            task.result,
            task.evidence,
            task.waiting_for,
            task.block_reason,
            task.wake_reason,
            task.lock_owner,
            task.lock_expiry,
            task.last_lock_generation,
            task.ever_terminal,
            task.revision,
            task.interrupted_task_id,
            task.interrupted_generation
        ],
    )?;
    Ok(())
}

fn seed_waiting_key(tx: &Transaction<'_>, key: &ReplayWaitingKey) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO waiting_task_key(task_id,key,value) VALUES (?1,?2,?3)",
        params![key.task_id, key.key, key.value],
    )?;
    Ok(())
}

fn seed_seen_key(tx: &Transaction<'_>, key: &ReplaySeenKey) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO seen_key(seq,workflow_id,set_name,key,added_at,run_id)
         VALUES (?1,?2,?3,?4,?5,?6)",
        params![
            key.seq,
            key.workflow_id,
            key.set_name,
            key.key,
            key.added_at,
            key.run_id
        ],
    )?;
    Ok(())
}

fn seed_event(tx: &Transaction<'_>, input: &ReplayInput, received_ms: i64) -> rusqlite::Result<()> {
    let payload = input.payload.to_string();
    tx.execute(
        "INSERT INTO event(admission_id,source_id,event_id,kind,kind_version,trust,occurred,
                           received,admission_sequence,content_hash,payload,evidence)
         VALUES (?1,?2,?3,?4,?5,'external',?6,?7,?8,?9,?10,NULL)",
        params![
            input.admission_id,
            input.source_id,
            input.event_id,
            input.kind,
            input.kind_version,
            input.occurred,
            received_ms,
            input.admission_sequence,
            input.content_hash,
            payload
        ],
    )?;
    Ok(())
}
