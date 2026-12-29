//! Task insertion on the store writer transaction.

use super::*;
use crate::kanban::{CreateTask, DependencyRefusal};
use bosco_core::kanban::Creator;

/// Insert `task` in `tx`. A refused predecessor list writes nothing.
pub(in crate::store) fn insert_task(
    tx: &Transaction<'_>,
    task: &CreateTask,
) -> rusqlite::Result<Result<(), DependencyRefusal>> {
    if let Some(refusal) = dependency::check_dependencies(tx, &task.id, &task.after)? {
        return Ok(Err(refusal));
    }
    let (assignee_kind, assignee_id) = match &task.assignee {
        Assignee::Owner => ("owner", None),
        Assignee::Persona(id) => ("persona", Some(id)),
    };
    let (creator_kind, creator_id) = match &task.creator {
        Creator::Owner => ("owner", None),
        Creator::Persona(id) => ("persona", Some(id)),
        Creator::Workflow { linked_persona } => ("workflow", Some(linked_persona)),
    };
    let waiting_for = task.waiting_for.clone().map(serde_json::Value::Object);
    let state = if waiting_for.is_some() {
        TaskState::Waiting
    } else {
        TaskState::Todo
    };
    tx.execute(
        "INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,creator_id,due_at,data,source_label,evidence,waiting_for)
         VALUES (?1,?2,?3,'task',?4,?5,?6,?7,?8,?9,?10,?11,?12,'[]',?13)",
        params![
            task.id,
            task.title,
            task.description,
            task.category,
            state.name(),
            assignee_kind,
            assignee_id,
            creator_kind,
            creator_id,
            task.due_at_ms,
            task.data.as_ref().map(serde_json::Value::to_string),
            task.source_label,
            waiting_for.as_ref().map(serde_json::Value::to_string),
        ],
    )?;
    dependency::replace_dependencies(tx, &task.id, &task.after)?;
    for (marked, sql) in [
        (
            task.external_text,
            "INSERT INTO task_external_text(task_id) VALUES (?1)",
        ),
        (
            task.auto_start,
            "INSERT INTO task_auto_start(task_id) VALUES (?1)",
        ),
        (
            task.result_request,
            "INSERT INTO task_result_request(task_id) VALUES (?1)",
        ),
    ] {
        if marked {
            tx.execute(sql, [&task.id])?;
        }
    }
    for (key, value) in task.waiting_for.iter().flatten() {
        tx.execute(
            "INSERT INTO waiting_task_key(task_id,key,value) VALUES (?1,?2,?3)",
            params![task.id, key, value.as_str()],
        )?;
    }
    Ok(Ok(()))
}

impl Store {
    pub(crate) async fn create_task(
        &self,
        task: CreateTask,
    ) -> Result<Result<(), DependencyRefusal>, StoreError> {
        self.write(move |tx| insert_task(tx, &task)).await
    }
}
