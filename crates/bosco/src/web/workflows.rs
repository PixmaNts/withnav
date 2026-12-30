//! Workflows and their runs: reading them, and the owner's acts on one: pause, cancel a run,
//! retire, restore, start by hand, go back to an earlier version.
//!
//! A version's definition stays behind the Owner-only `/definition` route: the history, open to
//! the bearer, lists metadata only.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use bosco_core::api::web::{
    RunQuery, WorkflowQuery, WorkflowRetirementApplied, WorkflowRetirementRequest,
    WorkflowRollbackRequest, WorkflowVersions,
};
use bosco_engine::{
    ALREADY_ACTIVE, HandStart, NOT_FOUND, Proposal, RunCancelOutcome, UNKNOWN_VERSION,
    WorkflowRetirementAction, WorkflowRetirementOutcome,
};

use super::HostState;
use super::problem::{self, Refusal};
use super::request::{Empty, Object, PathOf, QueryOf, engine_read, found};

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

pub(super) async fn list(
    State(state): State<HostState>,
    QueryOf(query): QueryOf<WorkflowQuery>,
) -> Result<impl IntoResponse, Refusal> {
    let list = engine_read(state.engine, move |engine| engine.workflows(&query)).await?;
    Ok(Json(list))
}

pub(super) async fn detail(
    State(state): State<HostState>,
    PathOf(id): PathOf,
) -> Result<impl IntoResponse, Refusal> {
    found(engine_read(state.engine, move |engine| engine.workflow(&id)).await?)
}

/// `GET /api/v1/workflows/{id}/definition`: the active version as stored.
pub(super) async fn definition(
    State(state): State<HostState>,
    PathOf(id): PathOf,
) -> Result<impl IntoResponse, Refusal> {
    found(engine_read(state.engine, move |engine| engine.workflow_definition(&id)).await?)
}

pub(super) async fn runs(
    State(state): State<HostState>,
    QueryOf(query): QueryOf<RunQuery>,
) -> Result<impl IntoResponse, Refusal> {
    let runs = engine_read(state.engine, move |engine| engine.runs(&query)).await?;
    Ok(Json(runs))
}

pub(super) async fn run(
    State(state): State<HostState>,
    PathOf(id): PathOf,
) -> Result<impl IntoResponse, Refusal> {
    found(engine_read(state.engine, move |engine| engine.run(&id)).await?)
}

pub(super) async fn read_pause(
    State(state): State<HostState>,
    PathOf(id): PathOf,
) -> Result<impl IntoResponse, Refusal> {
    found(engine_read(state.engine, move |engine| engine.workflow_pause(&id)).await?)
}

/// Each answers the workflow as it is after the request; doing either twice is the same as once.
pub(super) async fn pause(
    State(state): State<HostState>,
    PathOf(id): PathOf,
    _: Empty,
) -> Result<impl IntoResponse, Refusal> {
    found(state.engine.pause_workflow(&id).await?)
}

pub(super) async fn resume(
    State(state): State<HostState>,
    PathOf(id): PathOf,
    _: Empty,
) -> Result<impl IntoResponse, Refusal> {
    found(state.engine.resume_workflow(&id).await?)
}

/// What a cancellation would act on: `200 {state, cancel_requested, sentences, refusal}`.
pub(super) async fn read_cancellation(
    State(state): State<HostState>,
    PathOf(id): PathOf,
) -> Result<impl IntoResponse, Refusal> {
    found(engine_read(state.engine, move |engine| engine.run_cancellation(&id)).await?)
}

/// The request names nothing it read: whatever the run became meanwhile, the owner wants it
/// stopped, and the answer says whether it ended or ends after its current step. `409
/// run_finished` with nothing written.
pub(super) async fn cancel(
    State(state): State<HostState>,
    PathOf(id): PathOf,
    _: Empty,
) -> Result<impl IntoResponse, Refusal> {
    match state.engine.cancel_run(&id).await? {
        RunCancelOutcome::Accepted(run) => Ok(Json(run)),
        RunCancelOutcome::Finished => Err(problem::conflict("run_finished").into()),
        RunCancelOutcome::Missing => Err(problem::not_found().into()),
    }
}

/// What the action the workflow's state offers would act on.
pub(super) async fn read_retirement(
    State(state): State<HostState>,
    PathOf(id): PathOf,
) -> Result<impl IntoResponse, Refusal> {
    found(engine_read(state.engine, move |engine| engine.workflow_retirement(&id)).await?)
}

