//! The assistant's authenticated HTTP API. Durable events are replayed directly from work.db.

use std::{collections::VecDeque, convert::Infallible, path::PathBuf, sync::Arc, time::Duration};

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    auth,
    domain::{DomainStore, Error, WorkCounts},
    workflow::WorkflowError,
};

#[derive(Clone)]
pub struct ApiState {
    db: PathBuf,
    token: Arc<str>,
}

impl ApiState {
    pub fn new(db: PathBuf, token: String) -> Result<Self, &'static str> {
        auth::validate_token(&token)?;
        Ok(Self {
            db,
            token: token.into(),
        })
    }

    fn open(&self) -> Result<DomainStore, Error> {
        DomainStore::open(&self.db)
    }
}

pub fn router(state: ApiState) -> Router {
    let api = Router::new()
        .route("/v1/today", get(today))
        .route("/v1/work", get(work))
        .route("/v1/work/{id}", get(detail))
        .route("/v1/work/{id}/complete", post(complete))
        .route("/v1/decisions/{id}/answer", post(answer))
        .route("/v1/suggestions/{id}/hide", post(hide))
        .route("/v1/undo/{id}", post(undo))
        .route("/v1/workflows", get(workflows))
        .route("/v1/workflows/{id}", get(workflow_detail))
        .route("/v1/team", get(team))
        .route("/v1/sources", get(sources))
        .route("/v1/events", get(events))
        .route_layer(middleware::from_fn_with_state(state.clone(), authenticate));
    api.fallback(crate::assets::serve).with_state(state)
}

async fn authenticate(
    State(state): State<ApiState>,
    request: axum::extract::Request,
    next: Next,
) -> Response {
    if !auth::authorized(request.headers(), &state.token) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"unauthorized"})),
        )
            .into_response();
    }
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

enum ApiError {
    Domain(Error),
    /// A workflow failure no client input can cause; logged, reported as `internal`.
    Workflow(WorkflowError),
}
impl From<Error> for ApiError {
    fn from(value: Error) -> Self {
        Self::Domain(value)
    }
}
impl From<WorkflowError> for ApiError {
    fn from(value: WorkflowError) -> Self {
        match value {
            WorkflowError::Domain(error) => Self::Domain(error),
            other => Self::Workflow(other),
        }
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let error = match self {
            Self::Domain(error) => error,
            Self::Workflow(error) => {
                tracing::error!(%error, "assistant API workflow call failed");
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"error":"internal"})),
                )
                    .into_response();
            }
        };
        let (status, code) = match &error {
            Error::NotFound { .. } => (StatusCode::NOT_FOUND, "not_found"),
            Error::Invalid(_) => (StatusCode::BAD_REQUEST, "invalid"),
            Error::Stale(_) => (StatusCode::CONFLICT, "stale"),
            Error::UndoExpired => (StatusCode::CONFLICT, "undo_expired"),
            Error::Database(_) | Error::Json(_) => (StatusCode::INTERNAL_SERVER_ERROR, "internal"),
        };
        if status == StatusCode::INTERNAL_SERVER_ERROR {
            tracing::error!(%error, "assistant API failed");
        }
        (status, Json(json!({"error":code}))).into_response()
    }
}

type ApiResult = Result<Json<Value>, ApiError>;

fn now() -> i64 {
    let ms = time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000;
    i64::try_from(ms).unwrap_or(i64::MAX)
}

async fn today(State(state): State<ApiState>) -> ApiResult {
    Ok(Json(json!(state.open()?.today(now())?)))
}

#[derive(Default, Deserialize)]
struct WorkQuery {
    status: Option<String>,
}

async fn work(State(state): State<ApiState>, Query(query): Query<WorkQuery>) -> ApiResult {
    let filter = query.status.as_deref().unwrap_or("open");
    if !matches!(filter, "open" | "done" | "all") {
        return Err(Error::Invalid("status must be open, done or all".into()).into());
    }
    let all = state.open()?.items()?;
    let done = all.iter().filter(|item| item.is_closed()).count();
    let counts = WorkCounts {
        open: all.len() - done,
        done,
        all: all.len(),
    };
    let items: Vec<_> = all
        .into_iter()
        .filter(|item| match filter {
            "open" => !item.is_closed(),
            "done" => item.is_closed(),
            _ => true,
        })
        .collect();
    Ok(Json(json!({"items":items,"counts":counts})))
}

