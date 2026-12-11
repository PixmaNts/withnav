//! Route handlers. Engine reads are short blocking snapshots, run off the async threads.

use assistant_api::web::{CardQuery, PairExchange, RunQuery, Session, TaskQuery, WorkflowQuery};
use assistant_engine::{Engine, EngineError, Finish};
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
