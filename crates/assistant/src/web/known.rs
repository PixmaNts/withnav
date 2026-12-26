//! All that Bosco knows of the owner, in one place: `GET`, `POST /api/v1/memory`, `PUT` and `DELETE
//! /api/v1/memory/{id}`, what one conversation taught
//! (`GET /api/v1/personas/{persona}/conversations/{id}/lessons`), and the two switches
//! (`PUT /api/v1/admin/memory`). Over [`crate::persona_memory`]. Owner routes, `GET` included: the
//! read-only bearer never reads what is known of him.

use assistant_api::admin::AdminMemoryWrite;
use assistant_api::web::Diagnostic;
use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;

use super::conversations::{Conversations, Params, chat, conversations, empty_body, params};
use super::persona_lifecycle::to_the_end;
use super::persona_memory::memory_problem;
use super::{
    HostState,
    problem::{self, Refusal},
};
use crate::persona_memory::Audience;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewEntry {
    text: String,
    /// The one persona it is for; absent or `null` for every persona.
    #[serde(default)]
    persona: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Correction {
    text: String,
    version: u32,
    #[serde(default)]
    persona: Option<String>,
}

fn body<T: serde::de::DeserializeOwned>(raw: Result<Bytes, BytesRejection>) -> Result<T, Refusal> {
    raw.ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .ok_or_else(|| problem::malformed().into())
}

/// Whom an entry of the owner is for; an unknown persona is `404 not_found`.
fn audience(served: &Conversations, persona: Option<String>) -> Result<Audience, Refusal> {
    match persona {
        None => Ok(Audience::Everyone),
        Some(id) if served.host.serves(&id) => Ok(Audience::Persona(id)),
        Some(_) => Err(problem::not_found().into()),
    }
}

/// `GET /api/v1/memory`: every entry, the latest changed first; the switches with the revision a
/// save must name; which personas read it; the learning's fault and what it cost.
pub(super) async fn list(State(state): State<HostState>) -> Result<Response, Refusal> {
    let served = conversations(&state)?;
    let core = &served.host;
    let lessons = match served.memory.everything().await {
        Ok(lessons) => lessons,
        Err(error) => return Err(memory_problem(error).into()),
    };
    let read = async {
        let (settings, revision) = crate::settings::read_memory(&core.dirs.config_dir)?;
        Ok::<_, String>((
            settings,
            revision,
            crate::learning::fault(core).await?,
            crate::learning::usage(core).await?,
        ))
    };
    let (settings, revision, fault, usage) = match read.await {
        Ok(read) => read,
        Err(error) => {
            tracing::error!(%error, "the memory's settings are unreadable");
            return Err(problem::internal().into());
        }
    };
    let live = core.live.current();
    let personas: Vec<_> = core
        .services()
        .iter()
        .filter_map(|(persona, _)| {
            let definition = live.definition(persona)?;
            Some(json!({"id": persona.id(), "name": definition.name, "reads": definition.memory}))
        })
        .collect();
    Ok(Json(json!({
        "lessons": lessons,
        "personas": personas,
        "settings": {
            "revision": revision,
            "learn": settings.learn,
            "read": settings.read,
            "rest_minutes": settings.rest_minutes,
        },
        "fault": fault,
        "usage": usage,
    }))
    .into_response())
}

/// `POST /api/v1/memory` `{"text", "persona"?}`: an entry of the owner's own. `201` with it.
pub(super) async fn add(
    State(state): State<HostState>,
    raw: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let served = conversations(&state)?;
    let entry: NewEntry = body(raw)?;
    let audience = audience(served, entry.persona)?;
    Ok(match served.memory.add_for(audience, entry.text).await {
        Ok(known) => (StatusCode::CREATED, Json(known)).into_response(),
        Err(error) => memory_problem(error),
    })
}

/// `PUT /api/v1/memory/{id}` `{"text", "version", "persona"?}`: the owner's wording and whom it is
/// for, over the version he read; `409 memory_changed` when it is no longer the current one.
pub(super) async fn correct(
    State(state): State<HostState>,
    id: Params<String>,
    raw: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let served = conversations(&state)?;
    let id = params(id)?;
    let fix: Correction = body(raw)?;
    let audience = audience(served, fix.persona)?;
    let corrected = served
        .memory
        .correct(id, fix.version, fix.text, audience)
        .await;
    Ok(match corrected {
        Ok(known) => Json(known).into_response(),
        Err(error) => memory_problem(error),
    })
}

/// `DELETE /api/v1/memory/{id}`: erases one entry, whoever wrote it. `200` with what it was, once no
/// file of the memory holds it.
pub(super) async fn forget(
    State(state): State<HostState>,
    id: Params<String>,
    raw: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let served = conversations(&state)?;
    let id = params(id)?;
    empty_body(raw)?;
    let memory = served.memory.clone();
    Ok(to_the_end(async move {
        match memory.forget(id).await {
            Ok(known) => Json(known).into_response(),
            Err(error) => memory_problem(error),
        }
    })
    .await)
}

/// `GET /api/v1/personas/{persona}/conversations/{id}/lessons`: `{"lessons"}`, what this
/// conversation taught and is still known.
pub(super) async fn learned(
    State(state): State<HostState>,
    raw: Params<(String, String)>,
) -> Result<Response, Refusal> {
    let (persona, id) = params(raw)?;
    let chat = chat(&state, &persona)?;
    let id = chat.reachable(id).await?;
    let served = conversations(&state)?;
    Ok(match served.memory.learned_in(&id.to_string()).await {
        Ok(lessons) => Json(json!({ "lessons": lessons })).into_response(),
        Err(error) => memory_problem(error),
    })
}

/// `PUT /api/v1/admin/memory` `{"revision", "learn", "read"}`: the two switches, at once; switching
/// the learning off ends the reading under way. `409 settings_changed` when `bosco.json` moved.
pub(super) async fn put_settings(
    State(state): State<HostState>,
    raw: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let served = conversations(&state)?;
    let request: AdminMemoryWrite = body(raw)?;
    let _guard = state.settings_lock.lock().await;
    match crate::learning::switch(&served.host, &request).await {
        Ok(None) => {}
        Ok(Some(current)) => {
            return Err(problem::problem(
                StatusCode::CONFLICT,
                "settings_changed",
                vec![Diagnostic {
                    code: "settings_changed".to_owned(),
                    path: String::new(),
                    step_id: None,
                    message: format!(
                        "bosco.json is at revision {current}; read it again before writing"
                    ),
                }],
            )
            .into());
        }
        Err(error) => {
            tracing::error!(%error, "writing the memory's settings failed");
            return Err(problem::internal().into());
        }
    }
    served.memory.set_read(request.read).await;
    list(State(state.clone())).await
}
