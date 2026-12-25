//! Route handlers. Engine reads are short blocking snapshots, run off the async threads.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use assistant_api::web::{
    CardAnswer, CardQuery, DemoInvoiceRequest, DemoInvoiceResult, PairExchange, RunQuery, Session,
    TaskQuery, WorkflowQuery,
};
use assistant_engine::cards::Surface;
use assistant_engine::demo::invoices::DemoInvoice;
use assistant_engine::{
    AutoTaskCounts, CardAnswered, Edit, Engine, EngineError, Finish, InvoiceSubmitted,
};
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Serialize;
use tokio_util::sync::CancellationToken;

use super::no_authentication::no_session;
use super::{Caller, HostState, browser, foreign_origin, problem};
use crate::auth;
use crate::pairing::SESSION_TTL;
use crate::persona_host::HostCore;
use crate::public_access::Client;

pub(crate) fn now_ms() -> i64 {
    let ms = time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000;
    i64::try_from(ms).unwrap_or(i64::MAX)
}

pub(super) fn rfc3339(ms: i64) -> String {
    time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
        .ok()
        .and_then(|t| {
            t.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .unwrap_or_default()
}

pub(super) async fn health() -> Response {
    Json(serde_json::json!({"status": "ok"})).into_response()
}

pub(super) async fn health_detail(State(state): State<HostState>) -> Response {
    let engine = state.engine.clone();
    let config_dir = state.config_dir.clone();
    let data_dir = state.data_dir.clone();
    let browser_db = state.browser_db.clone();
    let health_now = engine.current_time_ms();
    // What this host does, whatever the file says since it started.
    let authentication = crate::health::authentication(state.open_as.is_some());
    match tokio::task::spawn_blocking(move || {
        let (config_dir, data_dir) = match (config_dir, data_dir) {
            (Some(config_dir), Some(data_dir)) => (config_dir, data_dir),
            _ => crate::health::layout_from_browser_db(&browser_db),
        };
        crate::health::HealthDetail {
            authentication,
            ..crate::health::detail(engine.database_path(), &config_dir, &data_dir, health_now)
        }
    })
    .await
    {
        Ok(detail) => Json(detail).into_response(),
        Err(_) => problem::internal(),
    }
}

pub(super) async fn exchange(
    State(state): State<HostState>,
    Extension(client): Extension<Client>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    if foreign_origin(&headers, &state.origins) {
        return problem::origin(&headers);
    }
    if state.open_as.is_some() {
        return no_session();
    }
    // A body over the limit or cut short is malformed input, like bad JSON.
    let Ok(body) = body else {
        return problem::malformed();
    };
    let Ok(PairExchange { code }) = serde_json::from_slice(&body) else {
        return problem::malformed();
    };
    let newcomer = super::devices::newcomer(&headers, client.address);
    let revocations = state.revocations.clone();
    match browser::browser_operation(state.browser_db.clone(), move |store| {
        let paired = store.exchange_for(&code, &newcomer, now_ms())?;
        // A new browser may have taken the place of the oldest one.
        revocations.send_replace(());
        Ok(paired)
    })
    .await
    {
        Ok(Some((secret, _))) => cookie(
            &secret,
            SESSION_TTL / 1000,
            state.secure_cookies || client.https,
        ),
        Ok(None) => problem::unauthenticated(),
        Err(_) => problem::internal(),
    }
}

/// `204` setting the session cookie; an empty secret with age 0 clears it.
pub(super) fn cookie(secret: &str, max_age: i64, secure: bool) -> Response {
    let mut response = StatusCode::NO_CONTENT.into_response();
    let mut value = HeaderValue::from_str(&format!(
        "{}={secret}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age}{}",
        auth::SESSION_COOKIE,
        if secure { "; Secure" } else { "" },
    ))
    .expect("a session secret is hex");
    value.set_sensitive(true);
    response.headers_mut().insert(header::SET_COOKIE, value);
    response
}

pub(super) async fn session(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
) -> Response {
    Json(match caller {
        Caller::Bearer => Session::Bearer,
        Caller::Anyone => Session::NoAuthentication {
            timezone: state.engine.owner_zone().0.to_owned(),
        },
        Caller::Cookie { expires_at } => Session::Cookie {
            expires_at: rfc3339(expires_at),
            timezone: state.engine.owner_zone().0.to_owned(),
        },
    })
    .into_response()
}

pub(super) async fn logout(
    State(state): State<HostState>,
    Extension(client): Extension<Client>,
    headers: HeaderMap,
) -> Response {
    if state.open_as.is_some() {
        return no_session();
    }
    let Some(secret) = auth::session_cookie(&headers).map(str::to_owned) else {
        return problem::unauthenticated();
    };
    let revocations = state.revocations.clone();
    match browser::browser_operation(state.browser_db.clone(), move |store| {
        store.revoke(&secret)?;
        revocations.send_replace(());
        Ok(())
    })
    .await
    {
        Ok(()) => cookie("", 0, state.secure_cookies || client.https),
        Err(_) => problem::internal(),
    }
}

/// A failed engine read, as its problem response.
pub(super) struct ReadFailure(Response);

impl ReadFailure {
    pub(super) fn into_response(self) -> Response {
        self.0
    }
}

pub(super) async fn engine_read<T: Send + 'static>(
    engine: Engine,
    read: impl FnOnce(&Engine) -> Result<T, EngineError> + Send + 'static,
) -> Result<T, Box<ReadFailure>> {
    let failure = |response| Err(Box::new(ReadFailure(response)));
    match tokio::task::spawn_blocking(move || read(&engine)).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(EngineError::Invalid(errors))) => failure(problem::problem(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid",
            errors,
        )),
        // A read never opens the store or seeds, so the other errors only report a fault here.
        Ok(Err(error)) => {
            tracing::error!(%error, "engine read failed");
            failure(problem::internal())
        }
        Err(_) => failure(problem::internal()),
    }
}

