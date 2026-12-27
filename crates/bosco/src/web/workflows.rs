//! Workflows and their runs: reading them, and the owner's acts on one: pause, cancel a run,
//! retire, restore, start by hand, go back to an earlier version.

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use bosco_api::web::{
    RunQuery, WorkflowPause, WorkflowQuery, WorkflowRetirementApplied, WorkflowRetirementRequest,
    WorkflowRollbackRequest, WorkflowVersions,
};
use bosco_engine::{
    ALREADY_ACTIVE, EngineError, HandStart, NOT_FOUND, Proposal, RunCancelOutcome, UNKNOWN_VERSION,
    WorkflowRetirementAction, WorkflowRetirementOutcome,
};

use super::request::{NO_OWN_LIMIT, empty_body, engine_read, found, json, object, params};
use super::{
    HostState,
    problem::{self, Refusal},
};

pub(super) async fn list(
    State(state): State<HostState>,
    query: Result<Query<WorkflowQuery>, QueryRejection>,
) -> Response {
    let Ok(Query(query)) = query else {
        return problem::malformed();
    };
    json(engine_read(state.engine, move |engine| engine.workflows(&query)).await)
}

pub(super) async fn detail(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
) -> Result<Response, Refusal> {
    let id = params(id)?;
    Ok(found(
        engine_read(state.engine, move |engine| engine.workflow(&id)).await,
    ))
}

/// `GET /api/v1/workflows/{id}/definition` (Owner): the active version as stored.
pub(super) async fn definition(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
) -> Response {
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    found(engine_read(state.engine, move |engine| engine.workflow_definition(&id)).await)
}

pub(super) async fn runs(
    State(state): State<HostState>,
    query: Result<Query<RunQuery>, QueryRejection>,
) -> Response {
    let Ok(Query(query)) = query else {
        return problem::malformed();
    };
    json(engine_read(state.engine, move |engine| engine.runs(&query)).await)
}

pub(super) async fn run(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
) -> Result<Response, Refusal> {
    let id = params(id)?;
    Ok(found(
        engine_read(state.engine, move |engine| engine.run(&id)).await,
    ))
}

// The owner's pause and resume of any workflow (class Owner): `GET /api/v1/workflows/{id}/pause`
// reads it, `POST .../pause` and `.../resume` (empty body) change it. Each answers the workflow
// as it is after the request; doing either twice is the same as once.

fn pause_answer(outcome: Result<Option<WorkflowPause>, EngineError>) -> Response {
    match outcome {
        Ok(Some(pause)) => Json(pause).into_response(),
        Ok(None) => problem::not_found(),
        Err(error) => {
            tracing::error!(%error, "a workflow pause failed");
            problem::unavailable()
        }
    }
}

pub(super) async fn read_pause(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
) -> Result<Response, Refusal> {
    let id = params(id)?;
    let engine = state.engine.clone();
    Ok(
        match tokio::task::spawn_blocking(move || engine.workflow_pause(&id)).await {
            Ok(outcome) => pause_answer(outcome),
            Err(_) => problem::unavailable(),
        },
    )
}

pub(super) async fn pause(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let id = params(id)?;
    empty_body(body)?;
    Ok(pause_answer(state.engine.pause_workflow(&id).await))
}

pub(super) async fn resume(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let id = params(id)?;
    empty_body(body)?;
    Ok(pause_answer(state.engine.resume_workflow(&id).await))
}

// The owner cancels one run (class Owner): `GET /api/v1/runs/{id}/cancellation` says what it
// would act on, `POST /api/v1/runs/{id}/cancel` does it. The request names nothing it read:
// whatever the run became meanwhile, the owner wants it stopped, and the answer says whether it
// ended or ends after its current step. Store faults answer `503 unavailable` without detail.

/// `200 {state, cancel_requested, sentences, refusal}`, `404` when no such run exists.
pub(super) async fn read_cancellation(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
) -> Response {
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    let engine = state.engine.clone();
    match tokio::task::spawn_blocking(move || engine.run_cancellation(&id)).await {
        Ok(Ok(Some(read))) => Json(read).into_response(),
        Ok(Ok(None)) => problem::not_found(),
        Ok(Err(error)) => {
            tracing::error!(%error, "reading a run cancellation failed");
            problem::unavailable()
        }
        Err(_) => problem::unavailable(),
    }
}

/// No body, or `{}`: `200 {state, cancel_requested}`, the same when the run was already asked to
/// stop; `400 malformed` for any other body; `404`; `409 run_finished` with nothing written.
pub(super) async fn cancel(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let id = params(id)?;
    empty_body(body)?;
    Ok(match state.engine.cancel_run(&id).await {
        Ok(RunCancelOutcome::Accepted(run)) => Json(run).into_response(),
        Ok(RunCancelOutcome::Finished) => {
            problem::problem(StatusCode::CONFLICT, "run_finished", vec![])
        }
        Ok(RunCancelOutcome::Missing) => problem::not_found(),
        Err(error) => {
            tracing::error!(%error, "cancelling a run failed");
            problem::unavailable()
        }
    })
}

// The owner retires a workflow and brings it back (class Owner): `GET
// /api/v1/workflows/{id}/retirement` says what the action the workflow's state offers would act
// on, and `POST /api/v1/workflows/{id}/retire` or `/restore` confirms it with the state and
// version read, so a page left open in another tab changes nothing by mistake.
//
// A confirmation is never retried here: after an unclear answer the client reads again. Store
// faults answer `503 unavailable` without detail.

