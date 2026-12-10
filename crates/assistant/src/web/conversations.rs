//! The owner's conversations with the Coordinator: `nav`'s session operations
//! ([`withnav_session_http`]) over the Coordinator's own session service, limited to the
//! Coordinator's workspace.
//!
//! What differs from `nav` is security only: the workspace and the agent are fixed by the server
//! (no client field names them), a conversation outside the workspace or with a parent answers
//! `404 not_found` as if it did not exist, the sender is the server's, the model is chosen by a
//! typed operation (no generic command, no bypass, no MCP call), and errors are RFC 9457
//! problems.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection};
use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, extract::Query};
use serde::Deserialize;
use ulid::Ulid;
use withnav_harness::bus::command::ContentBlock;
use withnav_harness::bus::event::ROOT_ACTOR_ID;
use withnav_harness::error::ServerError;
use withnav_harness::session::{AnswerOutcome, Service};
use withnav_session_http::create::{SessionStart, create_session};
use withnav_session_http::permission::{AnswerPermissionRequest, captain_answer};
use withnav_session_http::request::{
    PostMessageRequest, build_command, parse_mode, parse_session_id, present_or_null,
};

use super::{Caller, HostState, problem};
use crate::persona_host::OwnerText;
use crate::personas::Persona;

/// The Coordinator's session service and the one workspace its conversations run in.
#[derive(Clone)]
pub struct Conversations {
    service: Service,
    workspace: Arc<PathBuf>,
}

impl Conversations {
    pub fn new(service: Service, workspace: PathBuf) -> Self {
        Self {
            service,
            workspace: Arc::new(workspace),
        }
    }

    /// `id` when it names a root conversation of the Coordinator's workspace; any other id,
    /// stored or not, is unknown to this host.
    async fn reachable(&self, id: String) -> Result<Ulid, ServerError> {
        let id = parse_session_id(id)?;
        let summary = self.service.session_summary(id).await?;
        if summary.parent_session_id.is_some() || Path::new(&summary.workspace) != *self.workspace {
            return Err(ServerError::SessionNotFound(id.to_string()));
        }
        Ok(id)
    }

    fn workspace_text(&self) -> Result<&str, ServerError> {
        self.workspace
            .to_str()
            .ok_or_else(|| ServerError::History("the workspace path is not UTF-8".into()))
    }
}

/// A refusal decided before the operation runs; boxed, since a response is large.
type Refused = Box<Response>;

fn conversations(state: &HostState) -> Result<&Conversations, Refused> {
    state.conversations.as_ref().ok_or_else(|| {
        Box::new(problem::problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "conversations_unavailable",
            vec![],
        ))
    })
}

/// A session failure as a problem. Client mistakes carry their message; server faults are
/// logged and answer `500 internal` without detail.
fn session_problem(error: ServerError) -> Response {
    let (status, code) = match &error {
        ServerError::SessionNotFound(_) | ServerError::ChildReadOnly => {
            return problem::not_found();
        }
        ServerError::MalformedBody(_)
        | ServerError::NonTextContent
        | ServerError::UnknownAgent { .. } => (StatusCode::BAD_REQUEST, "malformed"),
        ServerError::InboxFull => (StatusCode::SERVICE_UNAVAILABLE, "inbox_full"),
        ServerError::ShuttingDown => (StatusCode::SERVICE_UNAVAILABLE, "shutting_down"),
        ServerError::SessionStopping => (StatusCode::CONFLICT, "session_stopping"),
        ServerError::ResumeRequired => (StatusCode::CONFLICT, "resume_required"),
        ServerError::PermissionStale => (StatusCode::CONFLICT, "permission_stale"),
        ServerError::SessionArchived { .. } => (StatusCode::FORBIDDEN, "session_archived"),
        ServerError::BudgetTopupLimit => (StatusCode::CONFLICT, "budget_topup_limit"),
        ServerError::NoContextWindow { .. } => {
            (StatusCode::UNPROCESSABLE_ENTITY, "no_context_window")
        }
        ServerError::ImpossibleBudget { .. } => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "impossible_context_budget",
        ),
        ServerError::UnknownVariant { .. } => (StatusCode::UNPROCESSABLE_ENTITY, "unknown_variant"),
        ServerError::ModelIdentityChanged { .. } => {
            (StatusCode::CONFLICT, "model_identity_changed")
        }
        ServerError::VariantUnavailable { .. } => (StatusCode::CONFLICT, "variant_unavailable"),
        ServerError::SavedAgentUnavailable { .. } => {
            (StatusCode::CONFLICT, "saved_agent_unavailable")
        }
        ServerError::VariantOfferUnknown { .. } => {
            (StatusCode::SERVICE_UNAVAILABLE, "variant_offer_unknown")
        }
        _ => {
            tracing::error!(%error, "conversation operation failed");
            return problem::internal();
        }
    };
    problem::problem(
        status,
        code,
        vec![assistant_api::web::Diagnostic {
            code: code.to_owned(),
            path: String::new(),
            step_id: None,
            message: error.to_string(),
        }],
    )
}