pub(super) fn json<T: Serialize>(result: Result<T, Box<ReadFailure>>) -> Response {
    match result {
        Ok(value) => Json(value).into_response(),
        Err(failure) => failure.0,
    }
}

pub(super) async fn tasks(
    State(state): State<HostState>,
    query: Result<Query<TaskQuery>, QueryRejection>,
) -> Response {
    let Ok(Query(query)) = query else {
        return problem::malformed();
    };
    json(engine_read(state.engine, move |engine| engine.tasks(&query)).await)
}

pub(super) async fn task(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
) -> Response {
    // An id that does not decode (not UTF-8) names no resource.
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    let task = match engine_read(state.engine.clone(), move |engine| engine.task(&id)).await {
        Ok(Some(task)) => task,
        Ok(None) => return problem::not_found(),
        Err(failure) => return failure.into_response(),
    };
    let hold = if task.item.kind == "task"
        && task.item.state == "todo"
        && task.item.assignee.kind == "persona"
    {
        match engine_read(state.engine.clone(), |engine| engine.auto_task_counts()).await {
            Ok(counts) => auto_hold(
                &task,
                state
                    .conversations
                    .as_ref()
                    .map(|conversations| conversations.host.as_ref()),
                &counts,
            ),
            Err(failure) => return failure.into_response(),
        }
    } else {
        None
    };
    let stoppable = stop_token(&state, &task).is_some_and(|token| !token.is_cancelled());
    task_with_stop(StatusCode::OK, &task, stoppable, hold)
}

/// What stops the work of `task`: the owner's or the board's turn, or an outside agent's run.
fn stop_token(
    state: &HostState,
    task: &assistant_api::web::TaskDetail,
) -> Option<CancellationToken> {
    state.owner_turns.token(task).or_else(|| {
        (task.item.state == "running" && task.item.agent.is_some())
            .then_some(state.conversations.as_ref())
            .flatten()
            .and_then(|chats| chats.host.agent_runs.token(&task.item.id))
    })
}

