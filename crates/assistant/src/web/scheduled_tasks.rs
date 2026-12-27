//! The owner's scheduled scheduled tasks: `GET /api/v1/scheduled-tasks` (Read), `POST /api/v1/scheduled-tasks` and
//! `POST /api/v1/scheduled-tasks/{id}/stop` (Owner). Only the owner schedules a scheduled task; the serving
//! host fires it ([`crate::scheduled tasks`]). These routes only read and change what is stored.

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use assistant_engine::{EngineError, NewScheduledTask, StopScheduledTask};

use super::request::params;
use super::request::{NO_OWN_LIMIT, empty_body, object};
use super::{
    HostState,
    problem::{self, Refusal},
};

/// `?state=active` (the default) or `all`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StateQuery {
    #[serde(default)]
    state: Option<String>,
}

/// `GET /api/v1/scheduled-tasks[?state=active|all]`: `{"scheduled tasks": [...]}`, newest first, at most 200.
pub(super) async fn list(
    State(state): State<HostState>,
    query: Result<Query<StateQuery>, QueryRejection>,
) -> Response {
    let Ok(Query(query)) = query else {
        return problem::malformed();
    };
    let active = match query.state.as_deref().unwrap_or("active") {
        "active" => true,
        "all" => false,
        _ => return problem::malformed(),
    };
    let engine = state.engine.clone();
    let read = tokio::task::spawn_blocking(move || engine.scheduled_tasks(active))
        .await
        .unwrap_or_else(|_| Err(EngineError::Store("the read stopped".into())));
    match read {
        Ok(scheduled_tasks) => {
            Json(serde_json::json!({ "scheduled_tasks": scheduled_tasks })).into_response()
        }
        Err(error) => problem::engine_failure(error, "listing scheduled_tasks failed"),
    }
}

/// `POST /api/v1/scheduled-tasks`: the owner schedules a scheduled task. `201` with it; `422 invalid` per
/// refused field.
pub(super) async fn create(
    State(state): State<HostState>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let scheduled_task: NewScheduledTask = object(body, NO_OWN_LIMIT)?;
    Ok(
        match state.engine.create_scheduled_task(scheduled_task).await {
            Ok(scheduled_task) => (StatusCode::CREATED, Json(scheduled_task)).into_response(),
            Err(error) => problem::engine_failure(error, "scheduling a scheduled_task failed"),
        },
    )
}

/// `POST /api/v1/scheduled-tasks/{id}/stop`, empty body: no further firing; a task already started
/// goes on. `200` with the scheduled task; `409 scheduled_task_not_active` once it fired (a one-shot) or was
/// stopped; `404`.
pub(super) async fn stop(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let id = params(id)?;
    empty_body(body)?;
    Ok(match state.engine.stop_scheduled_task(&id).await {
        Ok(StopScheduledTask::Stopped(scheduled_task)) => Json(scheduled_task).into_response(),
        Ok(StopScheduledTask::NotActive(_)) => {
            problem::problem(StatusCode::CONFLICT, "scheduled_task_not_active", vec![])
        }
        Ok(StopScheduledTask::Missing) => problem::not_found(),
        Err(error) => problem::engine_failure(error, "stopping a scheduled_task failed"),
    })
}