fn json<T: serde::Serialize>(result: Result<T, ServerError>) -> Response {
    match result {
        Ok(value) => Json(value).into_response(),
        Err(error) => session_problem(error),
    }
}

/// A strict JSON body: anything unreadable, over the limit, or with an unknown field is
/// `400 malformed`.
fn body<T: serde::de::DeserializeOwned>(body: Result<Bytes, BytesRejection>) -> Result<T, Refused> {
    let body = body.map_err(|_| Box::new(problem::malformed()))?;
    serde_json::from_slice(&body).map_err(|_| Box::new(problem::malformed()))
}

fn id(id: Result<UrlPath<String>, PathRejection>) -> Result<String, Refused> {
    id.map(|UrlPath(id)| id)
        .map_err(|_| Box::new(problem::not_found()))
}

/// The Owner class admits only the paired cookie; kept here too, so the owner's words can only
/// ever be built behind that guard.
fn owner(caller: Caller) -> Result<(), Refused> {
    match caller {
        Caller::Cookie { .. } => Ok(()),
        Caller::Bearer => Err(Box::new(problem::forbidden("owner_only"))),
    }
}

macro_rules! try_response {
    ($value:expr) => {
        match $value {
            Ok(value) => value,
            Err(refused) => return *refused,
        }
    };
}

/// `GET /api/v1/models`: the catalogue a conversation can choose from.
pub(super) async fn models(State(state): State<HostState>) -> Response {
    let chat = try_response!(conversations(&state));
    json(withnav_session_http::catalog::list_models(&chat.service, &chat.workspace).await)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NoQuery {}

/// `GET /api/v1/conversations`: the root conversations, newest activity first.
pub(super) async fn list(
    State(state): State<HostState>,
    query: Result<Query<NoQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    if query.is_err() {
        return problem::malformed();
    }
    let chat = try_response!(conversations(&state));
    let workspace = match chat.workspace_text() {
        Ok(workspace) => workspace,
        Err(error) => return session_problem(error),
    };
    json(
        withnav_session_http::listing::list_sessions(&chat.service, workspace)
            .await
            .map(|mut body| {
                body.sessions.retain(|row| row.parent_session_id.is_none());
                body
            }),
    )
}

/// `POST /api/v1/conversations` body: a new conversation's selection, or the id to resume.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateConversation {
    #[serde(default)]
    model: Option<String>,
    #[serde(default, deserialize_with = "present_or_null")]
    variant: Option<Option<String>>,
    #[serde(default)]
    resume: Option<String>,
}

/// `POST /api/v1/conversations`: a new Coordinator conversation, or the resume of one.
pub(super) async fn create(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw: Result<Bytes, BytesRejection>,
) -> Response {
    try_response!(owner(caller));
    let chat = try_response!(conversations(&state));
    let request: CreateConversation = try_response!(body(raw));
    let start = match request.resume {
        Some(resume) => {
            if request.model.is_some() || request.variant.is_some() {
                return session_problem(ServerError::MalformedBody(
                    "resume accepts only resume; the saved selection is retained".into(),
                ));
            }
            let id = match chat.reachable(resume).await {
                Ok(id) => id,
                Err(error) => return session_problem(error),
            };
            SessionStart {
                workspace: (*chat.workspace).clone(),
                model: None,
                editor: false,
                agent: None,
                variant: withnav_harness::session::VariantChoice::Default,
                resume: Some(id),
            }
        }
        None => SessionStart {
            workspace: (*chat.workspace).clone(),
            model: request.model,
            editor: false,
            agent: Some(Persona::Coordinator.id().to_owned()),
            variant: match request.variant {
                None => withnav_harness::session::VariantChoice::Default,
                Some(None) => withnav_harness::session::VariantChoice::Clear,
                Some(Some(name)) => withnav_harness::session::VariantChoice::Exact(name),
            },
            resume: None,
        },
    };
    json(create_session(&chat.service, start).await)
}