/// Why an ordinary `todo` task assigned to a persona waits, or `Some("queued")` when eligible;
/// `None` for every other task. The first reason that applies wins.
fn auto_hold(
    task: &assistant_api::web::TaskDetail,
    host: Option<&HostCore>,
    counts: &AutoTaskCounts,
) -> Option<&'static str> {
    let item = &task.item;
    if item.kind != "task" || item.state != "todo" || item.assignee.kind != "persona" {
        return None;
    }
    let persona = item.assignee.id.as_deref()?;
    if item.creator.kind == "workflow" && !item.auto_start {
        return Some("workflow_task");
    }
    if !task.required_rights.is_empty() {
        return Some("required_rights");
    }
    if item
        .after
        .iter()
        .any(|dependency| dependency.state != "done")
    {
        return Some("waiting_dependency");
    }
    let Some(host) = host else {
        return Some("not_served");
    };
    let roster = host.live.current();
    if !host.serves_in(&roster, persona) {
        return Some("not_served");
    }
    let on = roster
        .persona(persona)
        .and_then(|persona| roster.definition(persona))
        .is_some_and(|definition| definition.auto_tasks);
    if !on {
        return Some("switched_off");
    }
    let persona_counts = counts.personas.get(persona);
    if persona_counts.is_some_and(|counts| counts.paused) {
        return Some("paused");
    }
    let limits = host.auto_task_limits(&roster);
    if let Some(reason) = counts.wait_reason(persona, &limits) {
        return Some(reason.code());
    }
    Some("queued")
}

type TurnKey = (String, u64);
type TurnHandles = HashMap<TurnKey, CancellationToken>;

/// A live handle for one claimed task revision. The worker owns the corresponding lock and
/// generation; a stop request never writes task state or looks up a persona's other sessions.
#[derive(Clone, Default)]
pub(super) struct OwnerTurns(Arc<Mutex<TurnHandles>>);

impl OwnerTurns {
    fn handles(&self) -> MutexGuard<'_, TurnHandles> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn token(&self, task: &assistant_api::web::TaskDetail) -> Option<CancellationToken> {
        if task.item.state != "running" || task.item.kind != "task" {
            return None;
        }
        self.handles()
            .get(&(task.item.id.clone(), task.item.revision))
            .cloned()
    }

    pub(super) fn register(&self, task: &assistant_api::web::TaskDetail) -> OwnerTurn {
        let key = (task.item.id.clone(), task.item.revision);
        let cancel = CancellationToken::new();
        self.handles().insert(key.clone(), cancel.clone());
        OwnerTurn {
            registry: self.clone(),
            key,
            cancel,
        }
    }
}

pub(super) struct OwnerTurn {
    registry: OwnerTurns,
    key: TurnKey,
    pub(super) cancel: CancellationToken,
}

impl Drop for OwnerTurn {
    fn drop(&mut self) {
        self.registry.handles().remove(&self.key);
    }
}

fn task_with_stop(
    status: StatusCode,
    task: &assistant_api::web::TaskDetail,
    stoppable: bool,
    auto_hold: Option<&'static str>,
) -> Response {
    if !stoppable && auto_hold.is_none() {
        return with_etag(status, task);
    }
    #[derive(Serialize)]
    struct View<'a> {
        #[serde(flatten)]
        task: &'a assistant_api::web::TaskDetail,
        #[serde(skip_serializing_if = "Option::is_none")]
        stoppable: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        auto_hold: Option<&'a str>,
    }
    let etag = HeaderValue::from_str(&format!("\"{}\"", task.item.revision))
        .expect("a revision is digits");
    (
        status,
        [(header::ETAG, etag)],
        Json(View {
            task,
            stoppable: stoppable.then_some(true),
            auto_hold,
        }),
    )
        .into_response()
}

/// `POST /api/v1/tasks` body: an ordinary task the owner creates. The creator is the owner,
/// set here; any other field (a creator, a state, an id) is malformed.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnerTask {
    title: String,
    #[serde(default)]
    description: Option<String>,
    category: String,
    #[serde(default)]
    due_at: Option<String>,
    /// `owner` (the default) or `persona:<id>` of a persona this host serves.
    #[serde(default)]
    assignee: Option<String>,
    /// Task ids the new task waits for before it can start.
    #[serde(default)]
    after: Option<Vec<String>>,
}

