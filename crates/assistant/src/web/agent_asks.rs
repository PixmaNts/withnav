//! The permission questions of the outside agents' running works: read, and answered once.

use assistant_api::web::{AgentAskAnswer, AgentAsks};
use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;

use super::{HostState, problem};
use crate::agent_asks::NotAnswered;

/// `GET /api/v1/agent-asks`: what waits, and what the running works were allowed or refused.
pub(super) async fn list(State(state): State<HostState>) -> Json<AgentAsks> {
    let asks = state
        .conversations
        .map(|chats| chats.host.agent_runs.asks.list());
    Json(asks.unwrap_or_default())
}

/// `POST /api/v1/agent-asks/{id}/answer`: `409` says what became of a question that no longer
/// waits, or why it cannot be allowed; either way nothing is granted.
pub(super) async fn answer(
    State(state): State<HostState>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let Ok(answer) = serde_json::from_slice::<AgentAskAnswer>(&body) else {
        return problem::malformed();
    };
    let done = match state.conversations {
        Some(chats) => chats
            .host
            .agent_runs
            .asks
            .answer(&id, &answer.task_id, answer.allow),
        None => Err(NotAnswered::Gone(None)),
    };
    match done {
        Ok(how) => Json(json!({"allowed": how.allowed()})).into_response(),
        Err(refused) => {
            let code = match refused {
                NotAnswered::Gone(_) => "ask_gone",
                NotAnswered::RefusalOnly(_) => "allow_refused",
            };
            problem::issue(StatusCode::CONFLICT, code, refused.words())
        }
    }
}