async fn detail(State(state): State<ApiState>, Path(id): Path<String>) -> ApiResult {
    Ok(Json(json!(state.open()?.detail(&id)?)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    answer: String,
}
async fn answer(
    State(state): State<ApiState>,
    Path(id): Path<String>,
    Json(body): Json<Answer>,
) -> ApiResult {
    // Runs after `authenticate`: the bearer token is the owner proof behind the workflow path.
    Ok(Json(crate::workflow::api::answer_decision(
        &state.db,
        &id,
        &body.answer,
        now(),
    )?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Complete {
    status: String,
}
async fn complete(
    State(state): State<ApiState>,
    Path(id): Path<String>,
    Json(body): Json<Complete>,
) -> ApiResult {
    Ok(Json(json!(state.open()?.complete_item(
        &id,
        &body.status,
        now()
    )?)))
}

async fn hide(State(state): State<ApiState>, Path(id): Path<String>) -> ApiResult {
    Ok(Json(json!(state.open()?.hide_suggestion(&id, now())?)))
}
async fn undo(State(state): State<ApiState>, Path(id): Path<String>) -> ApiResult {
    state.open()?.undo(&id, now())?;
    Ok(Json(json!({"ok":true})))
}
async fn workflows(State(state): State<ApiState>) -> ApiResult {
    Ok(Json(json!({"workflows":state.open()?.workflows()?})))
}
async fn workflow_detail(State(state): State<ApiState>, Path(id): Path<String>) -> ApiResult {
    let store = state.open()?;
    let workflow = store
        .workflows()?
        .into_iter()
        .find(|w| w.id == id)
        .ok_or_else(|| Error::NotFound {
            kind: "workflow".into(),
            id: id.clone(),
        })?;
    Ok(Json(
        json!({"workflow":workflow,"versions":store.workflow_versions(&id)?,"runs":store.runs(&id)?}),
    ))
}
async fn team(State(state): State<ApiState>) -> ApiResult {
    let store = state.open()?;
    Ok(Json(
        json!({"personas":store.personas()?,"items":store.items()?,"workflows":store.workflows()?}),
    ))
}
async fn sources(State(state): State<ApiState>) -> ApiResult {
    Ok(Json(json!({"sources":state.open()?.health()?})))
}

async fn events(
    State(state): State<ApiState>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let cursor = match headers.get("last-event-id") {
        Some(id) => id
            .to_str()
            .ok()
            .and_then(|s| s.parse::<i64>().ok())
            .filter(|n| *n >= 0)
            .ok_or_else(|| Error::Invalid("invalid Last-Event-ID".into()))?,
        None => 0,
    };
    // Validate database availability before sending SSE headers.
    let initial: VecDeque<_> = state.open()?.after(cursor)?.into();
    if cursor > 0 && initial.is_empty() {
        let last = state.open()?.latest_sequence()?;
        if cursor > last {
            return Err(Error::Invalid("Last-Event-ID is ahead of the event log".into()).into());
        }
    }
    let stream = futures_util::stream::unfold(
        (state, initial, cursor),
        move |(state, mut pending, mut cursor)| async move {
            loop {
                if let Some(item) = pending.pop_front() {
                    cursor = item.seq;
                    let event = Event::default()
                        .id(item.seq.to_string())
                        .event(item.kind.clone())
                        .data(serde_json::to_string(&item).expect("event serializes"));
                    return Some((Ok::<_, Infallible>(event), (state, pending, cursor)));
                }
                match state.open().and_then(|store| store.after(cursor)) {
                    Ok(rows) if !rows.is_empty() => {
                        pending = rows.into();
                        continue;
                    }
                    Ok(_) => {}
                    Err(error) => {
                        tracing::error!(%error, "event stream ended");
                        return None;
                    }
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        },
    );
    let mut response = Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    Ok(response)
}
