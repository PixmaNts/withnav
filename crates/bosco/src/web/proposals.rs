//! What Bosco proposes, on the owner's page: those waiting, one as it is now, and the answer to
//! the version shown: one of its choices, with what the owner corrected, or `refuse`; a token it
//! asks for goes to the vault. All Owner routes: a proposal holds a persona's role and grants.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde::Deserialize;

use super::HostState;
use super::problem::{self, Refusal};
use super::request::{Object, PathOf, to_the_end};
use crate::persona_host::HostCore;
use crate::proposals::{self, Answered, Reply};

/// One secret value, even fully escaped in JSON, fits well under this.
const MAX_SECRET_BYTES: usize = 32 * 1024;

pub(super) async fn list(State(state): State<HostState>) -> Result<impl IntoResponse, Refusal> {
    let open = state.engine.open_proposals()?;
    Ok(Json(serde_json::json!({ "proposals": open })))
}

pub(super) async fn one(
    host: Arc<HostCore>,
    PathOf(id): PathOf,
) -> Result<impl IntoResponse, Refusal> {
    let read = proposals::read(&host, &id).await?;
    let (view, _) = read.ok_or_else(problem::not_found)?;
    Ok(Json(view))
}

pub(super) async fn answer(
    State(state): State<HostState>,
    host: Arc<HostCore>,
    PathOf(id): PathOf,
    Object(reply): Object<Reply>,
) -> Result<StatusCode, Refusal> {
    let admin = state.administration().ok_or_else(problem::internal)?;
    // A phone that drops the connection must not stop an acceptance half way.
    to_the_end(async move { told(proposals::answer(&host, &admin, &id, reply).await?) }).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Typed {
    value: String,
}

pub(super) async fn secret(
    host: Arc<HostCore>,
    PathOf(id): PathOf,
    Object(typed): Object<Typed, MAX_SECRET_BYTES>,
) -> Result<StatusCode, Refusal> {
    to_the_end(async move { told(proposals::keep_token(&host, &id, &typed.value).await?) }).await
}

fn told(answered: Answered) -> Result<StatusCode, Refusal> {
    match answered {
        Answered::Done => Ok(StatusCode::NO_CONTENT),
        Answered::Missing => Err(problem::not_found().into()),
        Answered::Changed => Err(problem::conflict("proposal_changed").into()),
        Answered::Invalid(why) => {
            let status = StatusCode::UNPROCESSABLE_ENTITY;
            Err(problem::issue(status, "proposal_invalid", why).into())
        }
    }
}
