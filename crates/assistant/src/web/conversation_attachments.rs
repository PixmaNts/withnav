//! What the owner attaches to a conversation.
//!
//! - An image goes to the conversation's attachment store, `nav`'s: its limits and its reading of
//!   the type from the bytes; the message then names it by id and the model sees it.
//! - Any other file goes to the persona's own folder ([`crate::persona_files`]) and the message
//!   names its path; the host does not look inside.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, QueryRejection};
use axum::extract::{FromRequest, Query, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tokio::sync::OwnedSemaphorePermit;
use ulid::Ulid;
use withnav_harness::error::ServerError;
use withnav_harness::session::attachments::{AttachmentError, inspect, svg};

use super::conversations::{
    Conversations, Params, chat, conversations, empty_body, owner_only, params,
};
use super::{
    Caller, HostState,
    problem::{self, Refusal},
};
use crate::persona_files;

fn refused(status: StatusCode, code: &str, message: String) -> Response {
    problem::problem(
        status,
        code,
        vec![assistant_api::web::Diagnostic {
            code: code.to_owned(),
            path: String::new(),
            step_id: None,
            message,
        }],
    )
}

/// An image's refusal; one of another conversation is as unknown as one that never existed.
pub(super) fn image_problem(error: AttachmentError) -> Response {
    let (status, code) = match &error {
        AttachmentError::Unknown(_) | AttachmentError::UnknownSession => {
            return problem::not_found();
        }
        AttachmentError::Unsupported(_) => {
            (StatusCode::UNSUPPORTED_MEDIA_TYPE, "unsupported_image")
        }
        AttachmentError::TooLarge { .. } => (StatusCode::PAYLOAD_TOO_LARGE, "image_too_large"),
        AttachmentError::Invalid(_) | AttachmentError::TooWide { .. } => {
            (StatusCode::BAD_REQUEST, "invalid_image")
        }
        AttachmentError::Quota(_) => (StatusCode::CONFLICT, "attachment_quota"),
        AttachmentError::Db(error) => {
            tracing::error!(%error, "conversation attachment store failed");
            return problem::internal();
        }
    };
    refused(status, code, error.to_string())
}

/// How long one upload may take to arrive: 20 MB over a slow phone connection. A stalled one
/// would otherwise keep its place for ever.
const ARRIVAL: Duration = Duration::from_secs(300);

/// An upload received whole, and its place among those the host holds in memory at once, kept
/// until the bytes are stored.
struct Received {
    bytes: Bytes,
    place: OwnedSemaphorePermit,
}

/// Waits for a place, then reads the body, up to the route's limit. A refused body is read to its
/// end without being kept: a browser cut off while it sends reports a lost connection instead of
/// the refusal.
async fn receive(
    served: &Conversations,
    request: Request,
    too_large: &str,
) -> Result<Received, Refusal> {
    let refused = |status, code| Err(problem::problem(status, code, vec![]).into());
    let Some(place) = served.place(&served.uploads).await else {
        discard(request).await;
        return refused(StatusCode::SERVICE_UNAVAILABLE, "uploads_busy");
    };
    match tokio::time::timeout(ARRIVAL, Bytes::from_request(request, &())).await {
        Ok(Ok(bytes)) => Ok(Received { bytes, place }),
        Ok(Err(rejection)) if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            refused(StatusCode::PAYLOAD_TOO_LARGE, too_large)
        }
        Ok(Err(_)) => Err(problem::malformed().into()),
        Err(_) => refused(StatusCode::REQUEST_TIMEOUT, "upload_too_slow"),
    }
}

/// Reads at most what an upload may hold, for a moment, and keeps none of it.
async fn discard(request: Request) {
    let mut body = request.into_body().into_data_stream();
    let mut left = persona_files::MAX_FILE_BYTES;
    let reading = async {
        while let Some(Ok(frame)) = body.next().await {
            let Some(rest) = left.checked_sub(frame.len()) else {
                break;
            };
            left = rest;
        }
    };
    let _ = tokio::time::timeout(Duration::from_secs(10), reading).await;
}

