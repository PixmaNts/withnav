//! Task insertion and loading on the store writer transaction.

use super::*;
use crate::kanban::{CreateResult, CreateTask, IncidentIdentity};
use assistant_core::execution::Claim;
use assistant_core::kanban::{Assignee, Creator, TaskKind, may_create, task::Task};
use rusqlite::types::Type;

fn json(value: &serde_json::Value) -> String {
    value.to_string()
}
fn string_list(value: &[String]) -> String {
    serde_json::to_string(value).expect("string list serialization")
}
fn decode_value(text: String) -> rusqlite::Result<serde_json::Value> {
    serde_json::from_str(&text)
        .map_err(|error| rusqlite::Error::FromSqlConversionFailure(0, Type::Text, Box::new(error)))
}
fn decode_list(text: String) -> rusqlite::Result<Vec<String>> {
    serde_json::from_str(&text)
        .map_err(|error| rusqlite::Error::FromSqlConversionFailure(0, Type::Text, Box::new(error)))
}

fn kind_name(kind: TaskKind) -> &'static str {
    match kind {
        TaskKind::Task => "task",
        TaskKind::Suggestion => "suggestion",
        TaskKind::Incident => "incident",
    }
}

/// A task checked against every rule that needs no stored state, ready for [`insert_task`].
pub(in crate::store) struct CheckedTask {
    task: Task,
    assignee_kind: &'static str,
    assignee_id: Option<String>,
    creator_kind: &'static str,
    creator_id: Option<String>,
    incident_id: Option<String>,
    incident_generation: Option<i64>,
    /// The title and description come from outside text (an event), whoever created the task.
    external_text: bool,
    /// The task's workflow asked for an automatic start.
    auto_start: bool,
    /// The task's creation asked for its result to be sent to the owner on Telegram.
    result_request: bool,
    /// The predecessor tasks this task waits for, each named by id.
    after: Vec<String>,
}

impl CheckedTask {
    pub(super) fn id(&self) -> &str {
        &self.task.id
    }
}

/// Check `input` against the rules that need no stored state: who may create what, and the
/// fields a new task must or must not have. The caller supplies authenticated creator identity;
/// no request body may choose it.
pub(in crate::store) fn check_task(
    input: CreateTask,
    external_text: bool,
    auto_start: bool,
) -> Result<CheckedTask, CreateResult> {
    let result_request = input.result_request;
    let after = input.after;
    if assistant_core::kanban::valid_dependencies(&after).is_err() {
        return Err(CreateResult::Invalid);
    }
    let task = input.task;
    if task.creator != input.creator
        || !may_create(
            &input.creator,
            &task.assignee,
            task.kind,
            task.state,
            &input.coordinator,
        )
    {
        return Err(CreateResult::Refused);
    }
    if task.id.is_empty()
        || input.coordinator.is_empty()
        || task.revision != 0
        || task.ever_terminal
        || task.last_lock_generation != 0
        || task.lock.is_some()
        || task.result.is_some()
        || task.block_reason.is_some()
        || task.wake_reason.is_some()
        || (task.state != TaskState::Waiting && task.waiting_for.is_some())
        || matches!(&task.assignee, Assignee::Persona(id) if id.is_empty())
        || matches!(&input.creator, Creator::Persona(id) if id.is_empty())
        || matches!(&input.creator, Creator::Workflow { linked_persona } if linked_persona.is_empty())
        || task
            .parent
            .as_ref()
            .is_some_and(|parent| parent.is_empty() || parent == &task.id)
        || (task.kind != TaskKind::Suggestion && task.expires_at_ms.is_some())
    {
        return Err(CreateResult::Invalid);
    }
    let (incident_id, incident_generation) = match input.incident {
        Some(IncidentIdentity::TaskInterruption {
            task_id,
            generation,
        }) if task.kind == TaskKind::Incident
            && input.creator == Creator::Watchdog
            && task_id != task.id
            && !task_id.is_empty()
            && generation > 0 =>
        {
            match i64::try_from(generation) {
                Ok(g) => (Some(task_id), Some(g)),
                Err(_) => return Err(CreateResult::Invalid),
            }
        }
        Some(_) => return Err(CreateResult::Invalid),
        None => (None, None),
    };
    if task.kind == TaskKind::Incident && incident_id.is_none() {
        return Err(CreateResult::Invalid);
    }
    if task.state == TaskState::Waiting
        && task
            .waiting_for
            .as_ref()
            .and_then(serde_json::Value::as_object)
            .is_none()
    {
        return Err(CreateResult::Invalid);
    }
    let (assignee_kind, assignee_id) = match &task.assignee {
        Assignee::Owner => ("owner", None),
        Assignee::Unassigned => ("unassigned", None),
        Assignee::Persona(id) => ("persona", Some(id.clone())),
    };
    let (creator_kind, creator_id) = match &input.creator {
        Creator::Owner => ("owner", None),
        Creator::Persona(id) => ("persona", Some(id.clone())),
        Creator::Workflow { linked_persona } => ("workflow", Some(linked_persona.clone())),
        Creator::Watchdog => ("watchdog", None),
        Creator::EffectRecovery => ("effect_recovery", None),
        Creator::WorkflowFailure => ("workflow_failure", None),
    };
    Ok(CheckedTask {
        task,
        assignee_kind,
        assignee_id,
        creator_kind,
        creator_id,
        incident_id,
        incident_generation,
        external_text,
        auto_start,
        result_request,
        after,
    })
}