/// `GET /api/v1/conversations/{id}`: the conversation's state and selection.
pub(super) async fn get(
    State(state): State<HostState>,
    raw: Result<UrlPath<String>, PathRejection>,
) -> Response {
    let chat = try_response!(conversations(&state));
    let raw = try_response!(id(raw));
    json(
        async {
            let id = chat.reachable(raw).await?;
            chat.service.session_summary(id).await
        }
        .await,
    )
}

/// `DELETE /api/v1/conversations/{id}`: stops and deletes it with its children; `204`.
pub(super) async fn delete(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw: Result<UrlPath<String>, PathRejection>,
    request: Result<Bytes, BytesRejection>,
) -> Response {
    try_response!(owner(caller));
    let chat = try_response!(conversations(&state));
    let raw = try_response!(id(raw));
    try_response!(empty_body(request));
    let result = async {
        let id = chat.reachable(raw).await?;
        chat.service.delete(id).await
    }
    .await;
    match result {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => session_problem(error),
    }
}

/// `POST /api/v1/conversations/{id}/messages` body: `nav`'s message without a target, which
/// is always the conversation's root agent. Content is text and at most one skill.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnerMessage {
    #[serde(default)]
    answer: Option<withnav_harness::tools::control::AskAnswer>,
    #[serde(default)]
    mode: Option<String>,
    content: Vec<OwnerBlock>,
}

