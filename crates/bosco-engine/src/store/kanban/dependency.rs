//! Task dependencies: a task may wait for earlier tasks by id. Validation runs inside the
//! writer transaction that creates or edits the task, so a missing predecessor, a self-reference
//! or a cycle can never be committed.

use super::*;
use crate::kanban::DependencyRefusal;

/// Check that `after` can be stored for `task_id` in `tx`: every id exists, none is `task_id`,
/// and no named predecessor already reaches `task_id` through stored dependencies. `None` when
/// the list is acceptable.
pub(super) fn check_dependencies(
    tx: &Transaction<'_>,
    task_id: &str,
    after: &[String],
) -> rusqlite::Result<Option<DependencyRefusal>> {
    if after.is_empty() {
        return Ok(None);
    }
    if after.iter().any(|dependency| dependency == task_id) {
        return Ok(Some(DependencyRefusal::SelfReference));
    }
    for dependency in after {
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM task WHERE id=?1)",
            [dependency],
            |row| row.get(0),
        )?;
        if !exists {
            return Ok(Some(DependencyRefusal::Missing));
        }
    }
    for dependency in after {
        let cycle: bool = tx.query_row(
            "WITH RECURSIVE reach(id) AS (
                 SELECT ?1
                 UNION
                 SELECT d.depends_on FROM task_dependency d JOIN reach r ON d.task_id=r.id
             )
             SELECT EXISTS(SELECT 1 FROM reach WHERE id=?2)",
            params![dependency, task_id],
            |row| row.get(0),
        )?;
        if cycle {
            return Ok(Some(DependencyRefusal::Cycle));
        }
    }
    Ok(None)
}

/// Replace the stored predecessors of `task_id` with `after`, in `tx`.
pub(super) fn replace_dependencies(
    tx: &Transaction<'_>,
    task_id: &str,
    after: &[String],
) -> rusqlite::Result<()> {
    tx.execute("DELETE FROM task_dependency WHERE task_id=?1", [task_id])?;
    for dependency in after {
        tx.execute(
            "INSERT INTO task_dependency(task_id,depends_on) VALUES (?1,?2)",
            params![task_id, dependency],
        )?;
    }
    Ok(())
}
