//! What the owner attaches to a conversation.
//!
//! - An image goes to the conversation's attachment store, `nav`'s: its limits and its reading of
//!   the type from the bytes; the message then names it by id and the model sees it.
//! - Any other file goes to the persona's own folder ([`crate::persona_files`]) and the message
//!   names its path; the host does not look inside.

use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, QueryRejection};
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use withnav_harness::error::ServerError;
use withnav_harness::session::attachments::{AttachmentError, inspect, svg};

use super::conversations::{
    Params, chat, conversations, owner_only, params, session_problem, try_response,
};
use super::{Caller, HostState, problem};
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

/// The bytes of an upload, or `413 <code>` over the route's limit.
fn upload(body: Result<Bytes, BytesRejection>, code: &str) -> Result<Bytes, Box<Response>> {
    body.map_err(|rejection| {
        Box::new(match rejection.status() {
            StatusCode::PAYLOAD_TOO_LARGE => {
                problem::problem(StatusCode::PAYLOAD_TOO_LARGE, code, vec![])
            }
            _ => problem::malformed(),
        })
    })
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
    body: Result<Bytes, BytesRejection>,
) -> Response {
    try_response!(owner_only(caller));
    let (persona, raw) = try_response!(params(raw));
    let chat = try_response!(chat(&state, &persona));
    let Ok(Query(ImageUpload { name })) = query else {
        return problem::malformed();
    };
    let id = match chat.reachable(raw).await {
        Ok(id) => id,
        Err(error) => return session_problem(error),
    };
    if let Err(error) = chat.service.ensure_not_archived(id).await {
        return session_problem(error);
    }
    let Some(store) = chat.service.attachments() else {
        return session_problem(ServerError::AttachmentStore);
    };
    let bytes = try_response!(upload(body, "image_too_large"));
    let stored = tokio::task::spawn_blocking(move || {
        if svg::looks_like_svg(&bytes) {
            // Refused unless it is one of the four image types that merely mentions `<svg`.
            inspect(&bytes)?;
        }
        store.insert(&id.to_string(), name.as_deref(), &bytes)
    })
    .await;
    match stored {
        Ok(Ok(image)) => Json(image).into_response(),
        Ok(Err(error)) => image_problem(error),
        Err(error) => image_problem(AttachmentError::Db(error.to_string())),
    }
}

/// `GET .../conversations/{id}/attachments/{attachment}`: the image's bytes, under the type read
/// from them at upload and headers that keep a browser from treating them as anything else.
pub(super) async fn read_image(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw: Params<(String, String, String)>,
) -> Response {
    try_response!(owner_only(caller));
    let (persona, raw, attachment) = try_response!(params(raw));
    let chat = try_response!(chat(&state, &persona));
    let id = match chat.reachable(raw).await {
        Ok(id) => id,
        Err(error) => return session_problem(error),
    };
    let Some(store) = chat.service.attachments() else {
        return session_problem(ServerError::AttachmentStore);
    };
    match tokio::task::spawn_blocking(move || store.load(&id.to_string(), &attachment)).await {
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
    }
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
/// the assistant's own; the diagnostic's message is that folder. The confirmation is kept in
/// memory: a restarted host asks again.
pub(super) async fn attach_file(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw: Params<(String, String)>,
    query: Result<Query<FileUpload>, QueryRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    try_response!(owner_only(caller));
    let (persona, raw) = try_response!(params(raw));
    let served = try_response!(conversations(&state));
    let chat = try_response!(chat(&state, &persona));
    let Ok(Query(query)) = query else {
        return problem::malformed();
    };
    let id = match chat.reachable(raw).await {
        Ok(id) => id,
        Err(error) => return session_problem(error),
    };
    if let Err(error) = chat.service.ensure_not_archived(id).await {
        return session_problem(error);
    }
    if !served.host.reads_files(&chat.persona) {
        return refused(
            StatusCode::CONFLICT,
            "files_not_readable",
            format!("{} is not granted read", chat.persona.id()),
        );
    }
    let Some(folder) = served.host.own_folder(&chat.persona) else {
        return problem::not_found();
    };
    let bytes = try_response!(upload(body, "file_too_large"));
    if bytes.is_empty() {
        return problem::problem(StatusCode::BAD_REQUEST, "empty_file", vec![]);
    }
    if folder.outside {
        let mut confirmed = served
            .outside_confirmed
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if query.outside_confirmed {
            confirmed.insert(id);
        }
        if !confirmed.contains(&id) {
            return refused(
                StatusCode::CONFLICT,
                "outside_folder",
                folder.path.display().to_string(),
            );
        }
    }
    let size = bytes.len();
    let day = time::OffsetDateTime::now_utc().date();
    let stored = tokio::task::spawn_blocking(move || {
        persona_files::store(&folder.path, day, &query.name, &bytes)
    })
    .await;
    use std::io::ErrorKind;
    match stored {
        Ok(Ok(path)) => (StatusCode::CREATED, Json(AttachedFile { path, size })).into_response(),
        // A link or a file where a folder should be, or a folder that is gone or closed to us:
        // the owner's to repair, since nothing is written through a link.
        Ok(Err(error))
            if matches!(
                error.kind(),
                ErrorKind::NotADirectory | ErrorKind::NotFound | ErrorKind::PermissionDenied
            ) =>
        {
            refused(
                StatusCode::CONFLICT,
                "folder_unavailable",
                error.to_string(),
            )
        }
        Ok(Err(error)) => {
            tracing::error!(%error, persona = chat.persona.id(), "an attached file was not stored");
            problem::internal()
        }
        Err(error) => {
            tracing::error!(%error, "storing an attached file stopped");
            problem::internal()
        }
    }
}
