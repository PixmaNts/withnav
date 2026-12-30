//! The home's sources: the outages and the HTTP input sources.

use axum::Json;
use axum::extract::State;
use axum::response::IntoResponse;
use bosco_core::api::web::Sources;
use bosco_engine::SourceStop;
use serde::Deserialize;

use super::HostState;
use super::problem::{self, Refusal};
use super::request::{Object, PathOf, engine_read};

/// `GET /api/v1/outages`: what does not work now, a failed nightly backup included.
pub(super) async fn outages(State(state): State<HostState>) -> Result<impl IntoResponse, Refusal> {
    let backups = state.automatic_backups();
    let outages = engine_read(state.engine, move |engine| {
        let mut outages = engine.outages()?;
        outages.backup = backups.and_then(|backups| backups.failing());
        Ok(outages)
    });
    Ok(Json(outages.await?))
}

/// `GET /api/v1/sources`: the home's approved HTTP input sources, ordered by id, with their
/// active version, generation, state and health.
pub(super) async fn list(State(state): State<HostState>) -> Result<impl IntoResponse, Refusal> {
    let sources = engine_read(state.engine, |engine| engine.sources()).await?;
    Ok(Json(Sources { sources }))
}

/// What the owner saw of the source he stops; any other field is malformed.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Seen {
    generation: i64,
}

/// `POST /api/v1/sources/{id}/stop`: the owner stops HTTP input source `id` at the generation
/// they saw. `200` with the source (also when already stopped). Persisted: the schedule loop
/// never fetches it and an in-flight result is refused at admission.
pub(super) async fn stop_source(
    State(state): State<HostState>,
    PathOf(id): PathOf,
    Object(seen): Object<Seen>,
) -> Result<impl IntoResponse, Refusal> {
    match state.engine.stop_source(&id, seen.generation).await? {
        SourceStop::Stopped(source) => Ok(Json(source)),
        SourceStop::GenerationChanged(_) => Err(problem::conflict("generation_changed").into()),
        SourceStop::Missing => Err(problem::not_found().into()),
    }
}