/// `PATCH /api/v1/tasks/{id}` body: the fields to change, at least one. `due_at: null` removes
/// the due date; `state` is `todo`, `waiting`, `done` or `cancelled`.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnerTaskEdit {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(
        default,
        deserialize_with = "withnav_session_http::request::present_or_null"
    )]
    due_at: Option<Option<String>>,
    #[serde(default)]
    assignee: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(
        default,
        deserialize_with = "withnav_session_http::request::present_or_null"
    )]
    waiting_for: Option<Option<String>>,
    /// The predecessors to set; `[]` removes them all and omitting the field leaves them as is.
    #[serde(default)]
    after: Option<Vec<String>>,
}

/// The most bytes a task body may take: the longest description is 4000 characters.
const MAX_TASK_BODY: usize = 64 * 1024;

fn task_body<T: serde::de::DeserializeOwned>(
    body: Result<Bytes, BytesRejection>,
) -> Result<T, Box<Response>> {
    let body = body.map_err(|_| Box::new(problem::malformed()))?;
    if body.len() > MAX_TASK_BODY {
        return Err(Box::new(problem::malformed()));
    }
    serde_json::from_slice(&body).map_err(|_| Box::new(problem::malformed()))
}

/// The task with its `ETag`, the revision an edit names.
fn with_etag(status: StatusCode, task: &assistant_api::web::TaskDetail) -> Response {
    let etag = HeaderValue::from_str(&format!("\"{}\"", task.item.revision))
        .expect("a revision is digits");
    (status, [(header::ETAG, etag)], Json(task)).into_response()
}

fn invalid_task(errors: Vec<assistant_api::web::Diagnostic>) -> Response {
    problem::problem(StatusCode::UNPROCESSABLE_ENTITY, "invalid", errors)
}

/// `POST /api/v1/tasks`, Owner class: the owner creates an ordinary task, to do, with the owner
/// as its creator, for itself or a persona. `201` with the task and its `ETag`; `422 invalid`
/// with one diagnostic per refused field.
pub(super) async fn create_task(
    State(state): State<HostState>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let task: OwnerTask = match task_body(body) {
        Ok(task) => task,
        Err(refused) => return *refused,
    };
    let after = task.after.unwrap_or_default();
    let task = assistant_engine::NewTask {
        title: task.title,
        description: task.description.unwrap_or_default(),
        category: task.category,
        due_at: task.due_at,
        assignee: task.assignee.unwrap_or_else(|| "owner".into()),
        result_request: false,
    };
    match state
        .engine
        .create_owner_task_after(task, after, std::time::SystemTime::now())
        .await
    {
        Ok(task) => with_etag(StatusCode::CREATED, &task),
        Err(EngineError::Invalid(errors)) => invalid_task(errors),
        Err(error) => {
            tracing::error!(%error, "creating a task failed");
            problem::internal()
        }
    }
}

/// The revision `If-Match` names, or the refusal: `428` without it, `400` unreadable.
fn if_match(headers: &HeaderMap) -> Result<u64, Box<Response>> {
    let Some(expected) = headers.get(header::IF_MATCH) else {
        return Err(Box::new(problem::problem(
            StatusCode::PRECONDITION_REQUIRED,
            "precondition_required",
            vec![],
        )));
    };
    expected
        .to_str()
        .ok()
        .and_then(|tag| tag.strip_prefix('"')?.strip_suffix('"'))
        .filter(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|digits| digits.parse::<u64>().ok())
        .ok_or_else(|| Box::new(problem::malformed()))
}

