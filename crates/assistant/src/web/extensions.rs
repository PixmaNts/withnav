//! The owner's extensions: what is in service, what a card shows, a view, a button, a file he
//! drops and the data he takes away. His answer to a card goes through the engine's own route.

use std::collections::HashMap;
use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::request::{NO_OWN_LIMIT, object};
use super::{
    HostState,
    problem::{self, Refusal},
};
use crate::auth;
use crate::extensions::{Extensions, Giver, PAGE_POLICY, Pressed};

/// `422 extension_refused`, its message in the owner's words.
fn refused(message: String) -> Response {
    let status = StatusCode::UNPROCESSABLE_ENTITY;
    problem::issue(status, "extension_refused", message)
}

/// Reads or does something with the extensions, off the runtime.
async fn blocking<T: Send + 'static>(
    state: &HostState,
    work: impl FnOnce(Arc<Extensions>) -> Result<T, String> + Send + 'static,
) -> Result<T, Refusal> {
    let extensions = extensions(state)?;
    match tokio::task::spawn_blocking(move || work(extensions)).await {
        Ok(Ok(done)) => Ok(done),
        Ok(Err(why)) => Err(refused(why).into()),
        Err(_) => Err(problem::internal().into()),
    }
}

fn extensions(state: &HostState) -> Result<Arc<Extensions>, Refusal> {
    let conversations = state.conversations.as_ref();
    conversations
        .map(|conversations| conversations.extensions())
        .ok_or_else(|| problem::not_found().into())
}

fn found<T: serde::Serialize>(read: Result<Option<T>, Refusal>) -> Response {
    match read {
        Ok(Some(body)) => Json(body).into_response(),
        Ok(None) => problem::not_found(),
        Err(refusal) => refusal.into_response(),
    }
}

pub(super) async fn list(State(state): State<HostState>) -> Response {
    let items = blocking(&state, |extensions| extensions.list()).await;
    found(items.map(|items| Some(json!({"items": items}))))
}

pub(super) async fn detail(State(state): State<HostState>, Path(id): Path<String>) -> Response {
    found(blocking(&state, move |extensions| extensions.detail(&id)).await)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OfPage {
    view: String,
    version: i64,
}

/// `POST /api/v1/extensions/{id}/page`: an address that serves the extension's own page once, to
/// this browser session.
pub(super) async fn open_page(
    State(state): State<HostState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let asked = object::<OfPage>(body, NO_OWN_LIMIT)?;
    let session = auth::session_cookie(&headers).map(str::to_owned);
    let address = blocking(&state, move |extensions| {
        extensions.open_page(&id, &asked.view, asked.version, session)
    })
    .await;
    Ok(found(address.map(|token| {
        Some(json!({"address": format!("/api/v1/extension-page/{token}")}))
    })))
}

/// `GET /api/v1/extension-page/{token}`: that one load.
pub(super) async fn page(
    State(state): State<HostState>,
    Path(token): Path<String>,
    headers: HeaderMap,
) -> Result<Response, Refusal> {
    let extensions = extensions(&state)?;
    let Some(document) = extensions.take_page(&token, auth::session_cookie(&headers)) else {
        return Err(problem::not_found().into());
    };
    let headers = [
        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
        (header::CONTENT_SECURITY_POLICY, PAGE_POLICY),
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::X_DNS_PREFETCH_CONTROL, "off"),
    ];
    Ok((headers, document).into_response())
}