/// `GET /api/v1/workflows/{id}/retirement`: `200`, `404` when no such workflow exists, `503
/// unavailable`.
pub(super) async fn read_retirement(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
) -> Response {
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    let engine = state.engine.clone();
    match tokio::task::spawn_blocking(move || engine.workflow_retirement(&id)).await {
        Ok(Ok(Some(read))) => Json(read).into_response(),
        Ok(Ok(None)) => problem::not_found(),
        Ok(Err(error)) => {
            tracing::error!(%error, "reading a workflow retirement failed");
            problem::unavailable()
        }
        Err(_) => problem::unavailable(),
    }
}

/// `POST /api/v1/workflows/{id}/retire`.
pub(super) async fn retire(
    state: State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    confirm(state, id, body, WorkflowRetirementAction::Retire).await
}

/// `POST /api/v1/workflows/{id}/restore`.
pub(super) async fn restore(
    state: State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    confirm(state, id, body, WorkflowRetirementAction::Restore).await
}

/// `{"state", "active_version"}` as read: `200 {"state"}` once committed; `400 malformed` for any
/// other body; `404`; `409 already_retired`, `not_retired`, `workflow_changed`,
/// `persona_missing` or `paused_with_waiting_runs` with nothing written; `503 unavailable`.
async fn confirm(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
    action: WorkflowRetirementAction,
) -> Result<Response, Refusal> {
    let id = params(id)?;
    let read: WorkflowRetirementRequest = object(body, NO_OWN_LIMIT)?;
    let outcome = state
        .engine
        .apply_workflow_retirement(&id, action, read)
        .await;
    Ok(match outcome {
        Ok(WorkflowRetirementOutcome::Applied(state)) => {
            Json(WorkflowRetirementApplied { state }).into_response()
        }
        Ok(WorkflowRetirementOutcome::Refused(code)) => {
            problem::problem(StatusCode::CONFLICT, code, vec![])
        }
        Ok(WorkflowRetirementOutcome::Missing) => problem::not_found(),
        Err(error) => {
            tracing::error!(%error, "confirming a workflow retirement failed");
            problem::unavailable()
        }
    })
}

/// `POST /api/v1/workflows/{id}/run`: the owner starts a scheduled workflow before its hour.
/// `200 {"run_id", "already"}`, `already` when an earlier press stands for this one; `404`;
/// `409 not_scheduled`, `not_in_service`, `paused`, `persona_paused` or
/// `runs_per_day_reached` with nothing written; `503 unavailable`.
pub(super) async fn run_now(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
) -> Result<Response, Refusal> {
    let id = params(id)?;
    let started = |run_id: String, already: bool| {
        Json(serde_json::json!({"run_id": run_id, "already": already})).into_response()
    };
    Ok(match state.engine.start_by_hand(&id).await {
        Ok(HandStart::Started(run)) => started(run, false),
        Ok(HandStart::Already(run)) => started(run, true),
        Ok(HandStart::Refused(code)) => problem::problem(StatusCode::CONFLICT, code, vec![]),
        Ok(HandStart::Missing) => problem::not_found(),
        Err(error) => {
            tracing::error!(%error, "starting a workflow by hand failed");
            problem::unavailable()
        }
    })
}

// A workflow's version history and the return to an earlier version.
//
// `GET /api/v1/workflows/{id}/versions` (class Read) lists the stored versions as metadata: the
// number, hash, base, sentence and proposal state of each, never a definition. The stored
// definition itself stays behind the Owner-only `/definition` route.
//
// `POST /api/v1/workflows/{id}/rollback` (class Owner, so cookie, CSRF header and origin) proposes
// a stored version's content again as the next version. It activates nothing: its `200` body
// names the proposal, which the owner accepts as any other.

/// `{"version": <n>}` is a few bytes; anything longer is not that body.
const MAX_ROLLBACK_BYTES: usize = 256;

/// `GET /api/v1/workflows/{id}/versions`: `200 {"items": [...], "active_version": n}`, newest
/// first, `active_version` absent while none is active; `404 not_found` for an unknown workflow.
pub(super) async fn versions(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
) -> Result<Response, Refusal> {
    let id = params(id)?;
    Ok(found(
        engine_read(state.engine, move |engine| {
            Ok(engine
                .workflow_versions(&id)?
                .map(|items| WorkflowVersions {
                    active_version: items.iter().find(|v| v.active).map(|v| v.version),
                    items,
                }))
        })
        .await,
    ))
}

/// `POST /api/v1/workflows/{id}/rollback` with exactly `{"version": <integer >= 1>}`:
/// `200` with `{"proposal", "version"}` of the new version; `404 not_found` (no such workflow) or `404 unknown_version`;
/// `409 already_active` (the version is the active one or has its exact content); `422 invalid`
/// with the diagnostics when the stored definition no longer validates; `400 malformed` for any
/// other body. Nothing is stored for a refusal.
pub(super) async fn rollback(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let id = params(id)?;
    let WorkflowRollbackRequest { version } =
        object::<WorkflowRollbackRequest>(body, MAX_ROLLBACK_BYTES)?;
    if version == 0 {
        return Err(problem::malformed().into());
    }
    Ok(
        match state.engine.propose_workflow_rollback(&id, version).await {
            Ok(Proposal::Proposed {
                proposal, version, ..
            }) => {
                Json(serde_json::json!({"proposal": proposal, "version": version})).into_response()
            }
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
        },
    )
}
