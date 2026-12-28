//! The owner's apps: what is in service, a view, a button, a file he drops and the data he
//! takes away. What changes an app is a proposal, answered with the others.

use std::collections::HashMap;
use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::FromRequestParts;
use axum::extract::rejection::BytesRejection;
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::HostState;
use super::problem::{self, Refusal};
use super::request::{Object, PathOf, QueryOf, found, off_runtime};
use crate::apps::{Apps, Giver, Kept, PAGE_POLICY, Pressed};
use crate::auth;

/// `422 app_refused`, its message in the owner's words.
pub(super) fn refused(message: String) -> Refusal {
    let status = StatusCode::UNPROCESSABLE_ENTITY;
    problem::issue(status, "app_refused", message).into()
}

/// Reads or does something with the apps, off the runtime.
async fn blocking<T: Send + 'static>(
    apps: Arc<Apps>,
    work: impl FnOnce(Arc<Apps>) -> Result<T, String> + Send + 'static,
) -> Result<T, Refusal> {
    off_runtime(move || work(apps)).await?.map_err(refused)
}

pub(super) fn apps(state: &HostState) -> Result<Arc<Apps>, Refusal> {
    let conversations = state.conversations.as_ref();
    conversations
        .map(|conversations| conversations.apps())
        .ok_or_else(|| problem::not_found().into())
}

impl FromRequestParts<HostState> for Arc<Apps> {
    type Rejection = Refusal;

    async fn from_request_parts(_: &mut Parts, state: &HostState) -> Result<Self, Refusal> {
        apps(state)
    }
}

pub(super) async fn list(apps: Arc<Apps>) -> Result<impl IntoResponse, Refusal> {
    let items = blocking(apps, |apps| apps.list()).await?;
    Ok(Json(json!({"items": items})))
}

