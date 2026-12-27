//! The home's webhook source on the web host: `POST /api/v1/events` (class Source), its status
//! at `GET /api/v1/sources/webhook` (Read) and the owner's stop at
//! `POST /api/v1/sources/webhook/stop` (Owner).
//!
//! `POST /api/v1/events` takes only the source's own bearer token: the server's read bearer and
//! the owner's browser cookie are never credentials there, and the source token is never one
//! anywhere else. It is served only on a loopback listener with no public origin: elsewhere it
//! answers `404` like an unmounted path, whatever is provisioned. The token is compared by its
//! SHA-256 only; it is never logged, stored, or echoed, and the request body is never logged.
//! A `202` says the event is stored with its run, never that the run has finished: the run is
//! driven by the engine's webhook worker, outside the request.
//!
//! The webhook source from the owner's page: `POST /api/v1/sources/webhook` creates it or
//! replaces its token. The token is in that one answer and nowhere else: the engine keeps its
//! SHA-256 alone, and nothing here logs it or puts it in an error. The same source can also be
//! provisioned offline with `bosco webhook provision`, which writes the token to a file.

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection};
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bosco_api::web::{
    Diagnostic, EventAccepted, Sources, WebhookCreate, WebhookCreated, WebhookStatus,
};
use bosco_engine::{EngineError, SourceStop, WebhookEvent, WebhookProvisioned, WebhookStop};
use serde::Deserialize;

use super::request::{NO_OWN_LIMIT, engine_read, is_digest, json, object, params};
use super::{
    HostState,
    problem::{self, Refusal},
};
use crate::webhook::{mint, verifier};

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

fn unavailable() -> Response {
    let mut response = problem::unavailable();
    response
        .headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from(RETRY_AFTER_SECS));
    response
}

/// `POST /api/v1/events`: one data-free `webhook.wake@1` of the home's source. `404` when no
/// source is provisioned or the listener is not loopback-only. `202` with the
/// admission id (also for the same event again), `409 conflict` for other content under an id
/// already admitted, `401` for no usable credential (also a stopped or replaced source, or a
/// workflow not approved yet), `400`, `413`, `415`, `422 invalid_event`, `503` with
/// `Retry-After`.
pub(super) async fn submit(State(state): State<HostState>, request: Request) -> Response {
    if !state.events_eligible {
        return problem::not_found();
    }
    // No source provisioned: nothing here to authenticate against, as for an unmounted path.
    let engine = state.engine.clone();
    match tokio::task::spawn_blocking(move || engine.webhook_source()).await {
        Ok(Ok(Some(_))) => {}
        Ok(Ok(None)) => return problem::not_found(),
        Ok(Err(error)) => {
            tracing::error!(%error, "reading the webhook source failed");
            return unavailable();
        }
        Err(_) => return unavailable(),
    }
    let headers = request.headers();
    let Some(verifier) = presented_verifier(headers) else {
        return problem::unauthenticated();
    };
    if !plain_json(headers) {
        return problem::problem(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_media_type",
            vec![],
        );
    }
    let declared_too_long = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .is_some_and(|length| length > MAX_EVENT_BODY as u64);
    if declared_too_long {
        return too_large();
    }
    let Ok(body) = axum::body::to_bytes(request.into_body(), MAX_EVENT_BODY).await else {
        return too_large();
    };
    match state.engine.admit_webhook(&verifier, &body).await {
        Ok(WebhookEvent::Admitted { admission_id }) => accepted(admission_id, false),
        Ok(WebhookEvent::Duplicate { admission_id }) => accepted(admission_id, true),
        Ok(WebhookEvent::Conflict) => problem::problem(StatusCode::CONFLICT, "conflict", vec![]),
        Ok(WebhookEvent::Unauthorized) => problem::unauthenticated(),
        Ok(WebhookEvent::Malformed) => problem::malformed(),
        Ok(WebhookEvent::Invalid(errors)) => problem::problem(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_event",
            errors
                .into_iter()
                .map(|message| Diagnostic {
                    code: "invalid_event".into(),
                    path: String::new(),
                    step_id: None,
                    message,
                })
                .collect(),
        ),
        Ok(WebhookEvent::Unavailable) => unavailable(),
        Err(error) => {
            tracing::error!(%error, "admitting a webhook event failed");
            unavailable()
        }
    }
}

fn too_large() -> Response {
    problem::problem(StatusCode::PAYLOAD_TOO_LARGE, "too_large", vec![])
}

fn accepted(admission_id: i64, duplicate: bool) -> Response {
    (
        StatusCode::ACCEPTED,
        Json(EventAccepted {
            admission_id,
            duplicate,
        }),
    )
        .into_response()
}

