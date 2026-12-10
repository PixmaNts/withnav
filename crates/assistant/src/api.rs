//! The assistant's authenticated HTTP API. Durable events are replayed directly from work.db.

mod workflow_edit;

use std::{collections::VecDeque, convert::Infallible, path::PathBuf, sync::Arc, time::Duration};

use axum::{
    Extension, Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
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
    ask::{Channel, Conversations},
    auth,
    domain::{DomainStore, Error, WorkCounts},
    pairing::{PairingStore, SESSION_TTL},
    personas::Persona,
    workflow::WorkflowError,
};

#[derive(Clone)]
pub struct ApiState {
    db: PathBuf,
    browser_db: PathBuf,
    token: Arc<str>,
    /// Woken when an owner message is admitted, so the persona dispatcher answers it now.
    ask_wakeup: Option<Arc<tokio::sync::Notify>>,
    telegram: Option<crate::gateway::telegram::TelegramConfig>,
    telegram_enabled: bool,
}

impl ApiState {
    pub fn new(db: PathBuf, token: String) -> Result<Self, &'static str> {
        auth::validate_token(&token)?;
        Ok(Self {
            browser_db: db.with_file_name("browser.db"),
            db,
            token: token.into(),
            ask_wakeup: None,
            telegram: None,
            telegram_enabled: false,
        })
    }

    /// Wakes `wakeup` after each admitted Ask message.
    pub fn with_ask_wakeup(mut self, wakeup: Arc<tokio::sync::Notify>) -> Self {
        self.ask_wakeup = Some(wakeup);
        self
    }

    pub fn with_telegram(
        mut self,
        config: Option<crate::gateway::telegram::TelegramConfig>,
        enabled: bool,
    ) -> Self {
        self.telegram = config;
        self.telegram_enabled = enabled;
        self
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
        .merge(workflow_edit::routes())
        .route("/v1/team", get(team))
        .route("/v1/sources", get(sources))
        .route("/v1/channels/telegram", get(telegram_channel))
        .route("/v1/events", get(events))
        .route("/v1/decisions", get(decisions))
        .route("/v1/suggestions", get(suggestions))
        .route("/v1/ask", get(ask_thread).post(ask_send))
        .route("/v1/threads/{persona}", get(persona_thread))
        .route("/v1/session", get(session))
        .route("/v1/logout", post(logout))
        .route_layer(middleware::from_fn_with_state(state.clone(), authenticate));
    let public = Router::new().route("/v1/pair/exchange", post(exchange));
    api.merge(public)
        .fallback(crate::assets::serve)
        .with_state(state)
}

#[derive(Clone, Copy)]
enum Authenticated {
    Bearer,
    Cookie { expires_at: i64 },
}

async fn authenticate(
    State(state): State<ApiState>,
    mut request: axum::extract::Request,
    next: Next,
) -> Response {
    let headers = request.headers();
    let via = if auth::authorized(headers, &state.token) {
        Authenticated::Bearer
    } else if let Some(secret) = auth::session_cookie(headers) {
        let secret = secret.to_owned();
        let expires_at = match browser_operation(state.browser_db, move |store| {
            store.session_expiry(&secret, now())
        })
        .await
        {
            Ok(Some(expires_at)) => expires_at,
            Ok(None) => return error_response(StatusCode::UNAUTHORIZED, "unauthorized"),
            Err(error) => return error.into_response(),
        };
        if !matches!(*request.method(), Method::GET | Method::HEAD)
            && (headers
                .get("x-assistant-request")
                .is_none_or(|value| value != "1")
                || !auth::origin_allowed(headers))
        {
            return error_response(StatusCode::FORBIDDEN, "forbidden");
        }
        Authenticated::Cookie { expires_at }
    } else {
        return error_response(StatusCode::UNAUTHORIZED, "unauthorized");
    };
    request.extensions_mut().insert(via);
    no_store(next.run(request).await)
}

fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn error_response(status: StatusCode, code: &'static str) -> Response {
    no_store((status, Json(json!({"error":code}))).into_response())
}

pub(crate) struct BrowserError;

impl IntoResponse for BrowserError {
    fn into_response(self) -> Response {
        error_response(StatusCode::INTERNAL_SERVER_ERROR, "internal")
    }
}

pub(crate) async fn browser_operation<T: Send + 'static>(
    path: PathBuf,
    operation: impl FnOnce(&mut PairingStore) -> anyhow::Result<T> + Send + 'static,
) -> Result<T, BrowserError> {
    match tokio::task::spawn_blocking(move || operation(&mut PairingStore::open(&path)?)).await {
        Ok(Ok(value)) => Ok(value),
        _ => {
            tracing::error!("assistant browser credential operation failed");
            Err(BrowserError)
        }
    }
}

#[derive(Deserialize)]
struct PairCode {
    code: String,
}

