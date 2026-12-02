//! Owner HTTP boundary for workflow authoring. Mounted inside the shared auth/CSRF layer.

use super::*;
use crate::workflow::{OwnerGrant, edit, setup, studio};

pub(super) fn routes() -> Router<ApiState> {
    Router::new()
        .route(
            "/v1/workflows/invoice-setup",
            get(setup_review).post(setup_activate),
        )
        .route("/v1/workflows/{id}/edit", get(current).post(start))
        .route("/v1/workflows/{id}/edit-suggestions", get(suggestions))
        .route("/v1/workflows/{id}/graph", get(graph))
        .route("/v1/workflow-edits/{id}/clarify", post(clarify))
        .route("/v1/workflow-edits/{id}/activate", post(activate))
        .route("/v1/workflow-edits/{id}/revert", post(revert))
        .route("/v1/workflow-edits/{id}/discard", post(discard))
}

async fn setup_review() -> Json<Value> {
    Json(setup::review())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Setup {
    proposal: String,
    version_permissions: Vec<String>,
    standing_mandate: Vec<String>,
}

async fn setup_activate(
    State(state): State<ApiState>,
    Extension(via): Extension<Authenticated>,
    Json(body): Json<Setup>,
) -> ApiResult {
    let workflow = operate(state, move |db| {
        setup::activate(
            db,
            &owner(via),
            &body.proposal,
            &body.version_permissions,
            &body.standing_mandate,
            now(),
        )
    })
    .await?;
    Ok(Json(json!({"workflow": workflow})))
}

fn owner(via: Authenticated) -> OwnerGrant {
    OwnerGrant::authenticated(match via {
        Authenticated::Cookie { .. } => "web",
        Authenticated::Bearer => "bearer",
    })
    .expect("valid owner surface")
}

// Replay and SQLite run off the async request executor.
async fn operate<T: Send + 'static>(
    state: ApiState,
    f: impl FnOnce(&mut DomainStore) -> crate::domain::Result<T> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(move || f(&mut state.open()?))
        .await
        .map_err(|_| ApiError::Domain(Error::Database(rusqlite::Error::InvalidQuery)))?
        .map_err(ApiError::from)
}

async fn current(State(state): State<ApiState>, Path(id): Path<String>) -> ApiResult {
    let value = operate(state, move |db| {
        Ok(edit::current(db, &id)?.map_or(Value::Null, |e| e.view()))
    })
    .await?;
    Ok(Json(value))
}

async fn suggestions(State(state): State<ApiState>, Path(id): Path<String>) -> ApiResult {
    Ok(Json(
        operate(state, move |db| edit::suggestions(db, &id)).await?,
    ))
}

async fn graph(State(state): State<ApiState>, Path(id): Path<String>) -> ApiResult {
    Ok(Json(
        operate(state, move |db| studio::graph(db, &id)).await?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    request: String,
}

async fn start(
    State(state): State<ApiState>,
    Path(id): Path<String>,
    Json(body): Json<Start>,
) -> ApiResult {
    Ok(Json(
        operate(state, move |db| {
            Ok(edit::start(db, &id, &body.request, now())?.view())
        })
        .await?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Clarify {
    option_id: String,
}

async fn clarify(
    State(state): State<ApiState>,
    Path(id): Path<String>,
    Json(body): Json<Clarify>,
) -> ApiResult {
    Ok(Json(
        operate(state, move |db| {
            Ok(edit::clarify(db, &id, &body.option_id, now())?.view())
        })
        .await?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Activate {
    grant: bool,
}

async fn activate(
    State(state): State<ApiState>,
    Path(id): Path<String>,
    Extension(via): Extension<Authenticated>,
    Json(body): Json<Activate>,
) -> ApiResult {
    Ok(Json(
        operate(state, move |db| {
            Ok(edit::activate(db, &id, &owner(via), body.grant, now())?.view())
        })
        .await?,
    ))
}

async fn revert(
    State(state): State<ApiState>,
    Path(id): Path<String>,
    Extension(via): Extension<Authenticated>,
) -> ApiResult {
    Ok(Json(
        operate(state, move |db| {
            Ok(edit::revert(db, &id, &owner(via), now())?.view())
        })
        .await?,
    ))
}

async fn discard(
    State(state): State<ApiState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    operate(state, move |db| edit::discard(db, &id, now())).await?;
    Ok(StatusCode::NO_CONTENT)
}