pub(super) async fn retire(
    state: State<HostState>,
    id: PathOf,
    body: Object<WorkflowRetirementRequest>,
) -> Result<impl IntoResponse, Refusal> {
    confirm(state, id, body, WorkflowRetirementAction::Retire).await
}

pub(super) async fn restore(
    state: State<HostState>,
    id: PathOf,
    body: Object<WorkflowRetirementRequest>,
) -> Result<impl IntoResponse, Refusal> {
    confirm(state, id, body, WorkflowRetirementAction::Restore).await
}

/// Confirms an action with the state and version read, so a page left open in another tab changes
/// nothing by mistake: `409 already_retired`, `not_retired`, `workflow_changed`,
/// `persona_missing` or `paused_with_waiting_runs` with nothing written.
async fn confirm(
    State(state): State<HostState>,
    PathOf(id): PathOf,
    Object(read): Object<WorkflowRetirementRequest>,
    action: WorkflowRetirementAction,
) -> Result<impl IntoResponse, Refusal> {
    let applied = state.engine.apply_workflow_retirement(&id, action, read);
    match applied.await? {
        WorkflowRetirementOutcome::Applied(state) => Ok(Json(WorkflowRetirementApplied { state })),
        WorkflowRetirementOutcome::Refused(code) => Err(problem::conflict(code).into()),
        WorkflowRetirementOutcome::Missing => Err(problem::not_found().into()),
    }
}

/// The owner starts a scheduled workflow before its hour: `200 {"run_id", "already"}`, `already`
/// when an earlier press stands for this one; `409 not_scheduled`, `not_in_service`, `paused`,
/// `persona_paused` or `runs_per_day_reached` with nothing written.
pub(super) async fn run_now(
    State(state): State<HostState>,
    PathOf(id): PathOf,
) -> Result<impl IntoResponse, Refusal> {
    let (run_id, already) = match state.engine.start_by_hand(&id).await? {
        HandStart::Started(run) => (run, false),
        HandStart::Already(run) => (run, true),
        HandStart::Refused(code) => return Err(problem::conflict(code).into()),
        HandStart::Missing => return Err(problem::not_found().into()),
    };
    Ok(Json(
        serde_json::json!({"run_id": run_id, "already": already}),
    ))
}

/// The stored versions, newest first, `active_version` absent while none is active.
pub(super) async fn versions(
    State(state): State<HostState>,
    PathOf(id): PathOf,
) -> Result<impl IntoResponse, Refusal> {
    let versions = engine_read(state.engine, move |engine| engine.workflow_versions(&id)).await?;
    found(versions.map(|items| WorkflowVersions {
        active_version: items.iter().find(|v| v.active).map(|v| v.version),
        items,
    }))
}

/// `{"version": <n>}` is a few bytes; anything longer is not that body.
const MAX_ROLLBACK_BYTES: usize = 256;

/// Proposes a stored version's content again as the next version; activates nothing. `200` with
/// `{"proposal", "version"}`; `404 not_found` or `unknown_version`; `409 already_active` (the
/// version is the active one or has its exact content); `422 invalid` when the stored definition
/// no longer validates. Nothing is stored for a refusal.
pub(super) async fn rollback(
    State(state): State<HostState>,
    PathOf(id): PathOf,
    Object(request): Object<WorkflowRollbackRequest, MAX_ROLLBACK_BYTES>,
) -> Result<impl IntoResponse, Refusal> {
    let version = request.version;
    if version == 0 {
        return Err(problem::malformed().into());
    }
    let errors = match state.engine.propose_workflow_rollback(&id, version).await? {
        Proposal::Proposed {
            proposal, version, ..
        } => {
            return Ok(Json(
                serde_json::json!({"proposal": proposal, "version": version}),
            ));
        }
        Proposal::Invalid(errors) => errors,
    };
    let refusal = match errors.as_slice() {
        [only] if only.code == NOT_FOUND => problem::not_found(),
        [only] if only.code == UNKNOWN_VERSION => {
            problem::problem(StatusCode::NOT_FOUND, "unknown_version", vec![])
        }
        [only] if only.code == ALREADY_ACTIVE => problem::conflict("already_active"),
        _ => problem::problem(StatusCode::UNPROCESSABLE_ENTITY, "invalid", errors),
    };
    Err(refusal.into())
}
