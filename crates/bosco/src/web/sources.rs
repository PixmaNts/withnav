//! The home's sources: the outages and HTTP input sources listed, and the webhook source.
//!
//! `POST /api/v1/events` takes only the webhook source's own bearer token: the server's read
//! bearer and the owner's browser cookie are never credentials there, and the source token is
//! never one anywhere else. It is served only on a loopback listener with no public origin:
//! elsewhere it answers `404` like an unmounted path, whatever is provisioned. The token is
//! compared by its SHA-256 only; it is never logged, stored, or echoed, and the request body is
//! never logged. A `202` says the event is stored with its run, never that the run has finished:
//! the run is driven by the engine's webhook worker, outside the request.
//!
//! The owner's page creates the source or replaces its token; the token is in that one answer and
//! nowhere else.

use axum::Json;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bosco_core::api::web::{
    Diagnostic, EventAccepted, Sources, WebhookCreate, WebhookCreated, WebhookSource, WebhookStatus,
};
use bosco_engine::{SourceStop, WebhookEvent, WebhookProvisioned, WebhookStop};
use serde::Deserialize;

use super::HostState;
use super::problem::{self, Refusal};
use super::request::{Object, PathOf, engine_read, is_digest, off_runtime};
use sha2::{Digest, Sha256};

/// A new source token, 256 random bits in lowercase hex, and its [`verifier`].
fn mint() -> Result<(String, String), getrandom::Error> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes)?;
    let token = hex::encode(bytes);
    let verifier = verifier(&token);
    Ok((token, verifier))
}

/// What the engine stores of a source token, and compares a presented one by.
fn verifier(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

/// The largest body the endpoint reads: a data-free wake is far smaller.
pub const MAX_EVENT_BODY: usize = 1024;
/// How long a sender waits before retrying an event the boundary refused for now.
const RETRY_AFTER_SECS: u64 = 30;

/// The SHA-256, in lowercase hex, of the source token presented as the one `Authorization:
/// Bearer` header: 64 lowercase hex digits, as they are minted. Anything else is no credential.
fn presented_verifier(headers: &HeaderMap) -> Option<String> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let (Some(value), None) = (values.next(), values.next()) else {
        return None;
    };
    let token = value.to_str().ok()?.strip_prefix("Bearer ")?;
    if !is_digest(token) {
        return None;
    }
    Some(verifier(token))
}

/// `application/json`, alone or with `charset=utf-8`, and no content encoding.
fn plain_json(headers: &HeaderMap) -> bool {
    if headers.contains_key(header::CONTENT_ENCODING) {
        return false;
    }
    let mut values = headers.get_all(header::CONTENT_TYPE).iter();
    let (Some(value), None) = (values.next(), values.next()) else {
        return false;
    };
    let Ok(value) = value.to_str() else {
        return false;
    };
    let mut parts = value.split(';').map(str::trim);
    let essence = parts.next().unwrap_or_default();
    essence.eq_ignore_ascii_case("application/json")
        && parts.all(|parameter| {
            parameter.split_once('=').is_some_and(|(name, value)| {
                name.trim().eq_ignore_ascii_case("charset")
                    && value.trim().trim_matches('"').eq_ignore_ascii_case("utf-8")
            })
        })
}

/// `503` with `Retry-After`: the sender tries again.
fn retry_later() -> Refusal {
    let mut response = problem::unavailable();
    response
        .headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from(RETRY_AFTER_SECS));
    response.into()
}

/// Nothing to authenticate against without a provisioned source: `404`, as for an unmounted path.
async fn provisioned(state: &HostState) -> Result<(), Refusal> {
    if !state.events_eligible {
        return Err(problem::not_found().into());
    }
    let engine = state.engine.clone();
    match off_runtime(move || engine.webhook_source()).await {
        Ok(Ok(Some(_))) => Ok(()),
        Ok(Ok(None)) => Err(problem::not_found().into()),
        Ok(Err(error)) => {
            tracing::error!(%error, "reading the webhook source failed");
            Err(retry_later())
        }
        Err(_) => Err(retry_later()),
    }
}

/// `POST /api/v1/events`: one data-free `webhook.wake@1` of the home's source. `202` with the
/// admission id (also for the same event again), `409 conflict` for other content under an id
/// already admitted, `401` for no usable credential (also a stopped or replaced source, or a
/// workflow not approved yet), `400`, `413`, `415`, `422 invalid_event`, `503` with
/// `Retry-After`.
pub(super) async fn submit(
    State(state): State<HostState>,
    request: Request,
) -> Result<Response, Refusal> {
    provisioned(&state).await?;
    let headers = request.headers();
    let verifier = presented_verifier(headers).ok_or_else(problem::unauthenticated)?;
    if !plain_json(headers) {
        let status = StatusCode::UNSUPPORTED_MEDIA_TYPE;
        return Err(problem::problem(status, "unsupported_media_type", vec![]).into());
    }
    let body = axum::body::to_bytes(request.into_body(), MAX_EVENT_BODY).await;
    let body =
        body.map_err(|_| problem::problem(StatusCode::PAYLOAD_TOO_LARGE, "too_large", vec![]))?;
    match state.engine.admit_webhook(&verifier, &body).await {
        Ok(WebhookEvent::Admitted { admission_id }) => Ok(accepted(admission_id, false)),
        Ok(WebhookEvent::Duplicate { admission_id }) => Ok(accepted(admission_id, true)),
        Ok(WebhookEvent::Conflict) => Err(problem::conflict("conflict").into()),
        Ok(WebhookEvent::Unauthorized) => Err(problem::unauthenticated().into()),
        Ok(WebhookEvent::Malformed) => Err(problem::malformed().into()),
        Ok(WebhookEvent::Invalid(errors)) => Err(invalid_event(errors)),
        Ok(WebhookEvent::Unavailable) => Err(retry_later()),
        Err(error) => {
            tracing::error!(%error, "admitting a webhook event failed");
            Err(retry_later())
        }
    }
}