/// `GET /api/v1/cards/{id}/extension`: what the card of an extension shows beyond its sentence.
pub(super) async fn card(State(state): State<HostState>, Path(id): Path<String>) -> Response {
    found(blocking(&state, move |extensions| extensions.card(&id)).await)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Open {
    view: String,
    #[serde(default)]
    with: Map<String, Value>,
    /// Read again now, whatever its rhythm.
    #[serde(default)]
    again: bool,
}

pub(super) async fn view(
    State(state): State<HostState>,
    Path(id): Path<String>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let extensions = extensions(&state)?;
    let open: Open = object(body, NO_OWN_LIMIT)?;
    let done = extensions
        .view(&id, &open.view, &open.with, open.again)
        .await;
    Ok(match done {
        Ok(shown) => Json(shown).into_response(),
        Err(why) => refused(why),
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Press {
    tool: String,
    #[serde(default)]
    with: Map<String, Value>,
    /// The version of the page he pressed on.
    version: i64,
    /// The page's own name for this press: sent again after a lost reply, it is done once.
    call: String,
}

pub(super) async fn press(
    State(state): State<HostState>,
    Path(id): Path<String>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let extensions = extensions(&state)?;
    let press: Press = object(body, NO_OWN_LIMIT)?;
    if !(8..=64).contains(&press.call.len()) {
        return Err(problem::malformed().into());
    }
    let done = extensions
        .press(
            &id,
            &press.tool,
            &press.with,
            &press.call,
            press.version,
            Giver::Page,
        )
        .await;
    Ok(came(done))
}

fn came(done: Result<Pressed, String>) -> Response {
    match done {
        Ok(pressed) => Json(answered(pressed)).into_response(),
        Err(why) => refused(why),
    }
}

/// `GET /api/v1/extension-questions`: the sends that wait for his answer.
pub(super) async fn questions(State(state): State<HostState>) -> Response {
    let items = blocking(&state, |extensions| extensions.questions()).await;
    found(items.map(|items| Some(json!({"items": items}))))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    send: bool,
    /// Do not ask again for this button.
    #[serde(default)]
    never: bool,
}

/// `POST /api/v1/extension-questions/{id}`: his answer to one of them.
pub(super) async fn answer(
    State(state): State<HostState>,
    Path(id): Path<String>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let extensions = extensions(&state)?;
    let answer: Answer = object(body, NO_OWN_LIMIT)?;
    Ok(came(
        extensions.answer(&id, answer.send, answer.never).await,
    ))
}

fn answered(pressed: Pressed) -> Value {
    match pressed {
        Pressed::Said(text) => json!({"said": text}),
        Pressed::Shown(display) => json!({"display": display}),
        Pressed::Ask(ask) => json!({"ask": ask}),
        Pressed::Warned(text) => json!({"warn": text}),
        Pressed::Sent { note, answer } => {
            let mut body = answered(*answer);
            body["sent"] = note.into();
            body
        }
    }
}

/// `POST /api/v1/extensions/{id}/retry`: looks at a suspended extension again.
pub(super) async fn retry(
    State(state): State<HostState>,
    Path(id): Path<String>,
) -> Result<Response, Refusal> {
    let extensions = extensions(&state)?;
    Ok(match extensions.retry(&id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(why) => refused(why),
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Ask {
    Run,
    Pause,
    Resume,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OfMessages {
    silenced: bool,
}

/// `POST /api/v1/extensions/{id}/messages`: silences what it writes to him, or takes it again.
pub(super) async fn messages(
    State(state): State<HostState>,
    Path(id): Path<String>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let extensions = extensions(&state)?;
    let asked: OfMessages = object(body, NO_OWN_LIMIT)?;
    Ok(match extensions.silence(&id, asked.silenced).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(why) => refused(why),
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OfMeeting {
    name: String,
    action: Ask,
}

/// `POST /api/v1/extensions/{id}/meeting`: starts a rendez-vous now, pauses or resumes it. A run
/// goes on after the answer; the list says when it ends.
pub(super) async fn meeting(
    State(state): State<HostState>,
    Path(id): Path<String>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let extensions = extensions(&state)?;
    let asked: OfMeeting = object(body, NO_OWN_LIMIT)?;
    let done = match asked.action {
        Ask::Run => extensions.launch(&id, &asked.name),
        Ask::Pause => extensions.pause(&id, &asked.name, true).await,
        Ask::Resume => extensions.pause(&id, &asked.name, false).await,
    };
    Ok(match done {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(why) => refused(why),
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Back {
    version: i64,
}

fn proposed(card: Result<String, String>) -> Response {
    match card {
        Ok(card_id) => (StatusCode::CREATED, Json(json!({"card_id": card_id}))).into_response(),
        Err(why) => refused(why),
    }
}

/// `POST /api/v1/extensions/{id}/back`: a card that brings an earlier version back.
pub(super) async fn back(
    State(state): State<HostState>,
    Path(id): Path<String>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let extensions = extensions(&state)?;
    let back: Back = object(body, NO_OWN_LIMIT)?;
    Ok(proposed(extensions.propose_back(&id, back.version).await))
}

/// `POST /api/v1/extensions/{id}/removal`: a card that takes the extension away.
pub(super) async fn removal(
    State(state): State<HostState>,
    Path(id): Path<String>,
) -> Result<Response, Refusal> {
    let extensions = extensions(&state)?;
    Ok(proposed(extensions.propose_removal(&id).await))
}

/// `POST /api/v1/extension-files?name=<file name>`: keeps the file he dropped until a button
/// reads it.
pub(super) async fn file(
    State(state): State<HostState>,
    Query(query): Query<HashMap<String, String>>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let Ok(body) = body else {
        return refused("Ce fichier dépasse 10 Mo.".to_owned());
    };
    let name = query
        .get("name")
        .cloned()
        .unwrap_or_else(|| "fichier".into());
    let kept = blocking(&state, move |extensions| extensions.drop_file(&name, &body)).await;
    found(kept.map(|token| Some(json!({"token": token}))))
}

fn attachment(name: &str, kind: &'static str, body: Vec<u8>) -> Response {
    let headers = [
        (header::CONTENT_TYPE, kind.to_owned()),
        (
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{name}\""),
        ),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
        (header::CACHE_CONTROL, "no-store".to_owned()),
    ];
    (headers, body).into_response()
}

pub(super) async fn export(
    State(state): State<HostState>,
    Path(id): Path<String>,
) -> Result<Response, Refusal> {
    let extensions = extensions(&state)?;
    Ok(match extensions.export(&id).await {
        Ok(body) => attachment(&format!("{id}.sqlite"), "application/vnd.sqlite3", body),
        Err(why) => refused(why),
    })
}

pub(super) async fn export_table(
    State(state): State<HostState>,
    Path((id, table)): Path<(String, String)>,
) -> Result<Response, Refusal> {
    let extensions = extensions(&state)?;
    Ok(match extensions.export_table(&id, &table).await {
        Ok(csv) => csv_attachment(&id, &table, csv),
        Err(why) => refused(why),
    })
}

/// `GET /api/v1/extensions-aside`: the data set aside.
pub(super) async fn aside(State(state): State<HostState>) -> Response {
    let items = blocking(&state, |extensions| extensions.aside_list()).await;
    found(items.map(|items| Some(json!({"items": items}))))
}

pub(super) async fn aside_export(
    State(state): State<HostState>,
    Path(folder): Path<String>,
) -> Result<Response, Refusal> {
    let extensions = extensions(&state)?;
    Ok(match extensions.aside_export(&folder).await {
        Ok(body) => attachment(&format!("{folder}.sqlite"), "application/vnd.sqlite3", body),
        Err(why) => refused(why),
    })
}

pub(super) async fn aside_table(
    State(state): State<HostState>,
    Path((folder, table)): Path<(String, String)>,
) -> Result<Response, Refusal> {
    let extensions = extensions(&state)?;
    Ok(match extensions.aside_table(&folder, &table).await {
        Ok(csv) => csv_attachment(&folder, &table, csv),
        Err(why) => refused(why),
    })
}

/// `POST /api/v1/extensions-aside/{folder}/erase`: for good.
pub(super) async fn aside_erase(
    State(state): State<HostState>,
    Path(folder): Path<String>,
) -> Result<Response, Refusal> {
    let extensions = extensions(&state)?;
    Ok(match extensions.aside_erase(&folder).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(why) => refused(why),
    })
}

/// `POST /api/v1/extensions-aside/{folder}/restore`: a card that brings the data back.
pub(super) async fn aside_restore(
    State(state): State<HostState>,
    Path(folder): Path<String>,
) -> Result<Response, Refusal> {
    let extensions = extensions(&state)?;
    Ok(proposed(extensions.propose_restore(&folder).await))
}

/// The table's name stays out of the header as written: it is the program's own.
fn csv_attachment(of: &str, table: &str, csv: String) -> Response {
    let safe: String = table.chars().filter(char::is_ascii_alphanumeric).collect();
    attachment(
        &format!("{of}-{safe}.csv"),
        "text/csv; charset=utf-8",
        csv.into_bytes(),
    )
}

pub(super) async fn media(
    State(state): State<HostState>,
    Path(key): Path<String>,
) -> Result<Response, Refusal> {
    let extensions = extensions(&state)?;
    Ok(match extensions.picture(&key).await {
        Some((kind, body)) => {
            let headers = [
                (header::CONTENT_TYPE, kind),
                (header::CACHE_CONTROL, "private, max-age=86400".to_owned()),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
            ];
            (headers, body).into_response()
        }
        None => problem::not_found(),
    })
}