/// Insert a checked task in `tx`. Anything but [`CreateResult::Created`] wrote nothing.
pub(in crate::store) fn insert_task(
    tx: &Transaction<'_>,
    checked: &CheckedTask,
) -> rusqlite::Result<CreateResult> {
    let CheckedTask {
        task,
        assignee_kind,
        assignee_id,
        creator_kind,
        creator_id,
        incident_id,
        incident_generation,
        external_text,
        auto_start,
        result_request,
        after,
    } = checked;
    if tx
        .query_row("SELECT 1 FROM task WHERE id=?1", [&task.id], |_| Ok(()))
        .optional()?
        .is_some()
    {
        return Ok(CreateResult::DuplicateId);
    }
    if let Some(parent) = &task.parent
        && tx
            .query_row("SELECT 1 FROM task WHERE id=?1", [parent], |_| Ok(()))
            .optional()?
            .is_none()
    {
        return Ok(CreateResult::Invalid);
    }
    if let (Some(id), Some(generation)) = (incident_id, *incident_generation) {
        let source: Option<(i64, String)> = tx
            .query_row(
                "SELECT last_lock_generation, kind FROM task WHERE id=?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if source.is_none_or(|(last, kind)| generation > last || kind == "incident") {
            return Ok(CreateResult::Invalid);
        }
        if tx
            .query_row(
                "SELECT 1 FROM task WHERE interrupted_task_id=?1 AND interrupted_generation=?2",
                params![id, generation],
                |_| Ok(()),
            )
            .optional()?
            .is_some()
        {
            return Ok(CreateResult::DuplicateIncident);
        }
    }
    if let Some(refusal) = dependency::check_dependencies(tx, &task.id, after)? {
        return Ok(CreateResult::Dependency(refusal));
    }
    tx.execute("INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,creator_id,parent_id,required_rights,due_at,expires_at,data,source_label,result,evidence,waiting_for,block_reason,wake_reason,interrupted_task_id,interrupted_generation) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23)",
        params![task.id, task.title, task.description, kind_name(task.kind), task.category, state_name(task.state), assignee_kind, assignee_id, creator_kind, creator_id, task.parent, string_list(&task.required_rights), task.due_at_ms, task.expires_at_ms, task.data.as_ref().map(json), task.source_label, task.result.as_ref().map(json), string_list(&task.evidence), task.waiting_for.as_ref().map(json), task.block_reason, task.wake_reason, incident_id, incident_generation])?;
    dependency::replace_dependencies(tx, &task.id, after)?;
    if *external_text {
        tx.execute(
            "INSERT INTO task_external_text(task_id) VALUES (?1)",
            [&task.id],
        )?;
    }
    if *auto_start {
        tx.execute(
            "INSERT INTO task_auto_start(task_id) VALUES (?1)",
            [&task.id],
        )?;
    }
    if *result_request {
        tx.execute(
            "INSERT INTO task_result_request(task_id) VALUES (?1)",
            [&task.id],
        )?;
    }
    if task.state == TaskState::Waiting {
        index_waiting(
            tx,
            &task.id,
            task.waiting_for
                .as_ref()
                .ok_or(rusqlite::Error::InvalidQuery)?,
        )?;
    }
    Ok(CreateResult::Created)
}

