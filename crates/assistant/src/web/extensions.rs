//! The owner's extensions: what is in service, what a card shows, a view, a button, a file he
//! drops and the data he takes away. His answer to a card goes through the engine's own route.

use std::collections::HashMap;
use std::sync::Arc;

use assistant_api::web::Diagnostic;
use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use super::{HostState, problem};
use crate::auth;
use crate::extensions::{Agree, Extensions, PAGE_POLICY, Pressed};

/// `422 extension_refused`, its message in the owner's words.
fn refused(message: String) -> Response {
    let why = Diagnostic {
        code: "extension_refused".into(),
        path: String::new(),
        step_id: None,
        message,
    };
    problem::problem(
        StatusCode::UNPROCESSABLE_ENTITY,
        "extension_refused",
        vec![why],
    )
}

/// Reads or does something with the extensions, off the runtime.
async fn blocking<T: Send + 'static>(
    state: &HostState,
    work: impl FnOnce(Arc<Extensions>) -> Result<T, String> + Send + 'static,
) -> Result<T, Box<Response>> {
    let extensions = extensions(state)?;
    match tokio::task::spawn_blocking(move || work(extensions)).await {
        Ok(Ok(done)) => Ok(done),
        Ok(Err(why)) => Err(Box::new(refused(why))),
        Err(_) => Err(Box::new(problem::internal())),
    }
}

fn extensions(state: &HostState) -> Result<Arc<Extensions>, Box<Response>> {
    let conversations = state.conversations.as_ref();
    conversations
        .map(|conversations| conversations.extensions())
        .ok_or_else(|| Box::new(problem::not_found()))
}

fn found<T: serde::Serialize>(read: Result<Option<T>, Box<Response>>) -> Response {
    match read {
        Ok(Some(body)) => Json(body).into_response(),
        Ok(None) => problem::not_found(),
        Err(response) => *response,
    }
}

fn read<T: DeserializeOwned>(body: Result<Bytes, BytesRejection>) -> Result<T, Box<Response>> {
    body.ok()
        .and_then(|body| serde_json::from_slice(&body).ok())
        .ok_or_else(|| Box::new(problem::malformed()))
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
) -> Response {
    let asked = match read::<OfPage>(body) {
        Ok(asked) => asked,
        Err(response) => return *response,
    };
    let session = auth::session_cookie(&headers).map(str::to_owned);
    let address = blocking(&state, move |extensions| {
        extensions.open_page(&id, &asked.view, asked.version, session)
    })
    .await;
    found(address.map(|token| Some(json!({"address": format!("/api/v1/extension-page/{token}")}))))
}