/// `PATCH /api/v1/tasks/{id}`, Owner class: the owner edits an ordinary task's title,
/// description, category, due date or assignee, and may wait, cancel, reopen or finish it, at the
/// revision `If-Match` names. A workflow's structured wait accepts only a move to done, cancelled
/// or todo. `200` with the task and its new `ETag`; `412 task_changed`, `409 transition_refused`
/// (a running task, a suggestion or an incident, a workflow wait edited in any other way, or a
/// move the owner may not make), `422 invalid`, `428 precondition_required`.
pub(super) async fn edit_task(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    let expected = match if_match(&headers) {
        Ok(expected) => expected,
        Err(refused) => return *refused,
    };
    let edit: OwnerTaskEdit = match task_body(body) {
        Ok(edit) => edit,
        Err(refused) => return *refused,
    };
    let edit = assistant_engine::TaskEdit {
        title: edit.title,
        description: edit.description,
        category: edit.category,
        due_at: edit.due_at,
        assignee: edit.assignee,
        state: edit.state,
        waiting_for: edit.waiting_for.map(Option::unwrap_or_default),
        after: edit.after,
    };
    match state
        .engine
        .edit_task_as_owner(&id, expected, edit, std::time::SystemTime::now())
        .await
    {
        Ok(Edit::Edited(task)) => with_etag(StatusCode::OK, &task),
        Ok(Edit::Missing) => problem::not_found(),
        Ok(Edit::Changed) => {
            problem::problem(StatusCode::PRECONDITION_FAILED, "task_changed", vec![])
        }
        Ok(Edit::Refused(reason)) => problem::problem(
            StatusCode::CONFLICT,
            "transition_refused",
            vec![assistant_api::web::Diagnostic {
                code: "transition_refused".into(),
                path: String::new(),
                step_id: None,
                message: reason,
            }],
        ),
        Err(EngineError::Invalid(errors)) => invalid_task(errors),
        Err(error) => {
            tracing::error!(%error, "editing a task failed");
            problem::internal()
        }
    }
}

/// Which explicit owner claim a task route takes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TaskClaim {
    /// A fresh start of an ordinary `todo` task.
    Start,
    /// A confirmed relaunch of a failed task, claimed directly from failure to running.
    Relaunch,
}

/// `POST /api/v1/tasks/{id}/start`: claim one existing ordinary `todo` task, whoever created
/// it, assigned to a served, unpaused persona with no required rights, before opening a
/// conversation.
pub(super) async fn start_task(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    claim_task_route(state, id, headers, body, TaskClaim::Start).await
}

/// `POST /api/v1/tasks/{id}/relaunch`: claim one existing ordinary failed task, assigned to a
/// served, unpaused persona with no required rights and every predecessor done, directly into
/// a running owner turn before opening a conversation. The failed task is never reopened to
/// `todo`, so the automatic dispatcher cannot claim it before confirmation or after a cancel.
pub(super) async fn relaunch_task(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    claim_task_route(state, id, headers, body, TaskClaim::Relaunch).await
}

async fn claim_task_route(
    state: HostState,
    id: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
    claim: TaskClaim,
) -> Response {
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    let revision = match if_match(&headers) {
        Ok(revision) => revision,
        Err(response) => return *response,
    };
    if !matches!(body, Ok(bytes) if bytes.is_empty()) {
        return problem::malformed();
    }
    // Keep the claim and launch together even if the browser drops the response.
    match tokio::spawn(claim_task_turn(state, id, revision, claim)).await {
        Ok(response) => response,
        Err(error) => {
            tracing::error!(%error, "starting an owner task stopped");
            problem::internal()
        }
    }
}

