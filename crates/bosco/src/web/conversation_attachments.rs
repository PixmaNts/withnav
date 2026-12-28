//! What the owner attaches to a conversation.
//!
//! - An image goes to the conversation's attachment store, `nav`'s: its limits and its reading of
//!   the type from the bytes; the message then names it by id and the model sees it.
//! - Any other file goes to the persona's own folder ([`crate::persona_files`]) and the message
//!   names its path; the host does not look inside.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{FromRequest, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tokio::sync::OwnedSemaphorePermit;
use ulid::Ulid;
use withnav_harness::error::ServerError;
use withnav_harness::session::attachments::{AttachmentError, inspect, svg};

use super::HostState;
use super::conversations::{Chat, Conversation, Conversations, conversations};
use super::problem::{self, Refusal};
use super::request::{ByOwner, Empty, PathOf, QueryOf, off_runtime};
use crate::persona_files;
use crate::persona_host::{HostCore, OwnFolder};
use crate::personas::Persona;

/// An image's refusal; one of another conversation is as unknown as one that never existed.
impl From<AttachmentError> for Refusal {
    fn from(error: AttachmentError) -> Self {
        let (status, code) = match &error {
            AttachmentError::Unknown(_) | AttachmentError::UnknownSession => {
                return problem::not_found().into();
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
                return problem::failed("conversation attachment store failed")(error);
            }
        };
        problem::issue(status, code, error.to_string()).into()
    }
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

/// The folders outside Bosco's own in which the owner agreed to store attached files,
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

/// Stores one PNG, JPEG, GIF or WebP image, sent as the raw body, for a message of this
/// conversation; answers the stored reference. An SVG, which `nav` converts, is refused: it is a
/// document, and can be attached as a file.
pub(super) async fn upload_image(
    _: ByOwner,
    State(state): State<HostState>,
    Conversation { chat, id }: Conversation,
    QueryOf(ImageUpload { name }): QueryOf<ImageUpload>,
    request: Request,
) -> Result<impl IntoResponse, Refusal> {
    chat.service.ensure_not_archived(id).await?;
    let store = chat.attachments()?;
    let served = conversations(&state)?;
    let Received { bytes, place } = receive(served, request, "image_too_large").await?;
    // Images are kept in the persona's conversation database.
    let stored = off_runtime(move || {
        let _place = place;
        if svg::looks_like_svg(&bytes) {
            // Refused unless it is one of the four image types that merely mentions `<svg`.
            inspect(&bytes)?;
        }
        store.insert(&id.to_string(), name.as_deref(), &bytes)
    });
    Ok(Json(stored.await??))
}

/// The image's bytes, under the type read from them at upload and headers that keep a browser
/// from treating them as anything else.
pub(super) async fn read_image(
    _: ByOwner,
    Conversation { chat, id }: Conversation,
    PathOf(Named { attachment }): PathOf<Named>,
) -> Result<Response, Refusal> {
    let store = chat.attachments()?;
    let loaded = off_runtime(move || store.load(&id.to_string(), &attachment));
    let (image, bytes) = loaded.await??;
    let headers = [
        ("content-type", image.media_type.as_str()),
        ("x-content-type-options", "nosniff"),
        ("content-security-policy", "default-src 'none'; sandbox"),
        ("cross-origin-resource-policy", "same-origin"),
    ];
    Ok((headers, bytes).into_response())
}

#[derive(Deserialize)]
pub(super) struct Named {
    attachment: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FileUpload {
    name: String,
    /// The owner agreed, on the page, to write in a folder that is not Bosco's.
    #[serde(default)]
    outside_confirmed: bool,
}

#[derive(Serialize)]
struct AttachedFile {
    /// Relative to the persona's root, where its file tools start.
    path: String,
    size: usize,
}

/// The folder a file of `chat`'s persona goes to, when it could ever read it there.
fn readable_folder(host: &HostCore, persona: &Persona) -> Result<OwnFolder, Refusal> {
    if !host.reads_files(persona) {
        let why = format!("{} is not granted read", persona.id());
        return Err(problem::issue(StatusCode::CONFLICT, "files_not_readable", why).into());
    }
    let folder = host.own_folder(persona);
    folder.ok_or_else(|| problem::not_found().into())
}

/// `409 outside_folder` while the owner has not confirmed, for this conversation, a folder outside
/// Bosco's own; the diagnostic's message is that folder.
fn confirmed_folder(
    served: &Conversations,
    persona: &Persona,
    id: Ulid,
    folder: &OwnFolder,
    confirms: bool,
) -> Result<(), Refusal> {
    if !folder.outside {
        return Ok(());
    }
    let mut confirmed = served
        .outside_confirmed
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if confirms {
        confirmed.confirm(persona.id(), id, &folder.path);
    }
    if !confirmed.holds(persona.id(), id, &folder.path) {
        let folder = folder.path.display().to_string();
        return Err(problem::issue(StatusCode::CONFLICT, "outside_folder", folder).into());
    }
    Ok(())
}

/// Stores one file, sent as the raw body, in the persona's folder; `201` with its path, for the
/// owner's message to name. Nothing enters the conversation here.
///
/// `409 files_not_readable` for a persona without the `read` grant, which could never open it.
/// `503 uploads_busy` when the host already receives as many uploads as it allows.
pub(super) async fn attach_file(
    _: ByOwner,
    State(state): State<HostState>,
    Conversation { chat, id }: Conversation,
    QueryOf(query): QueryOf<FileUpload>,
    request: Request,
) -> Result<Response, Refusal> {
    chat.service.ensure_not_archived(id).await?;
    let served = conversations(&state)?;
    let folder = readable_folder(&served.host, &chat.persona)?;
    let Received { bytes, place } = receive(served, request, "file_too_large").await?;
    if bytes.is_empty() {
        return Err(problem::problem(StatusCode::BAD_REQUEST, "empty_file", vec![]).into());
    }
    confirmed_folder(served, &chat.persona, id, &folder, query.outside_confirmed)?;
    let size = bytes.len();
    let day = time::OffsetDateTime::now_utc().date();
    let (host, persona) = (Arc::clone(&served.host), chat.persona.clone());
    let stored = off_runtime(move || {
        let _place = place;
        let stored = persona_files::store(&folder.path, day, &query.name, &bytes)?;
        // An app reads only what is known to come from the owner. Without this the file still
        // serves the conversation, and an app asks him for it again.
        if persona == Persona::Bosco
            && let Err(error) =
                crate::apps::received(&host.dirs, &folder.path, &stored.path, &bytes)
        {
            tracing::warn!(%error, "an attached file was not recorded for the apps");
        }
        Ok(stored)
    });
    let stored = stored.await?;
    let stored = stored.map_err(|error| folder_problem(&chat.persona, &error))?;
    let path = stored.path.clone();
    let mut attached = served.attached.lock().await;
    attached.insert((id, path.clone()), stored);
    Ok((StatusCode::CREATED, Json(AttachedFile { path, size })).into_response())
}

/// Why a file could not be written or removed. A link or a file where a folder should be, or a
/// folder that is gone or closed to us, is the owner's to repair: no link is ever followed.
fn folder_problem(persona: &Persona, error: &std::io::Error) -> Refusal {
    use std::io::ErrorKind;
    if matches!(
        error.kind(),
        ErrorKind::NotADirectory | ErrorKind::NotFound | ErrorKind::PermissionDenied
    ) {
        let why = error.to_string();
        return problem::issue(StatusCode::CONFLICT, "folder_unavailable", why).into();
    }
    tracing::error!(%error, persona = persona.id(), "an attached file was not written or removed");
    problem::internal().into()
}

/// What the owner's attached files take in the persona's folder, for the page to show where one
/// is attached. Names no file.
pub(super) async fn used(
    _: ByOwner,
    host: Arc<HostCore>,
    chat: Chat,
) -> Result<impl IntoResponse, Refusal> {
    #[derive(Serialize)]
    struct Shown {
        folder: &'static str,
        #[serde(flatten)]
        used: persona_files::Used,
    }
    let folder = host.own_folder(&chat.persona);
    let folder = folder.ok_or_else(problem::not_found)?;
    let used = off_runtime(move || persona_files::used(&folder.path)).await?;
    Ok(Json(Shown {
        folder: persona_files::FOLDER,
        used,
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FilePath {
    path: String,
}

/// Removes from the persona's folder one file this conversation stored and no message names yet;
/// `204`. `path` is only looked up among the paths `POST` answered since the host started, never
/// opened as given: any other, and every one after a restart, is `404 not_found`.
/// `409 file_in_message` when a message of any of the persona's conversations names it,
/// `409 file_changed` when the persona or anyone else wrote to it or put another file there.
pub(super) async fn remove_file(
    _: ByOwner,
    State(state): State<HostState>,
    Conversation { chat, id }: Conversation,
    QueryOf(FilePath { path }): QueryOf<FilePath>,
    _: Empty,
) -> Result<StatusCode, Refusal> {
    let served = conversations(&state)?;
    let key = (id, path);
    let mut attached = served.attached.lock().await;
    let (Some(stored), Some(folder)) = (
        attached.get(&key).cloned(),
        served.host.own_folder(&chat.persona),
    ) else {
        return Err(problem::not_found().into());
    };
    let named = chat.service.history().message_holds(&key.1).await;
    if named.map_err(ServerError::History)? {
        return Err(problem::conflict("file_in_message").into());
    }
    let removed = off_runtime(move || persona_files::remove(&folder.path, &stored)).await?;
    if !removed.map_err(|error| folder_problem(&chat.persona, &error))? {
        return Err(problem::conflict("file_changed").into());
    }
    attached.remove(&key);
    Ok(StatusCode::NO_CONTENT)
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
