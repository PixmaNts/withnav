//! What Bosco proposes, on the owner's page: `GET /api/v1/proposals` lists those waiting, `GET
//! /api/v1/proposals/{id}` shows one as it is now, `POST /api/v1/proposals/{id}/answer` accepts or
//! refuses the version shown. All Owner routes: a proposal holds a persona's role and grants.

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

use super::conversations::host;
use super::request::{NO_OWN_LIMIT, Params, object, params};
use super::{
    HostState,
    problem::{self, Refusal},
};
use crate::proposals::{self, Answered};

const WHAT: &str = "the proposals";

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
    let judged = match proposals::read(&host, &id).await {
        Ok(Some(judged)) => judged,
        Ok(None) => return Ok(problem::not_found()),
        Err(error) => return Ok(problem::engine_failure(error, WHAT)),
    };
    Ok(match judged.view() {
        Ok(view) => Json(view).into_response(),
        Err(error) => problem::engine_failure(error, WHAT),
    })
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    shown: String,
    accept: bool,
}

pub(super) async fn answer(
    State(state): State<HostState>,
    id: Params<String>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let id = params(id)?;
    let Answer { shown, accept } = object(body, NO_OWN_LIMIT)?;
    let host = host(&state)?;
    // A phone that drops the connection must not stop an acceptance half way.
    let answered =
        tokio::spawn(async move { proposals::answer(&host, &id, &shown, accept).await }).await;
    Ok(match answered {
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
    })
}