fn status_of(
    state: &HostState,
    webhook: Option<bosco_api::web::WebhookSource>,
    retired: bool,
) -> WebhookStatus {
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
pub(super) async fn outages(State(state): State<HostState>) -> Response {
    let backups = state.automatic_backups();
    json(
        engine_read(state.engine, move |engine| {
            let mut outages = engine.outages()?;
            outages.backup = backups.and_then(|backups| backups.failing());
            Ok(outages)
        })
        .await,
    )
}

/// `GET /api/v1/sources`: the home's approved HTTP input sources, ordered by id, with their
/// active version, generation, state and health.
pub(super) async fn sources(State(state): State<HostState>) -> Response {
    json(
        engine_read(state.engine, |engine| {
            engine.sources().map(|sources| Sources { sources })
        })
        .await,
    )
}

/// `GET /api/v1/sources/webhook`: whether a source is provisioned, its generation, target,
/// state and approval, and whether this server admits its events now. Never its token or
/// verifier.
pub(super) async fn status(State(state): State<HostState>) -> Response {
    let engine = state.engine.clone();
    let read = tokio::task::spawn_blocking(move || {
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
    .await
    .unwrap_or_else(|_| Err(EngineError::Store("the read stopped".into())));
    match read {
        Ok((webhook, retired)) => Json(status_of(&state, webhook, retired)).into_response(),
        Err(error) => {
            tracing::error!(%error, "reading the webhook source failed");
            problem::internal()
        }
    }
}

/// `POST /api/v1/sources/{id}/stop` with `{"generation": N}`: the owner stops HTTP input source
/// `id` at the generation they saw. `200` with the source (also when already stopped); `409
/// generation_changed` when the source is at another generation; `404` when no such source.
/// Persisted: the schedule loop never fetches it and an in-flight result is refused at admission.
pub(super) async fn stop_source(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let id = params(id)?;
    let StopBody { generation } = object::<StopBody>(body, NO_OWN_LIMIT)?;
    Ok(match state.engine.stop_source(&id, generation).await {
        Ok(SourceStop::Stopped(source)) => Json(source).into_response(),
        Ok(SourceStop::GenerationChanged(_)) => {
            problem::problem(StatusCode::CONFLICT, "generation_changed", vec![])
        }
        Ok(SourceStop::Missing) => problem::not_found(),
        Err(error) => {
            tracing::error!(%error, "stopping a source failed");
            problem::internal()
        }
    })
}

/// `POST /api/v1/sources/webhook/stop` body; any other field is malformed.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StopBody {
    generation: i64,
}

/// `POST /api/v1/sources/webhook/stop` with `{"generation": N}`: the owner stops the source at
/// the generation they saw. `200` with the status (also when already stopped); `409
/// generation_changed` when the source is at another generation; `404` when none is provisioned.
/// Persisted: a restart never undoes it; runs already admitted go on.
pub(super) async fn stop(
    State(state): State<HostState>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let StopBody { generation } = object::<StopBody>(body, NO_OWN_LIMIT)?;
    Ok(match state.engine.stop_webhook(generation).await {
        Ok(WebhookStop::Stopped(source)) => {
            Json(status_of(&state, Some(source), false)).into_response()
        }
        Ok(WebhookStop::GenerationChanged(_)) => {
            problem::problem(StatusCode::CONFLICT, "generation_changed", vec![])
        }
        Ok(WebhookStop::Missing) => problem::not_found(),
        Err(error) => {
            tracing::error!(%error, "stopping the webhook source failed");
            problem::internal()
        }
    })
}

/// A workflow id and two small fields; anything larger is not this body.
const MAX_BODY_BYTES: usize = 1024;

fn conflict(code: &str) -> Response {
    problem::problem(StatusCode::CONFLICT, code, vec![])
}

fn failed(error: EngineError) -> Response {
    match error {
        EngineError::Invalid(errors) => {
            problem::problem(StatusCode::BAD_REQUEST, "invalid", errors)
        }
        error => {
            tracing::error!(%error, "creating the webhook source failed");
            problem::internal()
        }
    }
}

/// `201` with the token. `409 webhook_exists` without `replace` on a provisioned source, `409
/// workflow_exists` for a workflow that already exists (the engine never rebinds one, so a new
/// token needs a new workflow and a new approval), `409 generation_changed` when `replace` names
/// another generation than the current one, `404` when there is nothing to replace, `400
/// invalid` for a workflow id the engine refuses.
pub(super) async fn create_webhook(
    State(state): State<HostState>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let request: WebhookCreate = object(body, MAX_BODY_BYTES)?;
    // Two creations never read one generation.
    let _guard = state.settings_lock.lock().await;
    if request.replace {
        match state.engine.webhook_source() {
            Ok(Some(source)) if Some(source.generation) == request.generation => {}
            Ok(Some(_)) => return Err(conflict("generation_changed").into()),
            Ok(None) => return Err(problem::not_found().into()),
            Err(error) => return Err(failed(error).into()),
        }
    }
    let refused = |refused: WebhookProvisioned| match refused {
        WebhookProvisioned::Exists => conflict("webhook_exists"),
        WebhookProvisioned::WorkflowExists => conflict("workflow_exists"),
        WebhookProvisioned::Provisioned { .. } => problem::internal(),
    };
    match state
        .engine
        .webhook_provision_refusal(&request.workflow, request.replace)
    {
        Ok(None) => {}
        Ok(Some(reason)) => return Err(refused(reason).into()),
        Err(error) => return Err(failed(error).into()),
    }
    let Ok((token, verifier)) = mint() else {
        tracing::error!("no randomness for a webhook token");
        return Err(problem::internal().into());
    };
    let outcome = state
        .engine
        .provision_webhook(&request.workflow, &verifier, request.replace)
        .await;
    Ok(match outcome {
        Ok(WebhookProvisioned::Provisioned { generation }) => (
            StatusCode::CREATED,
            Json(WebhookCreated {
                token,
                generation,
                workflow: request.workflow,
                path: "/api/v1/events".to_owned(),
            }),
        )
            .into_response(),
        Ok(reason) => refused(reason),
        Err(error) => failed(error),
    })
}
