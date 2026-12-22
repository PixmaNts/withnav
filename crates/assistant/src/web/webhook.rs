//! The webhook source from the owner's page: `POST /api/v1/sources/webhook` creates it or
//! replaces its token. The token is in that one answer and nowhere else: the engine keeps its
//! SHA-256 alone, and nothing here logs it or puts it in an error. The same source can also be
//! provisioned offline with `assistant webhook provision`, which writes the token to a file.

use assistant_api::web::{WebhookCreate, WebhookCreated};
use assistant_engine::{EngineError, WebhookProvisioned};
use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use sha2::{Digest, Sha256};

use super::{HostState, problem};

/// A workflow id and two small fields; anything larger is not this body.
const MAX_BODY_BYTES: usize = 1024;

/// A 256-bit token in lowercase hex, the form [`super::events`] accepts, and its SHA-256.
fn mint() -> Result<(String, String), getrandom::Error> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes)?;
    let token = hex::encode(bytes);
    let verifier = hex::encode(Sha256::digest(token.as_bytes()));
    Ok((token, verifier))
}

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
pub(super) async fn create(
    State(state): State<HostState>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let Ok(body) = body else {
        return problem::malformed();
    };
    if body.len() > MAX_BODY_BYTES || !super::pause::json_object(&body) {
        return problem::malformed();
    }
    let Ok(request) = serde_json::from_slice::<WebhookCreate>(&body) else {
        return problem::malformed();
    };
    // Two creations never read one generation.
    let _guard = state.settings_lock.lock().await;
    if request.replace {
        match state.engine.webhook_source() {
            Ok(Some(source)) if Some(source.generation) == request.generation => {}
            Ok(Some(_)) => return conflict("generation_changed"),
            Ok(None) => return problem::not_found(),
            Err(error) => return failed(error),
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
        Ok(Some(reason)) => return refused(reason),
        Err(error) => return failed(error),
    }
    let Ok((token, verifier)) = mint() else {
        tracing::error!("no randomness for a webhook token");
        return problem::internal();
    };
    match state
        .engine
        .provision_webhook(&request.workflow, &verifier, request.replace)
        .await
    {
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
    }
}