async fn claim_task_turn(
    state: HostState,
    id: String,
    revision: u64,
    claim: TaskClaim,
) -> Response {
    use crate::delegation::{LEASE_MARGIN, TURN_TIMEOUT};
    let key = id.clone();
    let task = match engine_read(state.engine.clone(), move |engine| engine.task(&key)).await {
        Ok(Some(task)) => task,
        missing => return found(missing),
    };
    let changed = || problem::problem(StatusCode::PRECONDITION_FAILED, "task_changed", vec![]);
    let refused = || problem::problem(StatusCode::CONFLICT, "transition_refused", vec![]);
    if task.item.revision != revision {
        return changed();
    }
    if task.item.agent.is_some() {
        return problem::problem(
            StatusCode::CONFLICT,
            "agent_task",
            vec![assistant_api::web::Diagnostic {
                code: "agent_task".into(),
                path: "state".into(),
                step_id: None,
                message: assistant_engine::ASK_AGAIN.into(),
            }],
        );
    }
    let expected_state = match claim {
        TaskClaim::Start => "todo",
        TaskClaim::Relaunch => "failure",
    };
    if task.item.state != expected_state
        || task.item.kind != "task"
        || task.item.assignee.kind != "persona"
        || !task.required_rights.is_empty()
    {
        return refused();
    }
    if let Some(dependency) = task
        .item
        .after
        .iter()
        .find(|dependency| dependency.state != "done")
    {
        return problem::problem(
            StatusCode::CONFLICT,
            "waiting_dependency",
            vec![assistant_api::web::Diagnostic {
                code: "waiting_dependency".into(),
                path: "after".into(),
                step_id: None,
                message: format!(
                    "wait for predecessor {} ({})",
                    dependency.title, dependency.state
                ),
            }],
        );
    }
    let Some(host) = state.conversations.map(|chats| chats.host) else {
        return problem::problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "conversations_unavailable",
            vec![],
        );
    };
    let persona = task.item.assignee.id.as_deref().unwrap_or_default();
    let Some(target) = host
        .live
        .current()
        .persona(persona)
        .filter(|target| host.is_running(target))
        .cloned()
    else {
        return problem::problem(StatusCode::CONFLICT, "persona_unavailable", vec![]);
    };
    let engine = state.engine;
    let attempt = ulid::Ulid::generate().to_string();
    let claimed = match claim {
        TaskClaim::Start => {
            engine
                .claim_owner_task(
                    &id,
                    revision,
                    persona,
                    &attempt,
                    TURN_TIMEOUT + LEASE_MARGIN,
                )
                .await
        }
        TaskClaim::Relaunch => {
            engine
                .relaunch_owner_task(
                    &id,
                    revision,
                    persona,
                    &attempt,
                    TURN_TIMEOUT + LEASE_MARGIN,
                )
                .await
        }
    };
    let (lock, started) = match claimed {
        Ok(Some(started)) => started,
        Ok(None) => {
            return match engine_read(engine, move |engine| engine.task(&id)).await {
                Ok(Some(task)) if task.item.revision != revision => changed(),
                Ok(Some(_)) => refused(),
                missing => found(missing),
            };
        }
        Err(error) => {
            tracing::error!(%error, "claiming an owner task failed");
            return problem::internal();
        }
    };
    let handle = state.owner_turns.register(&started.task);
    let response = task_with_stop(StatusCode::ACCEPTED, &started.task, true, None);
    tokio::spawn(async move {
        crate::delegation::run_owner_task(
            host,
            target,
            engine,
            lock,
            started,
            crate::delegation::TaskStart::Owner,
            &handle.cancel,
        )
        .await;
        drop(handle);
    });
    response
}

/// Requests a stop for one live owner-started turn. The worker settles the fenced task.
pub(super) async fn stop_task(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    let revision = match if_match(&headers) {
        Ok(revision) => revision,
        Err(response) => return *response,
    };
    if !matches!(body, Ok(bytes) if bytes.is_empty()) {
        return problem::malformed();
    }
    let key = id.clone();
    let task = match engine_read(state.engine.clone(), move |engine| engine.task(&key)).await {
        Ok(Some(task)) => task,
        missing => return found(missing),
    };
    if task.item.revision != revision {
        return problem::problem(StatusCode::PRECONDITION_FAILED, "task_changed", vec![]);
    }
    let Some(token) = stop_token(&state, &task) else {
        // The worker may have settled the task and removed the handle after our snapshot.
        return match engine_read(state.engine, move |engine| engine.task(&id)).await {
            Ok(Some(current)) if current.item.revision != revision => {
                problem::problem(StatusCode::PRECONDITION_FAILED, "task_changed", vec![])
            }
            Ok(Some(_)) => problem::problem(StatusCode::CONFLICT, "transition_refused", vec![]),
            missing => found(missing),
        };
    };
    token.cancel();
    with_etag(StatusCode::ACCEPTED, &task)
}

