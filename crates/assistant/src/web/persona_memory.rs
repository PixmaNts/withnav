//! `GET`, `POST /api/v1/personas/{persona}/memory` and `DELETE .../memory/{id}`: the facts the
//! owner asks a persona to remember ([`crate::persona_memory`]). Owner routes, `GET` included:
//! the read-only bearer never reads them.

use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, QueryRejection};
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Deserialize;

use super::conversations::{Params, owner_only, params, served_memory};
use super::{Caller, HostState, problem};
use crate::persona_memory::MemoryError;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Search {
    #[serde(default)]
    q: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewFact {
    text: String,
}

pub(super) fn memory_problem(error: MemoryError) -> Response {
    match error {
        MemoryError::Invalid(message) => problem::problem(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid",
            vec![assistant_api::web::Diagnostic {
                code: "invalid".into(),
                path: "/text".into(),
                step_id: None,
                message,
            }],
        ),
        MemoryError::NotFound => problem::not_found(),
        MemoryError::Changed => problem::problem(StatusCode::CONFLICT, "memory_changed", vec![]),
        MemoryError::Unavailable => problem::problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "memory_unavailable",
            vec![],
        ),
        MemoryError::NotErased(error) => {
            tracing::error!(%error, "an entry of the memory could not be erased");
            problem::problem(StatusCode::SERVICE_UNAVAILABLE, "memory_not_erased", vec![])
        }
        MemoryError::TextRemains(error) => {
            tracing::error!(%error, "what the owner erased may still be on the disk");
            problem::problem(
                StatusCode::SERVICE_UNAVAILABLE,
                "memory_text_remains",
                vec![],
            )
        }
        MemoryError::Store(error) => {
            tracing::error!(%error, "persona memory operation failed");
            problem::internal()
        }
    }
}

macro_rules! refuse {
    ($value:expr) => {
        match $value {
            Ok(value) => value,
            Err(refused) => return *refused,
        }
    };
}

/// `GET /api/v1/personas/{persona}/memory[?q=<text>]`: `{"persona", "enabled", "facts":
/// [{"id", "text", "created_at"}]}`, the active facts newest first, those containing `q` when
/// given.
pub(super) async fn list(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw: Params<String>,
    query: Result<Query<Search>, QueryRejection>,
) -> Response {
    refuse!(owner_only(caller));
    let (persona, memory) = refuse!(params(raw).and_then(|p| served_memory(&state, &p)));
    let Ok(Query(search)) = query else {
        return problem::malformed();
    };
    let text = search.q.filter(|q| !q.trim().is_empty());
    match memory.list(&persona, text).await {
        Ok(facts) => Json(serde_json::json!({
            "persona": persona.id(),
            "enabled": memory.enabled(&persona),
            "facts": facts,
        }))
        .into_response(),
        Err(error) => memory_problem(error),
    }
}

/// `POST /api/v1/personas/{persona}/memory` `{"text"}`: remembers one fact. `201` with it.
pub(super) async fn add(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw: Params<String>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    refuse!(owner_only(caller));
    let (persona, memory) = refuse!(params(raw).and_then(|p| served_memory(&state, &p)));
    let Some(fact) = body
        .ok()
        .and_then(|body| serde_json::from_slice::<NewFact>(&body).ok())
    else {
        return problem::malformed();
    };
    match memory.add(&persona, fact.text).await {
        Ok(fact) => (StatusCode::CREATED, Json(fact)).into_response(),
        Err(error) => memory_problem(error),
    }
}

/// `DELETE /api/v1/personas/{persona}/memory/{id}`: erases one of the persona's facts, every
/// version of it. `200` with the fact as it was and
/// `"removed": true`; `404` for another persona's fact or one already removed.
pub(super) async fn remove(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw: Params<(String, String)>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    refuse!(owner_only(caller));
    let (persona, id) = refuse!(params(raw));
    let (persona, memory) = refuse!(served_memory(&state, &persona));
    refuse!(super::conversations::empty_body(body));
    super::persona_lifecycle::to_the_end(async move {
        match memory.remove(&persona, id).await {
            Ok(fact) => {
                let mut body = serde_json::to_value(fact).unwrap_or_default();
                body["removed"] = serde_json::json!(true);
                Json(body).into_response()
            }
            Err(error) => memory_problem(error),
        }
    })
    .await
}