async fn exchange(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Json(body): Json<PairCode>,
) -> Result<Response, BrowserError> {
    if !auth::origin_allowed(&headers) {
        return Ok(error_response(StatusCode::FORBIDDEN, "forbidden"));
    }
    let session = browser_operation(state.browser_db, move |store| {
        store.exchange(&body.code, now())
    })
    .await?;
    Ok(match session {
        Some((secret, _)) => cookie_response(&secret, SESSION_TTL / 1000),
        None => error_response(StatusCode::FORBIDDEN, "invalid_code"),
    })
}

fn cookie_response(secret: &str, max_age: i64) -> Response {
    let mut response = StatusCode::NO_CONTENT.into_response();
    let mut cookie = HeaderValue::from_str(&format!(
        "{}={secret}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age}",
        auth::SESSION_COOKIE,
    ))
    .expect("session secret is hex");
    cookie.set_sensitive(true);
    response.headers_mut().insert(header::SET_COOKIE, cookie);
    no_store(response)
}

async fn session(Extension(via): Extension<Authenticated>) -> Json<Value> {
    Json(match via {
        Authenticated::Bearer => json!({"via":"bearer"}),
        Authenticated::Cookie { expires_at } => json!({"via":"cookie", "expires_at":expires_at}),
    })
}

async fn logout(
    State(state): State<ApiState>,
    Extension(via): Extension<Authenticated>,
    headers: HeaderMap,
) -> Result<Response, BrowserError> {
    match via {
        Authenticated::Bearer => Ok(StatusCode::NO_CONTENT.into_response()),
        Authenticated::Cookie { .. } => {
            let secret = auth::session_cookie(&headers)
                .expect("cookie authenticated")
                .to_owned();
            browser_operation(state.browser_db, move |store| store.revoke(&secret)).await?;
            Ok(cookie_response("", 0))
        }
    }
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
struct WindowQuery {
    window: Option<String>,
}

/// `true` for `?window=recent`, `false` for none or `?window=all`.
fn recent(query: &WindowQuery) -> Result<bool, ApiError> {
    match query.window.as_deref() {
        None | Some("all") => Ok(false),
        Some("recent") => Ok(true),
        Some(_) => Err(Error::Invalid("window must be all or recent".into()).into()),
    }
}

async fn decisions(State(state): State<ApiState>, Query(query): Query<WindowQuery>) -> ApiResult {
    let store = state.open()?;
    let decisions = if recent(&query)? {
        store.recent_decisions(now())?
    } else {
        store.decisions()?
    };
    Ok(Json(json!({"decisions":decisions})))
}

async fn suggestions(State(state): State<ApiState>, Query(query): Query<WindowQuery>) -> ApiResult {
    let store = state.open()?;
    let suggestions = if recent(&query)? {
        store.recent_suggestions(now())?
    } else {
        store.suggestions()?
    };
    Ok(Json(json!({"suggestions":suggestions})))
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
    // Bearer or paired-cookie authentication is checked by the route middleware.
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
    let versions = store.workflow_versions(&id)?;
    let studio = crate::workflow::studio::summary(store.connection(), &workflow, &versions)?;
    Ok(Json(
        json!({"workflow":workflow,"versions":versions,"runs":store.runs(&id)?,"studio":studio}),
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

fn thread_of(state: &ApiState, persona: Persona) -> Result<Value, ApiError> {
    let conversations = Conversations::open(&state.db)?;
    Ok(json!({
        "thread": persona.id(),
        "messages": conversations.thread(persona)?,
        "awaiting": conversations.awaiting(persona)?,
    }))
}

async fn ask_thread(State(state): State<ApiState>) -> ApiResult {
    Ok(Json(thread_of(&state, Persona::Coordinator)?))
}

async fn persona_thread(State(state): State<ApiState>, Path(persona): Path<String>) -> ApiResult {
    let persona = Persona::conversational(&persona).ok_or_else(|| Error::NotFound {
        kind: "thread".into(),
        id: persona.clone(),
    })?;
    Ok(Json(thread_of(&state, persona)?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AskBody {
    text: String,
    #[serde(default)]
    client_id: Option<String>,
}

async fn ask_send(
    State(state): State<ApiState>,
    Json(body): Json<AskBody>,
) -> Result<Response, ApiError> {
    // Bearer or paired-cookie authentication is checked by the route middleware: this is the
    // owner's own word.
    let admitted = Conversations::open(&state.db)?.admit(
        Persona::Coordinator,
        &Channel::Web {
            client_id: body.client_id,
        },
        &body.text,
        now(),
    )?;
    if admitted.new
        && let Some(wakeup) = &state.ask_wakeup
    {
        wakeup.notify_one();
    }
    let mut thread = thread_of(&state, Persona::Coordinator)?;
    thread["message"] = json!(admitted.message);
    Ok((StatusCode::ACCEPTED, Json(thread)).into_response())
}

async fn telegram_channel(State(state): State<ApiState>) -> Result<Json<Value>, BrowserError> {
    tokio::task::spawn_blocking(move || {
        crate::channels::telegram(&state.db, state.telegram.as_ref(), state.telegram_enabled)
    })
    .await
    .map_err(|_| BrowserError)?
    .map(Json)
    .map_err(|_| BrowserError)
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