/// The blocks the owner may send, each with exactly its fields. Stricter than nav's shared
/// `ContentBlock`, which ignores unknown fields inside a block: here any other field or block
/// type is malformed input, refused before the conversation sees the message.
///
/// Each variant is its own struct: serde ignores `deny_unknown_fields` on the struct variants of
/// an internally tagged enum, but applies it to a newtype variant's struct once the tag is
/// taken out.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum OwnerBlock {
    Text(TextBlock),
    Skill(SkillBlock),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TextBlock {
    text: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SkillBlock {
    name: String,
}

/// A body that must be empty: no bytes, or the empty JSON object `{}`. Anything else (a field,
/// an array, text) is malformed, refused before the operation acts.
fn empty_body(raw: Result<Bytes, BytesRejection>) -> Result<(), Refused> {
    let raw = raw.map_err(|_| Box::new(problem::malformed()))?;
    if raw.is_empty() {
        return Ok(());
    }
    match serde_json::from_slice::<serde_json::Map<String, serde_json::Value>>(&raw) {
        Ok(object) if object.is_empty() => Ok(()),
        _ => Err(Box::new(problem::malformed())),
    }
}

/// `POST /api/v1/conversations/{id}/messages`: the owner's message, acknowledged once the
/// conversation has recorded it; never waits for the reply.
pub(super) async fn send(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw_id: Result<UrlPath<String>, PathRejection>,
    raw: Result<Bytes, BytesRejection>,
) -> Response {
    try_response!(owner(caller));
    let chat = try_response!(conversations(&state));
    let raw_id = try_response!(id(raw_id));
    let request: OwnerMessage = try_response!(body(raw));
    let id = match chat.reachable(raw_id).await {
        Ok(id) => id,
        Err(error) => return session_problem(error),
    };
    if let Err(error) = chat.service.routable_handle(id).await {
        return session_problem(error);
    }
    let mode = match parse_mode(request.mode.as_deref()) {
        Ok(mode) => mode,
        Err(error) => return session_problem(error),
    };
    let content = match owner_content(request.content, request.answer.is_some()) {
        Ok(content) => content,
        Err(error) => return session_problem(error),
    };
    let command = build_command(
        id,
        PostMessageRequest {
            answer: request.answer,
            target_actor_id: ROOT_ACTOR_ID.into(),
            mode: None,
            content,
        },
        mode,
    );
    json(chat.service.send(command).await)
}

/// The owner's blocks: each text passes through [`OwnerText`], the only form the owner's words
/// take in this crate, and at most one skill is named. Anything else (images, tool blocks) is
/// refused before the conversation sees it.
fn owner_content(blocks: Vec<OwnerBlock>, answers: bool) -> Result<Vec<ContentBlock>, ServerError> {
    let mut content = Vec::with_capacity(blocks.len());
    let mut skills = 0;
    for block in blocks {
        match block {
            OwnerBlock::Text(TextBlock { text }) => {
                let text = OwnerText::authenticated(text);
                content.push(ContentBlock::Text {
                    text: text.as_str().to_owned(),
                });
            }
            OwnerBlock::Skill(SkillBlock { name }) => {
                skills += 1;
                if skills > 1 {
                    return Err(ServerError::MalformedBody(
                        "at most one skill per message".into(),
                    ));
                }
                content.push(ContentBlock::Skill { name });
            }
        }
    }
    if !answers
        && !content
            .iter()
            .any(|b| matches!(b, ContentBlock::Text { .. }))
    {
        return Err(ServerError::MalformedBody("a message needs text".into()));
    }
    Ok(content)
}

/// `POST /api/v1/conversations/{id}/stop`: ends the conversation, as `nav web`'s stop button;
/// it is resumed with `POST /api/v1/conversations` `{"resume"}`.
pub(super) async fn stop(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw: Result<UrlPath<String>, PathRejection>,
    request: Result<Bytes, BytesRejection>,
) -> Response {
    try_response!(owner(caller));
    let chat = try_response!(conversations(&state));
    let raw = try_response!(id(raw));
    try_response!(empty_body(request));
    json(
        async {
            let id = chat.reachable(raw).await?;
            chat.service.close_session(id).await?;
            Ok(withnav_client_api::protocol::StopResponse {
                accepted: true,
                actor_state: "stopped".into(),
            })
        }
        .await,
    )
}

/// `POST /api/v1/conversations/{id}/model` body: exactly one of a model alias or a variant
/// (`null` clears it).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelChoice {
    #[serde(default)]
    model: Option<String>,
    #[serde(default, deserialize_with = "present_or_null")]
    variant: Option<Option<String>>,
}

/// A selection word: one token of visible characters, as the harness's selection commands read
/// their argument. Anything else would be split or reinterpreted there.
fn selection_word(word: &str) -> Result<&str, ServerError> {
    if word.is_empty() || word.len() > 256 || !word.chars().all(|c| c.is_ascii_graphic()) {
        return Err(ServerError::MalformedBody(
            "a model or variant name is one word of visible characters".into(),
        ));
    }
    Ok(word)
}

/// `POST /api/v1/conversations/{id}/model`: switches the conversation's model or variant
/// through the same session operation as `nav`'s `/model` and `/variant`; the answer is that
/// operation's outcome (`ok: false` with `error` when it was refused).
pub(super) async fn select_model(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw_id: Result<UrlPath<String>, PathRejection>,
    raw: Result<Bytes, BytesRejection>,
) -> Response {
    try_response!(owner(caller));
    let chat = try_response!(conversations(&state));
    let raw_id = try_response!(id(raw_id));
    let choice: ModelChoice = try_response!(body(raw));
    let (name, argument) = match (&choice.model, &choice.variant) {
        (Some(model), None) => ("model", model.as_str()),
        (None, Some(Some(variant))) => ("variant", variant.as_str()),
        (None, Some(None)) => ("variant", withnav_harness::session::CLEAR_WORD),
        _ => {
            return session_problem(ServerError::MalformedBody(
                "give exactly one of model or variant".into(),
            ));
        }
    };
    let outcome = async {
        let argument = selection_word(argument)?;
        let id = chat.reachable(raw_id).await?;
        chat.service.run_command(id, name, argument).await
    }
    .await;
    match outcome {
        Ok(outcome) if outcome.ok => Json(outcome).into_response(),
        // The shared operation refused the choice and published its `command.result`; the
        // owner's request did not change the conversation, which is a conflict with its state.
        Ok(outcome) => problem::problem(
            StatusCode::CONFLICT,
            "selection_refused",
            vec![assistant_api::web::Diagnostic {
                code: "selection_refused".to_owned(),
                path: if name == "model" {
                    "/model"
                } else {
                    "/variant"
                }
                .to_owned(),
                step_id: None,
                message: outcome
                    .error
                    .unwrap_or_else(|| "the selection was refused".to_owned()),
            }],
        ),
        Err(error) => session_problem(error),
    }
}

