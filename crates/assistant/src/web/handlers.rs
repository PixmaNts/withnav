//! Route handlers. Engine reads are short blocking snapshots, run off the async threads.

use assistant_api::web::{
    CardAnswer, CardQuery, DemoInvoiceRequest, DemoInvoiceResult, PairExchange, RunQuery, Session,
    TaskQuery, WorkflowQuery,
};
use assistant_engine::cards::Surface;
use assistant_engine::demo::invoices::DemoInvoice;
use assistant_engine::{CardAnswered, Edit, Engine, EngineError, Finish, InvoiceSubmitted};
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Serialize;

use super::{Caller, HostState, browser, foreign_origin, problem};
use crate::auth;
use crate::pairing::SESSION_TTL;

pub(crate) fn now_ms() -> i64 {
    let ms = time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000;
    i64::try_from(ms).unwrap_or(i64::MAX)
}

fn rfc3339(ms: i64) -> String {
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

pub(super) async fn exchange(
    State(state): State<HostState>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    if foreign_origin(&headers, &state.origins) {
        return problem::forbidden("origin");
    }
    // A body over the limit or cut short is malformed input, like bad JSON.
    let Ok(body) = body else {
        return problem::malformed();
    };
    let Ok(PairExchange { code }) = serde_json::from_slice(&body) else {
        return problem::malformed();
    };
    match browser::browser_operation(state.browser_db.clone(), move |store| {
        store.exchange(&code, now_ms())
    })
    .await
    {
        Ok(Some((secret, _))) => cookie(&secret, SESSION_TTL / 1000, state.secure_cookies),
        Ok(None) => problem::unauthenticated(),
        Err(_) => problem::internal(),
    }
}

/// `204` setting the session cookie; an empty secret with age 0 clears it.
fn cookie(secret: &str, max_age: i64, secure: bool) -> Response {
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

pub(super) async fn session(Extension(caller): Extension<Caller>) -> Response {
    Json(match caller {
        Caller::Bearer => Session::Bearer,
        Caller::Cookie { expires_at } => Session::Cookie {
            expires_at: rfc3339(expires_at),
        },
    })
    .into_response()
}

pub(super) async fn logout(State(state): State<HostState>, headers: HeaderMap) -> Response {
    let Some(secret) = auth::session_cookie(&headers).map(str::to_owned) else {
        return problem::unauthenticated();
    };
    match browser::browser_operation(state.browser_db.clone(), move |store| store.revoke(&secret))
        .await
    {
        Ok(_) => cookie("", 0, state.secure_cookies),
        Err(_) => problem::internal(),
    }
}

/// A failed engine read, as its problem response.
struct ReadFailure(Response);

async fn engine_read<T: Serialize + Send + 'static>(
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

fn json<T: Serialize>(result: Result<T, Box<ReadFailure>>) -> Response {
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
    match engine_read(state.engine, move |engine| engine.task(&id)).await {
        Ok(Some(task)) => {
            let etag = HeaderValue::from_str(&format!("\"{}\"", task.item.revision))
                .expect("a revision is digits");
            ([(header::ETAG, etag)], Json(task)).into_response()
        }
        Ok(None) => problem::not_found(),
        Err(failure) => failure.0,
    }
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
}

/// `PATCH /api/v1/tasks/{id}` body: the fields to change, at least one. `due_at: null` removes
/// the due date; `state` is `todo`, `done` or `cancelled`.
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

/// Refuses an assignee naming no conversational persona, whatever the engine was told.
fn known_assignee(assignee: Option<&str>) -> Result<(), Box<Response>> {
    match assignee.and_then(|a| a.strip_prefix("persona:")) {
        Some(id) if crate::personas::Persona::conversational(id).is_none() => {
            Err(Box::new(invalid_task(vec![
                assistant_api::web::Diagnostic {
                    code: "invalid_task".into(),
                    path: "assignee".into(),
                    step_id: None,
                    message: format!(
                        "no persona {id}; expected owner or persona:<id> of {}",
                        crate::personas::CONVERSATIONAL.map(|p| p.id()).join(", ")
                    ),
                },
            ])))
        }
        _ => Ok(()),
    }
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
    if let Err(refused) = known_assignee(task.assignee.as_deref()) {
        return *refused;
    }
    let task = assistant_engine::NewTask {
        title: task.title,
        description: task.description.unwrap_or_default(),
        category: task.category,
        due_at: task.due_at,
        assignee: task.assignee.unwrap_or_else(|| "owner".into()),
    };
    match state
        .engine
        .create_owner_task(task, std::time::SystemTime::now())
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
/// description, category, due date or assignee, and may cancel, reopen or finish it, at the
/// revision `If-Match` names. `200` with the task and its new `ETag`; `412 task_changed`,
/// `409 transition_refused` (a running or waiting task, a suggestion or an incident, or a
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
    if let Err(refused) = known_assignee(edit.assignee.as_deref()) {
        return *refused;
    }
    let edit = assistant_engine::TaskEdit {
        title: edit.title,
        description: edit.description,
        category: edit.category,
        due_at: edit.due_at,
        assignee: edit.assignee,
        state: edit.state,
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

/// `POST /api/v1/tasks/{id}/done`, Owner class: the owner marks the task done. `If-Match`
/// carries the revision the owner saw (the detail's `ETag`); the body is empty. `200` with the
/// task and its new `ETag`; `412 task_changed` when it moved since, `409 transition_refused`
/// when it is not to do or blocked (closed, running or waiting), `428 precondition_required`
/// without `If-Match`.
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
    if body.len() > MAX_ANSWER_BYTES {
        return problem::malformed();
    }
    // One JSON object: serde would also fill the struct from a positional array. Unknown and
    // duplicate fields are refused by the closed body type, read from the bytes so a duplicate is
    // never folded first.
    if body.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return problem::malformed();
    }
    let Ok(CardAnswer { option, binding }) = serde_json::from_slice::<CardAnswer>(&body) else {
        return problem::malformed();
    };
    if binding.len() != 64
        || !binding
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return problem::malformed();
    }
    match state
        .engine
        .answer_card(&id, &binding, &option, Surface::Web)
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
fn found<T: Serialize>(result: Result<Option<T>, Box<ReadFailure>>) -> Response {
    match result {
        Ok(Some(value)) => Json(value).into_response(),
        Ok(None) => problem::not_found(),
        Err(failure) => failure.0,
    }
}