fn invalid_event(errors: Vec<String>) -> Refusal {
    let errors = errors.into_iter().map(|message| Diagnostic {
        code: "invalid_event".into(),
        path: String::new(),
        step_id: None,
        message,
    });
    let status = StatusCode::UNPROCESSABLE_ENTITY;
    problem::problem(status, "invalid_event", errors.collect()).into()
}

fn accepted(admission_id: i64, duplicate: bool) -> Response {
    let body = EventAccepted {
        admission_id,
        duplicate,
    };
    (StatusCode::ACCEPTED, Json(body)).into_response()
}

fn status_of(state: &HostState, webhook: Option<WebhookSource>, retired: bool) -> WebhookStatus {
    let status = match &webhook {
        None => "unprovisioned",
        Some(source) if source.state != "active" => "stopped",
        Some(_) if retired => "workflow_retired",
        Some(source) if !source.approved => "awaiting_approval",
        Some(_) if !state.events_eligible => "listener_ineligible",
        Some(_) => "accepting",
    };
    WebhookStatus {
        status: status.into(),
        configured: webhook.is_some(),
        listener_eligible: state.events_eligible,
        accepting: status == "accepting",
        webhook,
    }
}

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

/// `GET /api/v1/sources/webhook`: whether a source is provisioned, its generation, target,
/// state and approval, and whether this server admits its events now. Never its token or
/// verifier.
pub(super) async fn webhook(State(state): State<HostState>) -> Result<impl IntoResponse, Refusal> {
    let (source, retired) = engine_read(state.engine.clone(), |engine| {
        let webhook = engine.webhook_source()?;
        // A retired workflow refuses its source's sender.
        let retired = match &webhook {
            Some(source) => engine
                .workflow(&source.workflow)?
                .is_some_and(|workflow| workflow.item.state == "disabled"),
            None => false,
        };
        Ok((webhook, retired))
    })
    .await?;
    Ok(Json(status_of(&state, source, retired)))
}

/// What the owner saw of the source he stops; any other field is malformed.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Seen {
    generation: i64,
}

fn generation_changed() -> Refusal {
    problem::conflict("generation_changed").into()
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
        SourceStop::GenerationChanged(_) => Err(generation_changed()),
        SourceStop::Missing => Err(problem::not_found().into()),
    }
}

/// `POST /api/v1/sources/webhook/stop`: as [`stop_source`], answered with the status. Persisted:
/// a restart never undoes it; runs already admitted go on.
pub(super) async fn stop_webhook(
    State(state): State<HostState>,
    Object(seen): Object<Seen>,
) -> Result<impl IntoResponse, Refusal> {
    match state.engine.stop_webhook(seen.generation).await? {
        WebhookStop::Stopped(source) => Ok(Json(status_of(&state, Some(source), false))),
        WebhookStop::GenerationChanged(_) => Err(generation_changed()),
        WebhookStop::Missing => Err(problem::not_found().into()),
    }
}

/// A workflow id and two small fields; anything larger is not this body.
const MAX_CREATE_BODY: usize = 1024;

/// `201` with the token. `409 webhook_exists` without `replace` on a provisioned source, `409
/// workflow_exists` for a workflow that already exists (the engine never rebinds one, so a new
/// token needs a new workflow and a new approval), `409 generation_changed` when `replace` names
/// another generation than the current one, `404` when there is nothing to replace, `422
/// invalid` for a workflow id the engine refuses.
pub(super) async fn create_webhook(
    State(state): State<HostState>,
    Object(request): Object<WebhookCreate, MAX_CREATE_BODY>,
) -> Result<impl IntoResponse, Refusal> {
    if request.replace {
        match state.engine.webhook_source()? {
            Some(source) if Some(source.generation) == request.generation => {}
            Some(_) => return Err(generation_changed()),
            None => return Err(problem::not_found().into()),
        }
    }
    let (token, verifier) = mint().map_err(problem::failed("no randomness for a webhook token"))?;
    let provisioned = state
        .engine
        .provision_webhook(&request.workflow, &verifier, request.replace);
    let generation = match provisioned.await? {
        WebhookProvisioned::Provisioned { generation } => generation,
        WebhookProvisioned::Exists => return Err(problem::conflict("webhook_exists").into()),
        WebhookProvisioned::WorkflowExists => {
            return Err(problem::conflict("workflow_exists").into());
        }
    };
    let created = WebhookCreated {
        token,
        generation,
        workflow: request.workflow,
        path: "/api/v1/events".to_owned(),
    };
    Ok((StatusCode::CREATED, Json(created)))
}
