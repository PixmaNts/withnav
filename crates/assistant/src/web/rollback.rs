//! A workflow's version history and the return to an earlier version.
//!
//! `GET /api/v1/workflows/{id}/versions` (class Read) lists the stored versions as metadata: the
//! number, hash, base, sentence and card state of each, never a definition. It is Read because
//! `GET /api/v1/workflows/{id}` already shows the active sentence to the bearer, and the cards
//! (also Read) already carry each proposed definition in full, refused ones included; the list
//! adds no content those do not show. The stored definition itself stays behind the Owner-only
//! `/definition` route.
//!
//! `POST /api/v1/workflows/{id}/rollback` (class Owner, so cookie, CSRF header and origin) proposes
//! a stored version's content again as the next version. It activates nothing: its `200` body is
//! the pending change card, which the owner answers as any other.

use assistant_api::web::{WorkflowRollbackRequest, WorkflowVersions};
use assistant_engine::{ALREADY_ACTIVE, NOT_FOUND, Proposal, UNKNOWN_VERSION};
use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

use super::handlers::{engine_read, found};
use super::pause::json_object;
use super::{HostState, problem};

/// `{"version": <n>}` is a few bytes; anything longer is not that body.
const MAX_ROLLBACK_BYTES: usize = 256;

/// `GET /api/v1/workflows/{id}/versions`: `200 {"items": [...], "active_version": n}`, newest
/// first, `active_version` absent while none is active; `404 not_found` for an unknown workflow.
pub(super) async fn versions(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
) -> Response {
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    found(
        engine_read(state.engine, move |engine| {
            Ok(engine
                .workflow_versions(&id)?
                .map(|items| WorkflowVersions {
                    active_version: items.iter().find(|v| v.active).map(|v| v.version),
                    items,
                }))
        })
        .await,
    )
}

/// `POST /api/v1/workflows/{id}/rollback` with exactly `{"version": <integer >= 1>}`:
/// `200` with the pending change card of the new version, whose diff is the active version
/// against the one proposed again; `404 not_found` (no such workflow) or `404 unknown_version`;
/// `409 already_active` (the version is the active one or has its exact content); `422 invalid`
/// with the diagnostics when the stored definition no longer validates; `400 malformed` for any
/// other body. Nothing is stored for a refusal.
pub(super) async fn rollback(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    let Ok(body) = body else {
        return problem::malformed();
    };
    if body.len() > MAX_ROLLBACK_BYTES || !json_object(&body) {
        return problem::malformed();
    }
    // The closed body type refuses unknown and duplicate fields, a negative, fractional or
    // string version; a version of 0 never exists.
    let Ok(WorkflowRollbackRequest { version }) = serde_json::from_slice(&body) else {
        return problem::malformed();
    };
    if version == 0 {
        return problem::malformed();
    }
    match state.engine.propose_workflow_rollback(&id, version).await {
        Ok(Proposal::Proposed { card, .. }) => Json(card).into_response(),
        Ok(Proposal::Invalid(errors)) => match errors.as_slice() {
            [only] if only.code == NOT_FOUND => problem::not_found(),
            [only] if only.code == UNKNOWN_VERSION => {
                problem::problem(StatusCode::NOT_FOUND, "unknown_version", vec![])
            }
            [only] if only.code == ALREADY_ACTIVE => {
                problem::problem(StatusCode::CONFLICT, "already_active", vec![])
            }
            _ => problem::problem(StatusCode::UNPROCESSABLE_ENTITY, "invalid", errors),
        },
        Err(error) => {
            tracing::error!(%error, "proposing a workflow rollback failed");
            problem::internal()
        }
    }
}