/// `507 disk_full` when `size` more bytes would leave the disk of `folder` less free space than
/// the host keeps, or when that space cannot be read.
fn check_space(served: &Conversations, folder: &Path, size: usize) -> Result<(), Refusal> {
    let needed = served.limits.keep_free.saturating_add(size as u64);
    match assistant_engine::available_bytes(folder) {
        Ok(available) if available >= needed => return Ok(()),
        Ok(_) => {}
        Err(error) => tracing::error!(%error, "the free space of a folder is unknown"),
    }
    Err(problem::problem(StatusCode::INSUFFICIENT_STORAGE, "disk_full", vec![]).into())
}

/// The folders outside the assistant's own in which the owner agreed to store attached files,
/// each for one persona's conversation: agreeing to one folder says nothing of the next one the
/// persona is pointed at. Kept in memory: a restarted host asks again.
#[derive(Debug, Default)]
pub(super) struct ConfirmedFolders(HashSet<(String, Ulid, PathBuf)>);

impl ConfirmedFolders {
    fn confirm(&mut self, persona: &str, conversation: Ulid, folder: &Path) {
        self.0
            .insert((persona.to_owned(), conversation, folder.to_owned()));
    }

    fn holds(&self, persona: &str, conversation: Ulid, folder: &Path) -> bool {
        let asked = (persona.to_owned(), conversation, folder.to_owned());
        self.0.contains(&asked)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ImageUpload {
    #[serde(default)]
    name: Option<String>,
}

/// `POST .../conversations/{id}/attachments?name=`: stores one PNG, JPEG, GIF or WebP image,
/// sent as the raw body, for a message of this conversation; the stored reference. An SVG,
/// which `nav` converts, is refused: it is a document, and can be attached as a file.
pub(super) async fn upload_image(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw: Params<(String, String)>,
    query: Result<Query<ImageUpload>, QueryRejection>,
    request: Request,
) -> Result<Response, Refusal> {
    owner_only(caller)?;
    let (persona, raw) = params(raw)?;
    let served = conversations(&state)?;
    let chat = chat(&state, &persona)?;
    let Ok(Query(ImageUpload { name })) = query else {
        return Err(problem::malformed().into());
    };
    let id = chat.reachable(raw).await?;
    chat.service.ensure_not_archived(id).await?;
    let Some(store) = chat.service.attachments() else {
        return Err(ServerError::AttachmentStore.into());
    };
    let Received { bytes, place } = receive(served, request, "image_too_large").await?;
    // Images are kept in the persona's conversation database.
    check_space(served, &served.host.dirs.data_dir, bytes.len())?;
    let stored = tokio::task::spawn_blocking(move || {
        let _place = place;
        if svg::looks_like_svg(&bytes) {
            // Refused unless it is one of the four image types that merely mentions `<svg`.
            inspect(&bytes)?;
        }
        store.insert(&id.to_string(), name.as_deref(), &bytes)
    })
    .await;
    Ok(match stored {
        Ok(Ok(image)) => Json(image).into_response(),
        Ok(Err(error)) => image_problem(error),
        Err(error) => image_problem(AttachmentError::Db(error.to_string())),
    })
}

/// `GET .../conversations/{id}/attachments/{attachment}`: the image's bytes, under the type read
/// from them at upload and headers that keep a browser from treating them as anything else.
pub(super) async fn read_image(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw: Params<(String, String, String)>,
) -> Result<Response, Refusal> {
    owner_only(caller)?;
    let (persona, raw, attachment) = params(raw)?;
    let chat = chat(&state, &persona)?;
    let id = chat.reachable(raw).await?;
    let Some(store) = chat.service.attachments() else {
        return Err(ServerError::AttachmentStore.into());
    };
    let loaded =
        tokio::task::spawn_blocking(move || store.load(&id.to_string(), &attachment)).await;
    Ok(match loaded {
        Ok(Ok((image, bytes))) => (
            [
                ("content-type", image.media_type.as_str()),
                ("x-content-type-options", "nosniff"),
                ("content-security-policy", "default-src 'none'; sandbox"),
                ("cross-origin-resource-policy", "same-origin"),
            ],
            bytes,
        )
            .into_response(),
        Ok(Err(error)) => image_problem(error),
        Err(error) => image_problem(AttachmentError::Db(error.to_string())),
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FileUpload {
    name: String,
    /// The owner agreed, on the page, to write in a folder that is not the assistant's.
    #[serde(default)]
    outside_confirmed: bool,
}

#[derive(Serialize)]
struct AttachedFile {
    /// Relative to the persona's root, where its file tools start.
    path: String,
    size: usize,
}

/// `POST .../conversations/{id}/files?name=[&outside_confirmed=true]`: stores one file, sent as
/// the raw body, in the persona's folder; `201` with its path, for the owner's message to name.
/// Nothing enters the conversation here.
///
/// `409 files_not_readable` for a persona without the `read` grant, which could never open it.
/// `409 outside_folder` while the owner has not confirmed, for this conversation, a folder outside
/// the assistant's own; the diagnostic's message is that folder. `503 uploads_busy` when the host
/// already receives as many uploads as it allows, `507 disk_full` when the disk is nearly full.
pub(super) async fn attach_file(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw: Params<(String, String)>,
    query: Result<Query<FileUpload>, QueryRejection>,
    request: Request,
) -> Result<Response, Refusal> {
    owner_only(caller)?;
    let (persona, raw) = params(raw)?;
    let served = conversations(&state)?;
    let chat = chat(&state, &persona)?;
    let Ok(Query(query)) = query else {
        return Err(problem::malformed().into());
    };
    let id = chat.reachable(raw).await?;
    chat.service.ensure_not_archived(id).await?;
    if !served.host.reads_files(&chat.persona) {
        return Err(refused(
            StatusCode::CONFLICT,
            "files_not_readable",
            format!("{} is not granted read", chat.persona.id()),
        )
        .into());
    }
    let Some(folder) = served.host.own_folder(&chat.persona) else {
        return Err(problem::not_found().into());
    };
    let Received { bytes, place } = receive(served, request, "file_too_large").await?;
    if bytes.is_empty() {
        return Err(problem::problem(StatusCode::BAD_REQUEST, "empty_file", vec![]).into());
    }
    if folder.outside {
        let mut confirmed = served
            .outside_confirmed
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if query.outside_confirmed {
            confirmed.confirm(chat.persona.id(), id, &folder.path);
        }
        if !confirmed.holds(chat.persona.id(), id, &folder.path) {
            return Err(refused(
                StatusCode::CONFLICT,
                "outside_folder",
                folder.path.display().to_string(),
            )
            .into());
        }
    }
    check_space(served, &folder.path, bytes.len())?;
    let size = bytes.len();
    let day = time::OffsetDateTime::now_utc().date();
    let (host, persona) = (std::sync::Arc::clone(&served.host), chat.persona.clone());
    let stored = tokio::task::spawn_blocking(move || {
        let _place = place;
        let stored = persona_files::store(&folder.path, day, &query.name, &bytes)?;
        // An extension reads only what is known to come from the owner. Without this the file still
        // serves the conversation, and an extension asks him for it again.
        if persona == crate::personas::Persona::Coordinator
            && let Err(error) =
                crate::extensions::received(&host.dirs, &folder.path, &stored.path, &bytes)
        {
            tracing::warn!(%error, "an attached file was not recorded for the extensions");
        }
        Ok(stored)
    })
    .await;
    Ok(match stored {
        Ok(Ok(stored)) => {
            let path = stored.path.clone();
            let mut attached = served.attached.lock().await;
            attached.insert((id, path.clone()), stored);
            (StatusCode::CREATED, Json(AttachedFile { path, size })).into_response()
        }
        Ok(Err(error)) => folder_problem(&chat.persona, &error),
        Err(error) => {
            tracing::error!(%error, "storing an attached file stopped");
            problem::internal()
        }
    })
}

/// Why a file could not be written or removed. A link or a file where a folder should be, or a
/// folder that is gone or closed to us, is the owner's to repair: no link is ever followed.
fn folder_problem(persona: &crate::personas::Persona, error: &std::io::Error) -> Response {
    use std::io::ErrorKind;
    if matches!(
        error.kind(),
        ErrorKind::NotADirectory | ErrorKind::NotFound | ErrorKind::PermissionDenied
    ) {
        return refused(
            StatusCode::CONFLICT,
            "folder_unavailable",
            error.to_string(),
        );
    }
    tracing::error!(%error, persona = persona.id(), "an attached file was not written or removed");
    problem::internal()
}

/// `GET /api/v1/personas/{persona}/files`: what the owner's attached files take in the persona's
/// folder, for the page to show where one is attached. Names no file.
pub(super) async fn used(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw: Params<String>,
) -> Result<Response, Refusal> {
    #[derive(Serialize)]
    struct Shown {
        folder: &'static str,
        #[serde(flatten)]
        used: persona_files::Used,
    }
    owner_only(caller)?;
    let persona = params(raw)?;
    let served = conversations(&state)?;
    let chat = chat(&state, &persona)?;
    let Some(folder) = served.host.own_folder(&chat.persona) else {
        return Err(problem::not_found().into());
    };
    let measured = tokio::task::spawn_blocking(move || persona_files::used(&folder.path)).await;
    Ok(match measured {
        Ok(used) => Json(Shown {
            folder: persona_files::FOLDER,
            used,
        })
        .into_response(),
        Err(error) => {
            tracing::error!(%error, "measuring the attached files stopped");
            problem::internal()
        }
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FilePath {
    path: String,
}

/// `DELETE .../conversations/{id}/files?path=`: removes from the persona's folder one file this
/// conversation stored and no message names yet; `204`. `path` is only looked up among the paths
/// `POST` answered since the host started, never opened as given: any other, and every one after a
/// restart, is `404 not_found`. `409 file_in_message` when a message of any of the persona's
/// conversations names it, `409 file_changed` when the persona or anyone else wrote to it or put
/// another file there.
pub(super) async fn remove_file(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw: Params<(String, String)>,
    query: Result<Query<FilePath>, QueryRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    owner_only(caller)?;
    let (persona, raw) = params(raw)?;
    let served = conversations(&state)?;
    let chat = chat(&state, &persona)?;
    empty_body(body)?;
    let Ok(Query(FilePath { path })) = query else {
        return Err(problem::malformed().into());
    };
    let id = chat.reachable(raw).await?;
    let key = (id, path);
    let mut attached = served.attached.lock().await;
    let (Some(stored), Some(folder)) = (
        attached.get(&key).cloned(),
        served.host.own_folder(&chat.persona),
    ) else {
        return Err(problem::not_found().into());
    };
    match chat.service.history().message_holds(&key.1).await {
        Ok(false) => {}
        Ok(true) => {
            return Err(problem::problem(StatusCode::CONFLICT, "file_in_message", vec![]).into());
        }
        Err(error) => return Err(ServerError::History(error).into()),
    }
    let removed =
        tokio::task::spawn_blocking(move || persona_files::remove(&folder.path, &stored)).await;
    Ok(match removed {
        Ok(Ok(true)) => {
            attached.remove(&key);
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(Ok(false)) => problem::problem(StatusCode::CONFLICT, "file_changed", vec![]),
        Ok(Err(error)) => folder_problem(&chat.persona, &error),
        Err(error) => {
            tracing::error!(%error, "removing an attached file stopped");
            problem::internal()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_confirmed_folder_is_that_persona_conversation_and_folder_alone() {
        let mut confirmed = ConfirmedFolders::default();
        let (id, other) = (Ulid::generate(), Ulid::generate());
        let folder = Path::new("/home/o/Documents");
        confirmed.confirm("ops", id, folder);
        assert!(confirmed.holds("ops", id, folder));
        assert!(!confirmed.holds("ops", id, Path::new("/home/o/Photos")));
        assert!(!confirmed.holds("budget", id, folder));
        assert!(!confirmed.holds("ops", other, folder));
    }
}