impl Store {
    /// The caller supplies authenticated creator identity; no request body may choose it.
    pub(crate) async fn create_task(&self, input: CreateTask) -> Result<CreateResult, StoreError> {
        let checked = match check_task(input, false, false) {
            Ok(checked) => checked,
            Err(result) => return Ok(result),
        };
        self.write(move |tx| insert_task(tx, &checked)).await
    }

    pub(crate) async fn load_task(&self, id: String) -> Result<Option<Task>, StoreError> {
        self.write(move |tx| tx.query_row("SELECT id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,creator_id,parent_id,required_rights,due_at,expires_at,data,source_label,result,evidence,waiting_for,block_reason,wake_reason,lock_owner,lock_expiry,last_lock_generation,ever_terminal,revision FROM task WHERE id=?1", [&id], |row| {
            let invalid = || rusqlite::Error::InvalidQuery;
            let kind = match row.get::<_, String>(3)?.as_str() { "task" => TaskKind::Task, "suggestion" => TaskKind::Suggestion, "incident" => TaskKind::Incident, _ => return Err(invalid()) };
            let state = parse_state(&row.get::<_, String>(5)?).ok_or_else(invalid)?;
            let assignee_id: Option<String> = row.get(7)?;
            let assignee = match row.get::<_, String>(6)?.as_str() { "owner" => Assignee::Owner, "unassigned" => Assignee::Unassigned, "persona" => Assignee::Persona(assignee_id.ok_or_else(invalid)?), _ => return Err(invalid()) };
            let creator_id: Option<String> = row.get(9)?;
            let creator = Creator::from_stored(&row.get::<_, String>(8)?, creator_id).ok_or_else(invalid)?;
            let generation = u64::try_from(row.get::<_, i64>(23)?).map_err(|_| invalid())?;
            let lock_owner: Option<String> = row.get(21)?;
            let lock_expiry: Option<i64> = row.get(22)?;
            let lock = match (lock_owner, lock_expiry) { (Some(owner), Some(expiry)) => Some(Claim { owner, generation, expires_at: expiry }), (None, None) => None, _ => return Err(invalid()) };
            Ok(Task { id: row.get(0)?, title: row.get(1)?, description: row.get(2)?, kind, category: row.get(4)?, state, assignee, creator, parent: row.get(10)?, required_rights: decode_list(row.get(11)?)?, due_at_ms: row.get(12)?, expires_at_ms: row.get(13)?, data: row.get::<_, Option<String>>(14)?.map(decode_value).transpose()?, source_label: row.get(15)?, result: row.get::<_, Option<String>>(16)?.map(decode_value).transpose()?, evidence: decode_list(row.get(17)?)?, waiting_for: row.get::<_, Option<String>>(18)?.map(decode_value).transpose()?, block_reason: row.get(19)?, wake_reason: row.get(20)?, lock, last_lock_generation: generation, ever_terminal: row.get::<_, i64>(24)? != 0, revision: u64::try_from(row.get::<_, i64>(25)?).map_err(|_| invalid())? })
        }).optional()).await
    }
}
