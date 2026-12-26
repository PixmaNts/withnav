//! `GET` and `PUT /api/v1/personas/{persona}/definition`: the owner's editor of a persona's
//! definition file, over [`crate::persona_editor::PersonaEditor`]. Both are Owner routes: the
//! file names folders and grants the read-only bearer has no use for.

use axum::Extension;
use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

use super::conversations::{Params, owner_only, params, served};
use super::{
    Caller, HostState,
    problem::{self, Refusal},
};
use crate::persona_editor::{DefinitionEdit, EditError, NEW, UpdateAnswer};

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
        vec![assistant_api::web::Diagnostic {
            code: code.to_owned(),
            path,
            step_id: None,
            message,
        }],
    )
}

/// `GET /api/v1/personas/{persona}/definition`: the definition as its file holds it now.
pub(super) async fn get(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw: Params<String>,
) -> Result<Response, Refusal> {
    owner_only(caller)?;
    let (persona, editor) = params(raw).and_then(|persona| served(&state, &persona))?;
    Ok(match editor.view(&persona).await {
        Ok(view) => Json(view).into_response(),
        Err(error) => edit_problem(error),
    })
}

/// `PUT /api/v1/personas/{persona}/definition`: saves the whole definition, made on the
/// revision it names, and installs it for the persona's next conversations. For an id no
/// persona has yet, with revision `"new"`, creates its file once (`201`, served from the next
/// start); a persona or file that has the id answers `409 definition_exists`.
pub(super) async fn put(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw: Params<String>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    owner_only(caller)?;
    let id = params(raw)?;
    let Ok(body) = body else {
        return Err(problem::malformed().into());
    };
    let edit: DefinitionEdit = match serde_json::from_slice(&body) {
        Ok(edit) => edit,
        Err(error) => {
            return Err(problem::problem(
                StatusCode::BAD_REQUEST,
                "malformed",
                vec![assistant_api::web::Diagnostic {
                    code: "malformed".to_owned(),
                    path: String::new(),
                    step_id: None,
                    message: error.to_string(),
                }],
            )
            .into());
        }
    };
    Ok(match served(&state, &id) {
        Ok((persona, editor)) if edit.revision != NEW => match editor.save(&persona, edit).await {
            Ok(view) => Json(view).into_response(),
            Err(error) => edit_problem(error),
        },
        Ok(_) => edit_problem(EditError::Exists),
        Err(refused) => {
            let Ok(editor) = super::conversations::editor(&state) else {
                return Err(refused);
            };
            if edit.revision != NEW {
                return Err(refused);
            }
            match editor.create(&id, edit).await {
                Ok(created) => (StatusCode::CREATED, Json(created)).into_response(),
                Err(error) => edit_problem(error),
            }
        }
    })
}

/// `GET /api/v1/persona-updates`: what this version's default definitions bring that the
/// owner's built-in definitions do not have.
pub(super) async fn updates(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
) -> Result<Response, Refusal> {
    owner_only(caller)?;
    let editor = super::conversations::editor(&state)?;
    Ok(match editor.updates().await {
        Ok(updates) => Json(serde_json::json!({ "updates": updates })).into_response(),
        Err(error) => edit_problem(error),
    })
}

/// `POST /api/v1/personas/{persona}/update`: takes or declines it; answers what remains.
pub(super) async fn answer_update(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw: Params<String>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    owner_only(caller)?;
    let (persona, editor) = params(raw).and_then(|persona| served(&state, &persona))?;
    let Some(answer) = body
        .ok()
        .and_then(|body| serde_json::from_slice::<UpdateAnswer>(&body).ok())
    else {
        return Err(problem::malformed().into());
    };
    match editor.answer_update(&persona, answer).await {
        Ok(()) => updates(State(state), Extension(caller)).await,
        Err(error) => Ok(edit_problem(error)),
    }
}
