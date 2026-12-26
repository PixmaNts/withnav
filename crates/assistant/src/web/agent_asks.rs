//! The permission questions of the outside agents' running works: read, and answered once.

use assistant_api::web::{AgentAskAnswer, AgentAsks};
use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;

use super::problem::Refusal;
use super::request::{ROUTER_LIMIT, object_or_array};
use super::{HostState, problem};
use crate::agent_asks::NotAnswered;

#[derive(Deserialize)]
pub(super) struct Of {
    task: Option<String>,
}

/// `GET /api/v1/agent-asks`: a summary of what waits; with `?task=`, that task's whole calls and
/// answers.
pub(super) async fn list(State(state): State<HostState>, Query(of): Query<Of>) -> Json<AgentAsks> {
    let asks = state
        .conversations
        .map(|chats| chats.host.agent_runs.asks.list(of.task.as_deref()));
    Json(asks.unwrap_or_default())
}

/// `POST /api/v1/agent-asks/{id}/answer`: `409` says what became of a question that no longer
/// waits, or why it cannot be allowed; either way nothing is granted.
pub(super) async fn answer(
    State(state): State<HostState>,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, Refusal> {
    let answer: AgentAskAnswer = object_or_array(Ok(body), ROUTER_LIMIT)?;
    let done = match state.conversations {
        Some(chats) => chats
            .host
            .agent_runs
            .asks
            .answer(&id, &answer.task_id, answer.allow),
        None => Err(NotAnswered::Gone(None)),
    };
    Ok(match done {
        Ok(how) => Json(json!({"allowed": how.allowed()})).into_response(),
        Err(refused) => {
            let code = match refused {
                NotAnswered::Gone(_) => "ask_gone",
                NotAnswered::RefusalOnly(_) => "allow_refused",
            };
            problem::issue(StatusCode::CONFLICT, code, refused.words())
        }
    })
}
