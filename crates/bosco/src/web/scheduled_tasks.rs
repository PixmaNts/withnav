//! The owner's scheduled tasks. Only the owner schedules one; the serving host fires it
//! ([`crate::scheduled_tasks`]). These routes only read and change what is stored.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use bosco_engine::{NewScheduledTask, StopScheduledTask};

use super::HostState;
use super::problem::{self, Refusal};
use super::request::{Empty, Object, PathOf, QueryOf, StateFilter, engine_read};

/// Newest first, at most 200; `?state=active` (the default) or `all`.
pub(super) async fn list(
    State(state): State<HostState>,
    QueryOf(filter): QueryOf<StateFilter>,
) -> Result<impl IntoResponse, Refusal> {
    let active = filter.only("active")?;
    let tasks = engine_read(state.engine, move |e| e.scheduled_tasks(active)).await?;
    Ok(Json(serde_json::json!({ "scheduled_tasks": tasks })))
}

/// `201` with it; `422 invalid` per refused field.
pub(super) async fn create(
    State(state): State<HostState>,
    Object(task): Object<NewScheduledTask>,
) -> Result<impl IntoResponse, Refusal> {
    let created = state.engine.create_scheduled_task(task).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// No further firing; a task already started goes on. `409 scheduled_task_not_active` once it
/// fired (a one-shot) or was stopped.
pub(super) async fn stop(
    State(state): State<HostState>,
    PathOf(id): PathOf,
    _: Empty,
) -> Result<impl IntoResponse, Refusal> {
    match state.engine.stop_scheduled_task(&id).await? {
        StopScheduledTask::Stopped(task) => Ok(Json(task)),
        StopScheduledTask::NotActive(_) => {
            Err(problem::conflict("scheduled_task_not_active").into())
        }
        StopScheduledTask::Missing => Err(problem::not_found().into()),
    }
}