/// `POST /api/v1/tasks/{id}/done`, Owner class: the owner marks the task done. `If-Match`
/// carries the revision the owner saw (the detail's `ETag`); the body is empty. `200` with the
/// task and its new `ETag`; `412 task_changed` when it moved since, `409 transition_refused`
/// when it is not to do, blocked, manually waiting or a workflow's structured wait,
/// `428 precondition_required` without `If-Match`.
pub(super) async fn finish_task(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    let Some(expected) = headers.get(header::IF_MATCH) else {
        return problem::problem(
            StatusCode::PRECONDITION_REQUIRED,
            "precondition_required",
            vec![],
        );
    };
    let Some(expected) = expected
        .to_str()
        .ok()
        .and_then(|tag| tag.strip_prefix('"')?.strip_suffix('"'))
        .filter(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|digits| digits.parse::<u64>().ok())
    else {
        return problem::malformed();
    };
    if let Err(refused) = super::conversations::empty_body(body) {
        return *refused;
    }
    match state.engine.finish_task_as_owner(&id, expected).await {
        Ok(Finish::Done(task)) => {
            let etag = HeaderValue::from_str(&format!("\"{}\"", task.item.revision))
                .expect("a revision is digits");
            ([(header::ETAG, etag)], Json(task)).into_response()
        }
        Ok(Finish::Missing) => problem::not_found(),
        Ok(Finish::Changed) => {
            problem::problem(StatusCode::PRECONDITION_FAILED, "task_changed", vec![])
        }
        Ok(Finish::Refused) => problem::problem(StatusCode::CONFLICT, "transition_refused", vec![]),
        Err(error) => {
            tracing::error!(%error, "finishing a task failed");
            problem::internal()
        }
    }
}

pub(super) async fn cards(
    State(state): State<HostState>,
    query: Result<Query<CardQuery>, QueryRejection>,
) -> Response {
    let Ok(Query(query)) = query else {
        return problem::malformed();
    };
    json(engine_read(state.engine, move |engine| engine.cards(&query)).await)
}

pub(super) async fn card(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
) -> Response {
    // An id that does not decode (not UTF-8) names no resource.
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    found(engine_read(state.engine, move |engine| engine.card(&id)).await)
}

/// The most bytes a card answer body may take; `{"option":"approve","binding":"<64 hex>"}` takes
/// about a hundred.
const MAX_ANSWER_BYTES: usize = 1024;
/// An approval that gives withdrawn rights back also names each, in about a hundred and fifty
/// bytes.
const MAX_RESTORING_BYTES: usize = 16 * 1024;

/// `POST /api/v1/cards/{id}/answer`, Owner class: the owner answers a card from the web. The
/// body is exactly `{"option", "binding"}`: the option chosen (`approve`) or `refuse`, and the
/// 64 hex digits of the binding the owner was shown. The surface is always the web, set here.
///
/// `200` with the card as answered (an approved change card has activated its version; a step
/// card's answer is only recorded, nothing resumes its run yet);
/// `409` with the card as it is now: `card_changed` (another binding), `card_withdrawn` (with
/// `replaced_by`), `card_not_pending` (already answered, or expired at processing),
/// `stale_base` (the target moved since the proposal; the card is withdrawn) or
/// `change_invalid` (the stored version no longer validates; withdrawn). `422 invalid` for an
/// option the card does not offer, `404` for no card, `400 malformed` for any other body.
pub(super) async fn answer_card(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    // The Owner class already refuses a bearer; kept here so consent is never built without it.
    if matches!(caller, Caller::Bearer) {
        return problem::forbidden("owner_only");
    }
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    let Ok(body) = body else {
        return problem::malformed();
    };
    if body.len() > MAX_RESTORING_BYTES {
        return problem::malformed();
    }
    // One JSON object: serde would also fill the struct from a positional array. Unknown and
    // duplicate fields are refused by the closed body type, read from the bytes so a duplicate is
    // never folded first.
    if body.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return problem::malformed();
    }
    let Ok(CardAnswer {
        option,
        binding,
        restores,
    }) = serde_json::from_slice::<CardAnswer>(&body)
    else {
        return problem::malformed();
    };
    if restores.is_empty() && body.len() > MAX_ANSWER_BYTES {
        return problem::malformed();
    }
    if binding.len() != 64
        || !binding
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return problem::malformed();
    }
    match state
        .engine
        .answer_card_restoring(&id, &binding, &option, Surface::Web, restores)
        .await
    {
        Ok(CardAnswered::Answered(card)) => Json(card).into_response(),
        Ok(CardAnswered::Changed(card)) => problem::card_conflict("card_changed", Some(*card)),
        Ok(CardAnswered::Withdrawn(card)) => problem::card_conflict("card_withdrawn", Some(*card)),
        Ok(CardAnswered::NotPending(card)) => {
            problem::card_conflict("card_not_pending", Some(*card))
        }
        Ok(CardAnswered::StaleBase(card)) => problem::card_conflict("stale_base", Some(*card)),
        Ok(CardAnswered::Invalidated(card)) => {
            problem::card_conflict("change_invalid", Some(*card))
        }
        Ok(CardAnswered::Rejected(errors)) => {
            problem::problem(StatusCode::CONFLICT, "change_rejected", errors)
        }
        Ok(CardAnswered::UnknownOption) => problem::problem(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid",
            vec![assistant_api::web::Diagnostic {
                code: "unknown_option".into(),
                path: "option".into(),
                step_id: None,
                message: "not an option of this card, nor refuse".into(),
            }],
        ),
        Ok(CardAnswered::Missing) => problem::not_found(),
        Err(error) => {
            tracing::error!(%error, "answering a card failed");
            problem::internal()
        }
    }
}

