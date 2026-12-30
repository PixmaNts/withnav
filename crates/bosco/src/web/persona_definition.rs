//! `GET` and `PUT /api/v1/personas/{persona}/definition`: the owner's editor of a persona's
//! definition file, over [`crate::persona_editor::PersonaEditor`]. Both are Owner routes: the
//! file names folders and grants the read-only bearer has no use for.

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

use super::HostState;
use super::conversations::{Served, conversations};
use super::problem::{self, Refusal};
use super::request::{ByOwner, Object, PathOf, object_told_why};
use crate::persona_editor::{DefinitionEdit, EditError, NEW, PersonaEditor, UpdateAnswer};

fn edit_problem(error: EditError) -> Response {
    let (status, code, path) = match &error {
        EditError::Invalid { field, .. } => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "definition_invalid",
            format!("/{field}"),
        ),
        EditError::Changed => (StatusCode::CONFLICT, "definition_changed", String::new()),
        EditError::Exists => (
            StatusCode::CONFLICT,
            "definition_exists",
            "/persona".to_owned(),
        ),
        EditError::OnDisk(_) => (
            StatusCode::CONFLICT,
            "definition_unreadable",
            "/file".to_owned(),
        ),
        EditError::Io(_) => {
            tracing::error!(%error, "persona definition operation failed");
            return problem::internal();
        }
    };
    let message = match &error {
        EditError::Invalid { message, .. } => message.clone(),
        other => other.to_string(),
    };
    problem::problem(
        status,
        code,
        vec![bosco_core::api::web::Diagnostic {
            code: code.to_owned(),
            path,
            step_id: None,
            message,
        }],
    )
}

/// The definition as its file holds it now.
pub(super) async fn get(_: ByOwner, served: Served) -> Result<Response, Refusal> {
    Ok(match served.editor.view(&served.persona).await {
        Ok(view) => Json(view).into_response(),
        Err(error) => edit_problem(error),
    })
}

/// Saves the whole definition, made on the revision it names, and installs it for the persona's
/// next conversations. For an id no persona has yet, with revision `"new"`, creates its file once
/// (`201`, served from the next start); a persona or file that has the id answers
/// `409 definition_exists`.
pub(super) async fn put(
    _: ByOwner,
    State(state): State<HostState>,
    PathOf(id): PathOf,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let edit: DefinitionEdit = object_told_why(body)?;
    let saved = match Served::of(&state, &id) {
        Ok(served) if edit.revision != NEW => {
            let view = served.editor.save(&served.persona, edit).await;
            view.map(|view| Json(view).into_response())
        }
        Ok(_) => Err(EditError::Exists),
        Err(unknown) if edit.revision != NEW => return Err(unknown),
        Err(_) => {
            let editor = &conversations(&state)?.editor;
            let created = editor.create(&id, edit).await;
            created.map(|created| (StatusCode::CREATED, Json(created)).into_response())
        }
    };
    Ok(saved.unwrap_or_else(edit_problem))
}

/// What this version's default definitions bring that the owner's built-in definitions do not
/// have.
pub(super) async fn updates(
    _: ByOwner,
    State(state): State<HostState>,
) -> Result<Response, Refusal> {
    remaining(&conversations(&state)?.editor).await
}

async fn remaining(editor: &PersonaEditor) -> Result<Response, Refusal> {
    Ok(match editor.updates().await {
        Ok(updates) => Json(serde_json::json!({ "updates": updates })).into_response(),
        Err(error) => edit_problem(error),
    })
}

/// Takes or declines it; answers what remains.
pub(super) async fn answer_update(
    _: ByOwner,
    served: Served,
    Object(answer): Object<UpdateAnswer>,
) -> Result<Response, Refusal> {
    match served.editor.answer_update(&served.persona, answer).await {
        Ok(()) => remaining(&served.editor).await,
        Err(error) => Ok(edit_problem(error)),
    }
}