pub(super) async fn detail(
    apps: Arc<Apps>,
    PathOf(id): PathOf,
) -> Result<impl IntoResponse, Refusal> {
    found(blocking(apps, move |apps| apps.detail(&id)).await?)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OfPage {
    view: String,
    version: i64,
}

/// An address that serves the app's own page once, to this browser session.
pub(super) async fn open_page(
    apps: Arc<Apps>,
    PathOf(id): PathOf,
    headers: HeaderMap,
    Object(asked): Object<OfPage>,
) -> Result<impl IntoResponse, Refusal> {
    let session = auth::session_cookie(&headers).map(str::to_owned);
    let token = blocking(apps, move |apps| {
        apps.open_page(&id, &asked.view, asked.version, session)
    });
    let address = format!("/api/v1/app-page/{}", token.await?);
    Ok(Json(json!({"address": address})))
}

/// That one load.
pub(super) async fn page(
    apps: Arc<Apps>,
    PathOf(token): PathOf,
    headers: HeaderMap,
) -> Result<impl IntoResponse, Refusal> {
    let document = apps.take_page(&token, auth::session_cookie(&headers));
    let document = document.ok_or_else(problem::not_found)?;
    let headers = [
        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
        (header::CONTENT_SECURITY_POLICY, PAGE_POLICY),
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::X_DNS_PREFETCH_CONTROL, "off"),
    ];
    Ok((headers, document))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Open {
    view: String,
    #[serde(default)]
    with: Map<String, Value>,
    /// Read again now, whatever its rhythm.
    #[serde(default)]
    again: bool,
}

pub(super) async fn view(
    apps: Arc<Apps>,
    PathOf(id): PathOf,
    Object(open): Object<Open>,
) -> Result<impl IntoResponse, Refusal> {
    let shown = apps.view(&id, &open.view, &open.with, open.again).await;
    Ok(Json(shown.map_err(refused)?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Press {
    tool: String,
    #[serde(default)]
    with: Map<String, Value>,
    /// The version of the page he pressed on.
    version: i64,
    /// The page's own name for this press: sent again after a lost reply, it is done once.
    call: String,
}

pub(super) async fn press(
    apps: Arc<Apps>,
    PathOf(id): PathOf,
    Object(press): Object<Press>,
) -> Result<Response, Refusal> {
    if !(8..=64).contains(&press.call.len()) {
        return Err(problem::malformed().into());
    }
    let done = apps.press(
        &id,
        &press.tool,
        &press.with,
        &press.call,
        press.version,
        Giver::Page,
    );
    came(done.await)
}

pub(super) fn came(done: Result<Pressed, String>) -> Result<Response, Refusal> {
    Ok(Json(answered(done.map_err(refused)?)).into_response())
}

fn answered(pressed: Pressed) -> Value {
    match pressed {
        Pressed::Said(text) => json!({"said": text}),
        Pressed::Shown(display) => json!({"display": display}),
        Pressed::Ask(ask) => json!({"question": super::questions::app(*ask, None)}),
        Pressed::Warned(text) => json!({"warn": text}),
        Pressed::Sent { note, answer } => {
            let mut body = answered(*answer);
            body["sent"] = note.into();
            body
        }
    }
}

/// Looks at a suspended app again.
pub(super) async fn retry(apps: Arc<Apps>, PathOf(id): PathOf) -> Result<StatusCode, Refusal> {
    apps.retry(&id).await.map_err(refused)?;
    Ok(StatusCode::NO_CONTENT)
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
pub(super) struct OfMessages {
    silenced: bool,
}

/// Silences what it writes to him, or takes it again.
pub(super) async fn messages(
    apps: Arc<Apps>,
    PathOf(id): PathOf,
    Object(asked): Object<OfMessages>,
) -> Result<StatusCode, Refusal> {
    apps.silence(&id, asked.silenced).await.map_err(refused)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OfTrigger {
    name: String,
    action: Ask,
}

/// Starts a trigger now, pauses or resumes it. A run goes on after the answer; the list says when
/// it ends.
pub(super) async fn trigger(
    apps: Arc<Apps>,
    PathOf(id): PathOf,
    Object(asked): Object<OfTrigger>,
) -> Result<StatusCode, Refusal> {
    let done = match asked.action {
        Ask::Run => apps.launch(&id, &asked.name),
        Ask::Pause => apps.pause(&id, &asked.name, true).await,
        Ask::Resume => apps.pause(&id, &asked.name, false).await,
    };
    done.map_err(refused)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Back {
    version: i64,
}

fn proposed(proposal: Result<String, String>) -> Result<impl IntoResponse, Refusal> {
    let id = proposal.map_err(refused)?;
    Ok((StatusCode::CREATED, Json(json!({"proposal": id}))))
}

/// Proposes to bring an earlier version back.
pub(super) async fn back(
    apps: Arc<Apps>,
    PathOf(id): PathOf,
    Object(back): Object<Back>,
) -> Result<impl IntoResponse, Refusal> {
    proposed(apps.propose_back(&id, back.version).await)
}

/// Proposes to take the app away.
pub(super) async fn removal(
    apps: Arc<Apps>,
    PathOf(id): PathOf,
) -> Result<impl IntoResponse, Refusal> {
    proposed(apps.propose_removal(&id).await)
}

/// `?name=<file name>`: keeps the file he dropped until a button reads it.
pub(super) async fn file(
    apps: Arc<Apps>,
    QueryOf(mut query): QueryOf<HashMap<String, String>>,
    body: Result<Bytes, BytesRejection>,
) -> Result<impl IntoResponse, Refusal> {
    let Ok(body) = body else {
        return Err(refused("Ce fichier dépasse 10 Mo.".to_owned()));
    };
    let name = query.remove("name").unwrap_or_else(|| "fichier".into());
    let token = blocking(apps, move |apps| apps.drop_file(&name, &body)).await?;
    Ok(Json(json!({"token": token})))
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

fn database(of: &str, body: Vec<u8>) -> Response {
    attachment(&format!("{of}.sqlite"), "application/vnd.sqlite3", body)
}

/// The table's name stays out of the header as written: it is the program's own.
fn csv(of: &str, table: &str, csv: String) -> Response {
    let safe: String = table.chars().filter(char::is_ascii_alphanumeric).collect();
    attachment(
        &format!("{of}-{safe}.csv"),
        "text/csv; charset=utf-8",
        csv.into_bytes(),
    )
}

pub(super) async fn export(apps: Arc<Apps>, PathOf(id): PathOf) -> Result<Response, Refusal> {
    let body = apps.export(Kept::App(&id)).await.map_err(refused)?;
    Ok(database(&id, body))
}

pub(super) async fn export_table(
    apps: Arc<Apps>,
    PathOf((id, table)): PathOf<(String, String)>,
) -> Result<Response, Refusal> {
    let rows = apps
        .export_table(Kept::App(&id), &table)
        .await
        .map_err(refused)?;
    Ok(csv(&id, &table, rows))
}

/// The data set aside.
pub(super) async fn aside(apps: Arc<Apps>) -> Result<impl IntoResponse, Refusal> {
    let items = blocking(apps, |apps| apps.aside_list()).await?;
    Ok(Json(json!({"items": items})))
}

pub(super) async fn aside_export(
    apps: Arc<Apps>,
    PathOf(folder): PathOf,
) -> Result<Response, Refusal> {
    let body = apps.export(Kept::Aside(&folder)).await.map_err(refused)?;
    Ok(database(&folder, body))
}

pub(super) async fn aside_table(
    apps: Arc<Apps>,
    PathOf((folder, table)): PathOf<(String, String)>,
) -> Result<Response, Refusal> {
    let rows = apps
        .export_table(Kept::Aside(&folder), &table)
        .await
        .map_err(refused)?;
    Ok(csv(&folder, &table, rows))
}

/// For good.
pub(super) async fn aside_erase(
    apps: Arc<Apps>,
    PathOf(folder): PathOf,
) -> Result<StatusCode, Refusal> {
    apps.aside_erase(&folder).await.map_err(refused)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Proposes to install the app again with this data.
pub(super) async fn aside_restore(
    apps: Arc<Apps>,
    PathOf(folder): PathOf,
) -> Result<impl IntoResponse, Refusal> {
    proposed(apps.propose_restore(&folder).await)
}

pub(super) async fn media(
    apps: Arc<Apps>,
    PathOf(key): PathOf,
) -> Result<impl IntoResponse, Refusal> {
    let (kind, body) = apps.picture(&key).await.ok_or_else(problem::not_found)?;
    let headers = [
        (header::CONTENT_TYPE, kind),
        (header::CACHE_CONTROL, "private, max-age=86400".to_owned()),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
    ];
    Ok((headers, body))
}