/// `POST /api/v1/conversations/{id}/permissions/{request_id}`: the owner's answer to a
/// `permission.requested`, as `nav`'s.
pub(super) async fn answer_permission(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw_ids: Result<UrlPath<(String, String)>, PathRejection>,
    raw: Result<Bytes, BytesRejection>,
) -> Response {
    try_response!(owner(caller));
    let chat = try_response!(conversations(&state));
    let Ok(UrlPath((raw_id, request_id))) = raw_ids else {
        return problem::not_found();
    };
    let id = match chat.reachable(raw_id).await {
        Ok(id) => id,
        Err(error) => return session_problem(error),
    };
    if let Err(error) = chat.service.routable_handle(id).await {
        return session_problem(error);
    }
    let Ok(request_id) = request_id.parse::<Ulid>() else {
        return session_problem(ServerError::PermissionStale);
    };
    let request: AnswerPermissionRequest = try_response!(body(raw));
    let answer = match captain_answer(request.decision, request.message) {
        Ok(answer) => answer,
        Err(error) => return session_problem(error),
    };
    match chat
        .service
        .answer_permission_bound(id, request_id, answer, request.call_digest, request.turn_id)
        .await
    {
        Ok(AnswerOutcome::Accepted) => {
            Json(serde_json::json!({ "accepted": true })).into_response()
        }
        Ok(AnswerOutcome::Held) => {
            Json(serde_json::json!({ "accepted": true, "held": true })).into_response()
        }
        // The review allowed the call before this answer: it already started, and the answer
        // never implies that it was undone.
        Ok(AnswerOutcome::AlreadyStarted) => {
            problem::problem(StatusCode::CONFLICT, "permission_already_started", vec![])
        }
        Err(error) => session_problem(error),
    }
}

/// `GET /api/v1/conversations/{id}/events`: the conversation's events as `nav` streams them
/// (`id:` = event `seq`, `Last-Event-ID` resumes, `resync` for a rejected cursor). An absent or
/// unreadable `Last-Event-ID` replays everything; it is never read as `0`.
pub(super) async fn events(
    State(state): State<HostState>,
    raw: Result<UrlPath<String>, PathRejection>,
    headers: HeaderMap,
) -> Response {
    let chat = try_response!(conversations(&state));
    let raw = try_response!(id(raw));
    let cursor = withnav_session_http::sse::parse_last_event_id(&headers);
    let subscription = async {
        let id = chat.reachable(raw).await?;
        chat.service.subscribe(id, cursor).await
    }
    .await;
    match subscription {
        Ok(subscription) => {
            withnav_session_http::sse::sse_from_subscription(subscription).into_response()
        }
        Err(error) => session_problem(error),
    }
}

/// `GET /api/v1/conversations/{id}/skills`: the skills a message may name.
pub(super) async fn skills(
    State(state): State<HostState>,
    raw: Result<UrlPath<String>, PathRejection>,
) -> Response {
    let chat = try_response!(conversations(&state));
    let raw = try_response!(id(raw));
    json(
        async {
            let id = chat.reachable(raw).await?;
            chat.service.skills(id).await
        }
        .await,
    )
}

/// `GET /api/v1/conversations/{id}/context`: the estimate of the next request's context.
pub(super) async fn context(
    State(state): State<HostState>,
    raw: Result<UrlPath<String>, PathRejection>,
) -> Response {
    let chat = try_response!(conversations(&state));
    let raw = try_response!(id(raw));
    json(
        async {
            let id = chat.reachable(raw).await?;
            chat.service.context(id).await
        }
        .await,
    )
}
