//! The owner's scheduled missions: `GET /api/v1/missions` (Read), `POST /api/v1/missions` and
//! `POST /api/v1/missions/{id}/stop` (Owner). Only the owner schedules a mission; the serving
//! host fires it ([`crate::missions`]). These routes only read and change what is stored.

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use assistant_engine::{EngineError, NewMission, StopMission};

use super::{HostState, problem};

/// `?state=active` (the default) or `all`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StateQuery {
    #[serde(default)]
    state: Option<String>,
}

/// `POST /api/v1/missions` body; any other field is malformed.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnerMission {
    persona: String,
    goal: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    in_minutes: Option<u64>,
    #[serde(default)]
    at: Option<String>,
    #[serde(default)]
    every_minutes: Option<u64>,
}

fn failure(error: EngineError, what: &str) -> Response {
    match error {
        EngineError::Invalid(errors) => {
            problem::problem(StatusCode::UNPROCESSABLE_ENTITY, "invalid", errors)
        }
        other => {
            tracing::error!(error = %other, "{what} failed");
            problem::internal()
        }
    }
}

/// `GET /api/v1/missions[?state=active|all]`: `{"missions": [...]}`, newest first, at most 200.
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
    let read = tokio::task::spawn_blocking(move || engine.missions(active))
        .await
        .unwrap_or_else(|_| Err(EngineError::Store("the read stopped".into())));
    match read {
        Ok(missions) => Json(serde_json::json!({ "missions": missions })).into_response(),
        Err(error) => failure(error, "listing missions"),
    }
}

/// `POST /api/v1/missions`: the owner schedules a mission. `201` with it; `422 invalid` per
/// refused field.
pub(super) async fn create(
    State(state): State<HostState>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let Ok(body) = body else {
        return problem::malformed();
    };
    let Ok(mission) = serde_json::from_slice::<OwnerMission>(&body) else {
        return problem::malformed();
    };
    let mission = NewMission {
        persona: mission.persona,
        title: mission.title,
        goal: mission.goal,
        in_minutes: mission.in_minutes,
        at: mission.at,
        every_minutes: mission.every_minutes,
    };
    match state.engine.create_mission(mission).await {
        Ok(mission) => (StatusCode::CREATED, Json(mission)).into_response(),
        Err(error) => failure(error, "scheduling a mission"),
    }
}

/// `POST /api/v1/missions/{id}/stop`, empty body: no further firing; a task already started
/// goes on. `200` with the mission; `409 mission_not_active` once it fired (a one-shot) or was
/// stopped; `404`.
pub(super) async fn stop(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    if let Err(refused) = super::conversations::empty_body(body) {
        return *refused;
    }
    match state.engine.stop_mission(&id).await {
        Ok(StopMission::Stopped(mission)) => Json(mission).into_response(),
        Ok(StopMission::NotActive(_)) => {
            problem::problem(StatusCode::CONFLICT, "mission_not_active", vec![])
        }
        Ok(StopMission::Missing) => problem::not_found(),
        Err(error) => failure(error, "stopping a mission"),
    }
}
