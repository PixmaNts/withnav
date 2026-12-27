//! What Bosco proposes, on the owner's page: `GET /api/v1/proposals` lists those waiting, `GET
//! /api/v1/proposals/{id}` shows one as it is now, `POST /api/v1/proposals/{id}/answer` answers the
//! version shown: one of its choices, with what the owner corrected, or `refuse`. `PUT
//! /api/v1/proposals/{id}/secret` takes a token to the vault. All Owner routes: a proposal holds
//! a persona's role and grants.

use assistant_engine::EngineError;
use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use super::conversations::host;
use super::request::{NO_OWN_LIMIT, Params, object, params};
use super::{
    HostState,
    problem::{self, Refusal},
};
use crate::proposals::{self, Answered, Reply};

const WHAT: &str = "the proposals";
/// One secret value, even fully escaped in JSON, fits well under this.
const MAX_SECRET_BYTES: usize = 32 * 1024;

pub(super) async fn list(State(state): State<HostState>) -> Response {
    match state.engine.open_proposals() {
        Ok(open) => Json(serde_json::json!({ "proposals": open })).into_response(),
        Err(error) => problem::engine_failure(error, WHAT),
    }
}

pub(super) async fn one(
    State(state): State<HostState>,
    id: Params<String>,
) -> Result<Response, Refusal> {
    let id = params(id)?;
    let host = host(&state)?;
    Ok(match proposals::read(&host, &id).await {
        Ok(Some((view, _))) => Json(view).into_response(),
        Ok(None) => problem::not_found(),
        Err(error) => problem::engine_failure(error, WHAT),
    })
}

pub(super) async fn answer(
    State(state): State<HostState>,
    id: Params<String>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let id = params(id)?;
    let reply: Reply = object(body, NO_OWN_LIMIT)?;
    let host = host(&state)?;
    let Some(admin) = state.administration() else {
        return Err(problem::internal().into());
    };
    // A phone that drops the connection must not stop an acceptance half way.
    let answered =
        tokio::spawn(async move { proposals::answer(&host, &admin, &id, reply).await }).await;
    Ok(told(answered))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Typed {
    value: String,
}

pub(super) async fn secret(
    State(state): State<HostState>,
    id: Params<String>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let id = params(id)?;
    let typed: Typed = object(body, MAX_SECRET_BYTES)?;
    let host = host(&state)?;
    let stored =
        tokio::spawn(async move { proposals::keep_token(&host, &id, &typed.value).await }).await;
    Ok(told(stored))
}

fn told(answered: Result<Result<Answered, EngineError>, tokio::task::JoinError>) -> Response {
    match answered {
        Ok(Ok(Answered::Done)) => StatusCode::NO_CONTENT.into_response(),
        Ok(Ok(Answered::Missing)) => problem::not_found(),
        Ok(Ok(Answered::Changed)) => {
            problem::problem(StatusCode::CONFLICT, "proposal_changed", vec![])
        }
        Ok(Ok(Answered::Invalid(why))) => {
            problem::issue(StatusCode::UNPROCESSABLE_ENTITY, "proposal_invalid", why)
        }
        Ok(Err(error)) => problem::engine_failure(error, WHAT),
        Err(error) => {
            tracing::error!(%error, "a proposal's answer stopped");
            problem::internal()
        }
    }
}