/// `GET /api/v1/extension-page/{token}`: that one load.
pub(super) async fn page(
    State(state): State<HostState>,
    Path(token): Path<String>,
    headers: HeaderMap,
) -> Response {
    let extensions = match extensions(&state) {
        Ok(extensions) => extensions,
        Err(response) => return *response,
    };
    let Some(document) = extensions.take_page(&token, auth::session_cookie(&headers)) else {
        return problem::not_found();
    };
    let headers = [
        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
        (header::CONTENT_SECURITY_POLICY, PAGE_POLICY),
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::X_DNS_PREFETCH_CONTROL, "off"),
    ];
    (headers, document).into_response()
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
) -> Response {
    let (extensions, open) = match (extensions(&state), read::<Open>(body)) {
        (Ok(extensions), Ok(open)) => (extensions, open),
        (Err(response), _) | (_, Err(response)) => return *response,
    };
    match extensions
        .view(&id, &open.view, &open.with, open.again)
        .await
    {
        Ok(shown) => Json(shown).into_response(),
        Err(why) => refused(why),
    }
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
    /// His answer to what this press asked him.
    #[serde(default)]
    agree: Option<Answered>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answered {
    question: String,
    send: bool,
    #[serde(default)]
    never: bool,
}

pub(super) async fn press(
    State(state): State<HostState>,
    Path(id): Path<String>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let (extensions, press) = match (extensions(&state), read::<Press>(body)) {
        (Ok(extensions), Ok(press)) => (extensions, press),
        (Err(response), _) | (_, Err(response)) => return *response,
    };
    if !(8..=64).contains(&press.call.len()) {
        return problem::malformed();
    }
    let (tool, with, call, version) = (&press.tool, &press.with, &press.call, press.version);
    let done = match press.agree {
        None => extensions.press(&id, tool, with, call, version).await,
        Some(agree) => {
            let agree = Agree {
                question: agree.question,
                send: agree.send,
                never: agree.never,
            };
            extensions
                .answer(&id, tool, with, call, version, agree)
                .await
        }
    };
    match done {
        Ok(pressed) => Json(answered(pressed)).into_response(),
        Err(why) => refused(why),
    }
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
pub(super) async fn retry(State(state): State<HostState>, Path(id): Path<String>) -> Response {
    let extensions = match extensions(&state) {
        Ok(extensions) => extensions,
        Err(response) => return *response,
    };
    match extensions.retry(&id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(why) => refused(why),
    }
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
) -> Response {
    let (extensions, asked) = match (extensions(&state), read::<OfMessages>(body)) {
        (Ok(extensions), Ok(asked)) => (extensions, asked),
        (Err(response), _) | (_, Err(response)) => return *response,
    };
    match extensions.silence(&id, asked.silenced).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(why) => refused(why),
    }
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
) -> Response {
    let (extensions, asked) = match (extensions(&state), read::<OfMeeting>(body)) {
        (Ok(extensions), Ok(asked)) => (extensions, asked),
        (Err(response), _) | (_, Err(response)) => return *response,
    };
    let done = match asked.action {
        Ask::Run => extensions.launch(&id, &asked.name),
        Ask::Pause => extensions.pause(&id, &asked.name, true).await,
        Ask::Resume => extensions.pause(&id, &asked.name, false).await,
    };
    match done {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(why) => refused(why),
    }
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
) -> Response {
    match (extensions(&state), read::<Back>(body)) {
        (Ok(extensions), Ok(back)) => proposed(extensions.propose_back(&id, back.version).await),
        (Err(response), _) | (_, Err(response)) => *response,
    }
}

/// `POST /api/v1/extensions/{id}/removal`: a card that takes the extension away.
pub(super) async fn removal(State(state): State<HostState>, Path(id): Path<String>) -> Response {
    match extensions(&state) {
        Ok(extensions) => proposed(extensions.propose_removal(&id).await),
        Err(response) => *response,
    }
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

pub(super) async fn export(State(state): State<HostState>, Path(id): Path<String>) -> Response {
    let extensions = match extensions(&state) {
        Ok(extensions) => extensions,
        Err(response) => return *response,
    };
    match extensions.export(&id).await {
        Ok(body) => attachment(&format!("{id}.sqlite"), "application/vnd.sqlite3", body),
        Err(why) => refused(why),
    }
}

pub(super) async fn export_table(
    State(state): State<HostState>,
    Path((id, table)): Path<(String, String)>,
) -> Response {
    let extensions = match extensions(&state) {
        Ok(extensions) => extensions,
        Err(response) => return *response,
    };
    match extensions.export_table(&id, &table).await {
        Ok(csv) => csv_attachment(&id, &table, csv),
        Err(why) => refused(why),
    }
}

/// `GET /api/v1/extensions-aside`: the data set aside.
pub(super) async fn aside(State(state): State<HostState>) -> Response {
    let items = blocking(&state, |extensions| extensions.aside_list()).await;
    found(items.map(|items| Some(json!({"items": items}))))
}

pub(super) async fn aside_export(
    State(state): State<HostState>,
    Path(folder): Path<String>,
) -> Response {
    let extensions = match extensions(&state) {
        Ok(extensions) => extensions,
        Err(response) => return *response,
    };
    match extensions.aside_export(&folder).await {
        Ok(body) => attachment(&format!("{folder}.sqlite"), "application/vnd.sqlite3", body),
        Err(why) => refused(why),
    }
}

pub(super) async fn aside_table(
    State(state): State<HostState>,
    Path((folder, table)): Path<(String, String)>,
) -> Response {
    let extensions = match extensions(&state) {
        Ok(extensions) => extensions,
        Err(response) => return *response,
    };
    match extensions.aside_table(&folder, &table).await {
        Ok(csv) => csv_attachment(&folder, &table, csv),
        Err(why) => refused(why),
    }
}

/// `POST /api/v1/extensions-aside/{folder}/erase`: for good.
pub(super) async fn aside_erase(
    State(state): State<HostState>,
    Path(folder): Path<String>,
) -> Response {
    let extensions = match extensions(&state) {
        Ok(extensions) => extensions,
        Err(response) => return *response,
    };
    match extensions.aside_erase(&folder).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(why) => refused(why),
    }
}

/// `POST /api/v1/extensions-aside/{folder}/restore`: a card that brings the data back.
pub(super) async fn aside_restore(
    State(state): State<HostState>,
    Path(folder): Path<String>,
) -> Response {
    match extensions(&state) {
        Ok(extensions) => proposed(extensions.propose_restore(&folder).await),
        Err(response) => *response,
    }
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

pub(super) async fn media(State(state): State<HostState>, Path(key): Path<String>) -> Response {
    let extensions = match extensions(&state) {
        Ok(extensions) => extensions,
        Err(response) => return *response,
    };
    match extensions.picture(&key).await {
        Some((kind, body)) => {
            let headers = [
                (header::CONTENT_TYPE, kind),
                (header::CACHE_CONTROL, "private, max-age=86400".to_owned()),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
            ];
            (headers, body).into_response()
        }
        None => problem::not_found(),
    }
}
