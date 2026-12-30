//! The private in-memory store of one test case: the production schema seeded with the proposed
//! workflow, the event kinds it reads and the case's event as one queued run, then driven and
//! read back through the production store operations. It shares nothing with the live store.
#![allow(clippy::disallowed_macros)]

use bosco_core::api::web::Diagnostic;
use rusqlite::{Transaction, params};
use serde_json::Value;

use super::effects::{CALL, ToolTarget};
use super::{Store, StoreError};

/// The only run of a private store.
const RUN: &str = "case";

/// An open workflow proposal: all a test-case run needs from the live store.
#[derive(Clone)]
pub(crate) struct ProposalSnapshot {
    pub(crate) workflow_id: String,
    pub(crate) proposed_version: i64,
    pub(crate) proposed_hash: String,
    /// The proposed canonical definition.
    pub(crate) definition: Value,
    pub(crate) kind_definitions: Vec<KindDefinition>,
}

/// One approved event kind definition the case's event is read and typed with.
#[derive(Clone)]
pub(crate) struct KindDefinition {
    pub(crate) id: String,
    pub(crate) version: i64,
    pub(crate) content_hash: String,
    pub(crate) definition: String,
}

/// Why a proposal takes no test case.
pub(crate) enum Untestable {
    /// No open proposal of a version has this id.
    Missing,
    /// It offers a source.
    NotWorkflow,
    Blocked(Vec<Diagnostic>),
}

/// The event one case runs on, already checked against the proposal.
pub(crate) struct CaseEvent {
    pub(crate) source_id: &'static str,
    pub(crate) kind: String,
    pub(crate) kind_version: i64,
    pub(crate) occurred: String,
    pub(crate) payload: Value,
}

/// The private run once the driver stopped or finished it.
pub(crate) struct CaseRun {
    pub(crate) state: String,
    pub(crate) next_node: Option<String>,
    pub(crate) failure_cause: Option<String>,
    pub(crate) outputs: Vec<(String, Option<String>)>,
}

/// One task a private run created, as a test case compares it.
pub(crate) struct CreatedTask {
    pub(crate) title: String,
    pub(crate) assignee: String,
    pub(crate) category: String,
}

impl Store {
    /// Open the private store of one case. The version gets the right to call each of `tools`,
    /// as an approval would: the run goes through the production dispatch check, and canned
    /// ports answer instead of any host tool.
    pub(crate) async fn test_case_store(
        snapshot: ProposalSnapshot,
        event: CaseEvent,
        tools: Vec<ToolTarget>,
        allowance_ms: i64,
        now_ms: i64,
    ) -> Result<Self, StoreError> {
        let store = Self::open_memory()?;
        store
            .write(move |tx| {
                seed_workflow(tx, &snapshot, &tools)?;
                seed_run(tx, &snapshot, &event, allowance_ms, now_ms)
            })
            .await?;
        Ok(store)
    }

    /// The tasks the private run created, in creation order: the private store starts with none.
    pub(crate) fn test_case_tasks(&self) -> Result<Vec<CreatedTask>, StoreError> {
        self.read(|tx| {
            tx.prepare("SELECT title,assignee_kind,assignee_id,category FROM task ORDER BY rowid")?
                .query_map([], |row| {
                    let kind: String = row.get(1)?;
                    let id: Option<String> = row.get(2)?;
                    Ok(CreatedTask {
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

    /// The run row and declared outputs of the private run.
    pub(crate) fn test_case_run(&self) -> Result<CaseRun, StoreError> {
        self.read(|tx| {
            let outputs = tx
                .prepare("SELECT name,value FROM output WHERE run_id=?1 ORDER BY id")?
                .query_map([RUN], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            tx.query_row(
                "SELECT state,next_node,failure_cause FROM run WHERE id=?1",
                [RUN],
                |row| {
                    Ok(CaseRun {
                        state: row.get(0)?,
                        next_node: row.get(1)?,
                        failure_cause: row.get(2)?,
                        outputs,
                    })
                },
            )
        })
    }
}

/// The candidate as the enabled, active version, with its event kinds and tool rights.
fn seed_workflow(
    tx: &Transaction<'_>,
    snapshot: &ProposalSnapshot,
    tools: &[ToolTarget],
) -> rusqlite::Result<()> {
    let persona = snapshot.definition["persona"].as_str().unwrap_or_default();
    tx.execute(
        "INSERT INTO persona(id,state) VALUES (?1,'enabled')",
        [persona],
    )?;
    // Store the exact canonical bytes the proposed hash binds, not a re-spelled encoding.
    let canonical = bosco_core::canonical::encode(&snapshot.definition)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
    let definition = String::from_utf8(canonical.bytes)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
    tx.execute(
        "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition)
         VALUES ('workflow',?1,?2,?3,?4)",
        params![
            snapshot.workflow_id,
            snapshot.proposed_version,
            snapshot.proposed_hash,
            definition
        ],
    )?;
    for kind in &snapshot.kind_definitions {
        tx.execute(
            "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition)
             VALUES ('event_kind',?1,?2,?3,?4)",
            params![kind.id, kind.version, kind.content_hash, kind.definition],
        )?;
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
    for target in tools {
        let (target_kind, tool) = target.right();
        tx.execute(
            "INSERT INTO grant_right(id,holder_kind,holder_id,target_kind,target_id,
                                     right_name,definition_kind,definition_id,definition_version)
             VALUES (?1,'workflow',?2,?3,?4,?5,'workflow',?2,?6)",
            params![
                format!("{target_kind}:{tool}"),
                snapshot.workflow_id,
                target_kind,
                tool,
                CALL,
                snapshot.proposed_version
            ],
        )?;
    }
    Ok(())
}

fn seed_run(
    tx: &Transaction<'_>,
    snapshot: &ProposalSnapshot,
    event: &CaseEvent,
    allowance_ms: i64,
    now_ms: i64,
) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO source(id,kind) VALUES (?1,'test')",
        [event.source_id],
    )?;
    tx.execute(
        "INSERT INTO event(admission_id,source_id,event_id,kind,kind_version,trust,occurred,
                           received,admission_sequence,content_hash,payload)
         VALUES (1,?1,?2,?3,?4,'external',?5,?6,1,?2,?7)",
        params![
            event.source_id,
            RUN,
            event.kind,
            event.kind_version,
            event.occurred,
            now_ms,
            event.payload.to_string()
        ],
    )?;
    tx.execute(
        "INSERT INTO run(id,event_admission_id,workflow_id,definition_version,state,
                         admission_sequence,remaining_allowance_ms)
         VALUES (?1,1,?2,?3,'queued',1,?4)",
        params![
            RUN,
            snapshot.workflow_id,
            snapshot.proposed_version,
            allowance_ms
        ],
    )?;
    Ok(())
}