/// The most bytes a sample invoice body takes: four short fields.
const MAX_INVOICE_BYTES: usize = 1024;

/// `POST /api/v1/demo/invoices`: admit one synthetic invoice in a demo home and run the workflows
/// subscribed to `demo.invoice@1`. Outside a demo home the route does not exist (404).
pub(super) async fn submit_demo_invoice(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    if matches!(caller, Caller::Bearer) {
        return problem::forbidden("owner_only");
    }
    let Ok(body) = body else {
        return problem::malformed();
    };
    if body.len() > MAX_INVOICE_BYTES
        || body.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{')
    {
        return problem::malformed();
    }
    let Ok(request) = serde_json::from_slice::<DemoInvoiceRequest>(&body) else {
        return problem::malformed();
    };
    let invoice = DemoInvoice {
        reference: request.reference,
        supplier: request.supplier,
        amount_cents: request.amount_cents,
        issued_on: request.issued_on,
    };
    match state.engine.submit_demo_invoice(&invoice).await {
        Ok(InvoiceSubmitted::Admitted {
            admission_id,
            runs_finished,
        }) => (
            StatusCode::CREATED,
            Json(DemoInvoiceResult {
                outcome: "admitted".into(),
                admission_id,
                runs_finished,
            }),
        )
            .into_response(),
        Ok(InvoiceSubmitted::Duplicate {
            admission_id,
            runs_finished,
        }) => Json(DemoInvoiceResult {
            outcome: "duplicate".into(),
            admission_id,
            runs_finished,
        })
        .into_response(),
        Ok(InvoiceSubmitted::Conflict) => {
            problem::problem(StatusCode::CONFLICT, "event_conflict", vec![])
        }
        Ok(InvoiceSubmitted::NotDemo) => problem::not_found(),
        Err(EngineError::Invalid(errors)) => {
            problem::problem(StatusCode::UNPROCESSABLE_ENTITY, "invalid", errors)
        }
        Err(error) => {
            tracing::error!(%error, "submitting a sample invoice failed");
            problem::internal()
        }
    }
}

pub(super) async fn workflows(
    State(state): State<HostState>,
    query: Result<Query<WorkflowQuery>, QueryRejection>,
) -> Response {
    let Ok(Query(query)) = query else {
        return problem::malformed();
    };
    json(engine_read(state.engine, move |engine| engine.workflows(&query)).await)
}

pub(super) async fn workflow(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
) -> Response {
    // An id that does not decode (not UTF-8) names no resource.
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    found(engine_read(state.engine, move |engine| engine.workflow(&id)).await)
}

/// `GET /api/v1/workflows/{id}/definition` (Owner): the active version as stored.
pub(super) async fn workflow_definition(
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
) -> Response {
    // An id that does not decode (not UTF-8) names no resource.
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    found(engine_read(state.engine, move |engine| engine.run(&id)).await)
}

/// A read of one resource: its body, or `404 not_found` when it does not exist.
pub(super) fn found<T: Serialize>(result: Result<Option<T>, Box<ReadFailure>>) -> Response {
    match result {
        Ok(Some(value)) => Json(value).into_response(),
        Ok(None) => problem::not_found(),
        Err(failure) => failure.0,
    }
}
