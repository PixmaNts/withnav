//! The owner's conversations with the conversational personas: `nav`'s session operations
//! ([`withnav_session_http`]) over each persona's own session service, under
//! `/api/v1/personas/{persona}/`, limited to that persona's workspace.
//!
//! What differs from `nav` is security only: the persona, its workspace and its agent are fixed
//! by the server (no client field names them, the path only picks among the personas this host
//! serves), a conversation of another persona, outside the workspace or with a parent answers
//! `404 not_found` as if it did not exist, the sender is the server's, the model is chosen by a
//! typed operation (no generic command, no bypass, no MCP call), and errors are RFC 9457
//! problems. Nav switches agents inside one session; here a conversation keeps its persona,
//! since each persona's composition is its service's.

use std::path::{Path, PathBuf};

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, extract::Query};
use serde::{Deserialize, Serialize};
use ulid::Ulid;
use withnav_client_api::attachment::ImageRef;
use withnav_harness::bus::command::{ContentBlock, DeliveryMode};
use withnav_harness::bus::event::ROOT_ACTOR_ID;
use withnav_harness::error::ServerError;
use withnav_harness::session::attachments::AttachmentError;
use withnav_harness::session::{AnswerOutcome, Service};
use withnav_harness::tools::control::AskAnswer;
use withnav_session_http::create::{SessionStart, create_session};
use withnav_session_http::permission::{AnswerPermissionRequest, captain_answer};
use withnav_session_http::request::{
    PostMessageRequest, build_command, parse_mode, parse_session_id, present_or_null,
};

use super::conversation_attachments::image_problem;
use super::request::{NO_OWN_LIMIT, Params, empty_body, object, params};
use super::{
    Caller, HostState,
    problem::{self, Refusal},
};
use crate::persona_editor::PersonaEditor;
use crate::persona_host::{LiveRoster, OwnerText, PersonaHost};
use crate::personas::Persona;
use crate::secret_requests;

/// The personas this host serves, each with its session service and the one workspace its
/// conversations run in, and the editor of their definitions.
#[derive(Clone)]
pub struct Conversations {
    pub(super) host: std::sync::Arc<crate::persona_host::HostCore>,
    live: std::sync::Arc<LiveRoster>,
    editor: PersonaEditor,
    /// The files each conversation stored since this host started, by their path: the only ones
    /// the page may remove. Held while one is removed and while a message that names one is
    /// accepted, so a file is never removed under a message.
    pub(super) attached: std::sync::Arc<tokio::sync::Mutex<AttachedFiles>>,
    /// Where the owner agreed to write attached files outside the assistant's own folders.
    pub(super) outside_confirmed: std::sync::Arc<std::sync::Mutex<super::ConfirmedFolders>>,
    pub(super) limits: ConversationLimits,
    pub(super) searches: std::sync::Arc<tokio::sync::Semaphore>,
    pub(super) uploads: std::sync::Arc<tokio::sync::Semaphore>,
}

/// What this host does at once for the owner's conversations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConversationLimits {
    /// Searches reading the conversation databases.
    pub searches: usize,
    /// Images and files being received, each held in memory until it is stored.
    pub uploads: usize,
    /// How long one more of either waits for a place before it is refused.
    pub wait: std::time::Duration,
}

impl Default for ConversationLimits {
    fn default() -> Self {
        Self {
            searches: 2,
            uploads: 2,
            wait: std::time::Duration::from_secs(10),
        }
    }
}

pub(super) type AttachedFiles =
    std::collections::HashMap<(Ulid, String), crate::persona_files::Stored>;

/// One persona's conversations.
#[derive(Clone)]
pub(super) struct Chat {
    pub(super) persona: Persona,
    pub(super) service: Service,
    workspace: PathBuf,
    /// The definitions in effect, the persona's among them.
    roster: std::sync::Arc<LiveRoster>,
}

impl Conversations {
    /// The extensions of the host these conversations run on.
    pub(super) fn extensions(&self) -> std::sync::Arc<crate::extensions::Extensions> {
        std::sync::Arc::clone(&self.host.extensions)
    }

    /// The conversational personas `host` serves, as they are at each request.
    pub fn from_host(host: &PersonaHost) -> Self {
        Self {
            host: host.core().clone(),
            live: host.live_roster(),
            editor: host.editor(),
            attached: Default::default(),
            outside_confirmed: Default::default(),
            limits: ConversationLimits::default(),
            searches: std::sync::Arc::new(tokio::sync::Semaphore::new(0)),
            uploads: std::sync::Arc::new(tokio::sync::Semaphore::new(0)),
        }
        .with_limits(ConversationLimits::default())
    }

    /// These conversations under other limits.
    pub fn with_limits(mut self, limits: ConversationLimits) -> Self {
        self.limits = limits;
        self.searches = std::sync::Arc::new(tokio::sync::Semaphore::new(limits.searches));
        self.uploads = std::sync::Arc::new(tokio::sync::Semaphore::new(limits.uploads));
        self
    }

    /// A place among `places`, waited for as long as the limits say; `None` when none came free.
    pub(super) async fn place(
        &self,
        places: &std::sync::Arc<tokio::sync::Semaphore>,
    ) -> Option<tokio::sync::OwnedSemaphorePermit> {
        let place = std::sync::Arc::clone(places).acquire_owned();
        tokio::time::timeout(self.limits.wait, place)
            .await
            .ok()?
            .ok()
    }

    /// The served persona whose id is `id`; mail extraction, the `assistant` alias and a
    /// persona this host does not serve are unknown.
    fn chat(&self, id: &str) -> Option<Chat> {
        let persona = self.host.live.current().persona(id)?.clone();
        Some(Chat {
            service: self.host.service(&persona)?,
            workspace: self.host.root(&persona)?,
            roster: std::sync::Arc::clone(&self.live),
            persona,
        })
    }

    /// Every persona served now, in roster order.
    pub(super) fn chats(&self) -> Vec<Chat> {
        let roster = self.host.live.current();
        roster
            .personas()
            .filter_map(|persona| self.chat(persona.id()))
            .collect()
    }
}

impl Chat {
    /// `id` when it names a root conversation of this persona's workspace; any other id,
    /// stored or not, is unknown to this host.
    pub(super) async fn reachable(&self, id: String) -> Result<Ulid, ServerError> {
        let id = parse_session_id(id)?;
        let summary = self.service.session_summary(id).await?;
        if summary.parent_session_id.is_some() || Path::new(&summary.workspace) != self.workspace {
            return Err(ServerError::SessionNotFound(id.to_string()));
        }
        Ok(id)
    }

    pub(super) fn workspace_text(&self) -> Result<&str, ServerError> {
        self.workspace
            .to_str()
            .ok_or_else(|| ServerError::History("the workspace path is not UTF-8".into()))
    }
}

impl From<ServerError> for Refusal {
    fn from(error: ServerError) -> Self {
        session_problem(error).into()
    }
}

pub(super) fn conversations(state: &HostState) -> Result<&Conversations, Refusal> {
    state
        .conversations
        .as_ref()
        .ok_or_else(|| problem::conversations_unavailable().into())
}

/// The running host, for what concerns a whole persona.
pub(super) fn host(
    state: &HostState,
) -> Result<std::sync::Arc<crate::persona_host::HostCore>, Refusal> {
    Ok(conversations(state)?.host.clone())
}

/// Refuses new work for a persona the owner paused, with the reason: the engine starts nothing
/// for it either.
async fn not_paused(state: &HostState, persona: &Persona) -> Result<(), Refusal> {
    let id = persona.id().to_owned();
    let paused = super::handlers::engine_read(state.engine.clone(), move |engine| {
        Ok(engine.paused_personas()?.contains(&id))
    })
    .await?;
    if !paused {
        return Ok(());
    }
    Err(problem::issue(
        StatusCode::CONFLICT,
        "persona_paused",
        crate::persona_lifecycle::PAUSED.to_owned(),
    )
    .into())
}

/// The persona the path names, among those served; any other is `404 not_found`.
pub(super) fn chat(state: &HostState, persona: &str) -> Result<Chat, Refusal> {
    conversations(state)?
        .chat(persona)
        .ok_or_else(|| problem::not_found().into())
}

/// A session failure as a problem. Client mistakes carry their message; server faults are
/// logged and answer `500 internal` without detail.
pub(super) fn session_problem(error: ServerError) -> Response {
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
        ServerError::PermissionSkipRefused { .. } => {
            (StatusCode::CONFLICT, "permission_skip_refused")
        }
        ServerError::PermissionStale => (StatusCode::CONFLICT, "permission_stale"),
        ServerError::SecretStale => (StatusCode::CONFLICT, "secret_stale"),
        ServerError::SecretNotSaved => (StatusCode::CONFLICT, "secret_not_saved"),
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
    // The page leads to this field; the message is `nav`'s own and names a file to edit.
    let path = match &error {
        ServerError::NoContextWindow { alias, .. }
        | ServerError::ImpossibleBudget { alias, .. } => {
            format!("/models/{alias}/context_window")
        }
        _ => String::new(),
    };
    problem::problem(
        status,
        code,
        vec![assistant_api::web::Diagnostic {
            code: code.to_owned(),
            path,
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

/// The persona the path names, among those served, and the editor of its definition.
pub(super) fn served(
    state: &HostState,
    persona: &str,
) -> Result<(Persona, PersonaEditor), Refusal> {
    let found = chat(state, persona)?;
    Ok((found.persona.clone(), conversations(state)?.editor.clone()))
}

/// The editor of the host's persona definitions.
pub(super) fn editor(state: &HostState) -> Result<PersonaEditor, Refusal> {
    Ok(conversations(state)?.editor.clone())
}

/// The Owner class never admits the bearer; kept here too, so the owner's words can only
/// ever be built behind that guard.
pub(super) fn owner_only(caller: Caller) -> Result<(), Refusal> {
    owner(caller)
}

fn owner(caller: Caller) -> Result<(), Refusal> {
    match caller {
        Caller::Cookie { .. } | Caller::Anyone => Ok(()),
        Caller::Bearer => Err(problem::forbidden("owner_only").into()),
    }
}

/// `GET /api/v1/personas`: the personas the owner can talk to here, in roster order, each with
/// its displayed name when it has one and `paused` while it is.
pub(super) async fn personas(State(state): State<HostState>) -> Result<Response, Refusal> {
    let chats = conversations(&state)?;
    #[derive(Serialize)]
    struct Listed<'a> {
        id: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        name: Option<&'a str>,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        paused: bool,
    }
    let paused =
        super::handlers::engine_read(state.engine.clone(), |engine| engine.paused_personas())
            .await?;
    let live = chats.host.live.current();
    let served = chats.chats();
    let personas: Vec<_> = served
        .iter()
        .filter_map(|chat| {
            let definition = live.definition(&chat.persona)?;
            Some(Listed {
                id: chat.persona.id(),
                name: definition.name.as_deref(),
                paused: paused.contains(chat.persona.id()),
            })
        })
        .collect();
    Ok(Json(serde_json::json!({ "personas": personas })).into_response())
}

/// One tool a persona is granted, as the model calls it.
#[derive(Serialize)]
struct GrantedTool<'d> {
    name: String,
    /// `native`, `mcp`, or `mcp_server` for a server granted whole (`name` is then
    /// `mcp__<server>`, the prefix of every tool of it).
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    server: Option<&'d str>,
    /// The tool's original name on its server.
    #[serde(skip_serializing_if = "Option::is_none")]
    tool: Option<&'d str>,
    /// The server's state in this persona's service (`starting`, `ready`, `failed`,
    /// `disabled`), or `not_declared` when `persona-mcp.json` does not declare it: the tool is
    /// granted but unavailable.
    #[serde(skip_serializing_if = "Option::is_none")]
    server_state: Option<String>,
}

/// `GET .../tools` query: the conversation whose live offer is shown with the grants.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ToolsQuery {
    conversation: Option<String>,
}

/// `GET /api/v1/personas/{persona}/tools[?conversation=<id>]`: the tools the persona is
/// granted, read from its definition and its service's MCP status, and for one of its
/// conversations what that conversation's model is offered now: `live` with its `advertised`
/// names while it runs, `advertised: null` once it is stopped. Informational only: neither list
/// authorizes a call. No conversation is read beyond its summary, woken or resumed; an id of
/// another persona, a child or an unknown one is `404`.
pub(super) async fn tools(
    State(state): State<HostState>,
    raw: Params<String>,
    query: Result<Query<ToolsQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Response, Refusal> {
    let persona = params(raw)?;
    let chat = chat(&state, &persona)?;
    let Ok(Query(query)) = query else {
        return Err(problem::malformed().into());
    };
    let conversation = match query.conversation {
        None => serde_json::Value::Null,
        Some(raw) => {
            let id = chat.reachable(raw).await?;
            let advertised = chat.service.advertised_tools(id);
            serde_json::json!({
                "id": id.to_string(),
                "live": advertised.is_some(),
                "advertised": advertised,
            })
        }
    };
    let roster = chat.roster.current();
    let Some(definition) = roster.definition(&chat.persona) else {
        return Err(problem::not_found().into());
    };
    let status = chat.service.mcp_status();
    let native = definition.tools.iter().map(|name| GrantedTool {
        name: name.clone(),
        kind: "native",
        server: None,
        tool: None,
        server_state: None,
    });
    let mcp = definition.mcp.iter().map(|grant| GrantedTool {
        name: grant.wire(),
        kind: "mcp",
        server: Some(&grant.server),
        tool: Some(&grant.tool),
        server_state: Some(
            status
                .servers
                .iter()
                .find(|server| server.server_id == grant.server)
                .map_or_else(|| "not_declared".to_owned(), |server| server.state.clone()),
        ),
    });
    let servers = definition.mcp_servers.iter().map(|server| GrantedTool {
        name: format!("mcp__{server}"),
        kind: "mcp_server",
        server: Some(server),
        tool: None,
        server_state: Some(
            status
                .servers
                .iter()
                .find(|s| &s.server_id == server)
                .map_or_else(|| "not_declared".to_owned(), |s| s.state.clone()),
        ),
    });
    Ok(Json(serde_json::json!({
        "persona": chat.persona.id(),
        "root": chat.workspace,
        "tools": native.chain(mcp).chain(servers).collect::<Vec<_>>(),
        "conversation": conversation,
    }))
    .into_response())
}

/// `GET /api/v1/personas/{persona}/workflow-tools` (owner only): the workflow tools the persona's
/// model receives in a conversation started now, read from the engine's approved workflows: its
/// pinned workflows as direct tools, then `workflow_search` and `workflow_call`; an empty list when
/// it may call no workflow. The persona's definition does not list them, so `.../tools` never
/// shows them. Informational only: each call is checked again against the engine's execute
/// grant. Reads no conversation and starts no turn.
pub(super) async fn workflow_tools(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw: Params<String>,
) -> Result<Response, Refusal> {
    owner(caller)?;
    let persona = params(raw)?;
    let chat = chat(&state, &persona)?;
    let engine = state.engine.clone();
    let id = chat.persona.id().to_owned();
    let callable = tokio::task::spawn_blocking(move || engine.callable_workflows(&id)).await;
    Ok(match callable {
        Ok(Ok(callable)) => Json(serde_json::json!({
            "persona": chat.persona.id(),
            "tools": crate::workflow_tools::offered(&callable),
        }))
        .into_response(),
        Ok(Err(error)) => {
            tracing::error!(%error, persona = chat.persona.id(), "callable workflows unreadable");
            problem::internal()
        }
        Err(error) => {
            tracing::error!(%error, "callable workflows read stopped");
            problem::internal()
        }
    })
}

/// `GET /api/v1/personas/{persona}/models`: the catalogue a conversation can choose from.
pub(super) async fn models(
    State(state): State<HostState>,
    raw: Params<String>,
) -> Result<Response, Refusal> {
    let persona = params(raw)?;
    let chat = chat(&state, &persona)?;
    Ok(json(
        withnav_session_http::catalog::list_models(&chat.service, &chat.workspace).await,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NoQuery {}

/// `GET /api/v1/personas/{persona}/conversations`: the root conversations, newest activity
/// first; one that waits for the owner's answer, stopped or not, says `waiting`.
pub(super) async fn list(
    State(state): State<HostState>,
    raw: Params<String>,
    query: Result<Query<NoQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Response, Refusal> {
    let persona = params(raw)?;
    let chat = chat(&state, &persona)?;
    if query.is_err() {
        return Err(problem::malformed().into());
    }
    let workspace = chat.workspace_text()?;
    let waiting = chat.service.history().waiting().await;
    let listed = withnav_session_http::listing::list_sessions(&chat.service, workspace).await;
    Ok(json(listed.and_then(|mut body| {
        let waiting = waiting.map_err(ServerError::History)?;
        body.sessions.retain(|row| row.parent_session_id.is_none());
        let mut body = serde_json::json!(body);
        for row in body["sessions"].as_array_mut().into_iter().flatten() {
            if waiting
                .iter()
                .any(|one| row["id"] == one.session.to_string())
            {
                row["waiting"] = true.into();
            }
        }
        Ok(body)
    })))
}

/// `POST /api/v1/personas/{persona}/conversations` body: a new conversation's selection, or the id to resume.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateConversation {
    /// The owner accepts that another model than the persona's only one reads the conversation.
    #[serde(default)]
    other_reader_confirmed: bool,
    #[serde(default)]
    model: Option<String>,
    #[serde(default, deserialize_with = "present_or_null")]
    variant: Option<Option<String>>,
    #[serde(default)]
    resume: Option<String>,
}

/// `POST /api/v1/personas/{persona}/conversations`: a new conversation with the persona, or
/// the resume of one of its own.
pub(super) async fn create(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    persona: Params<String>,
    raw: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    owner(caller)?;
    let persona = params(persona)?;
    let chat = chat(&state, &persona)?;
    let request: CreateConversation = object(raw, NO_OWN_LIMIT)?;
    let start = match request.resume {
        Some(resume) => {
            if request.model.is_some() || request.variant.is_some() {
                return Err(ServerError::MalformedBody(
                    "resume accepts only resume; the saved selection is retained".into(),
                )
                .into());
            }
            let id = chat.reachable(resume).await?;
            SessionStart {
                workspace: chat.workspace.clone(),
                model: None,
                editor: false,
                agent: None,
                variant: withnav_harness::session::VariantChoice::Default,
                resume: Some(id),
            }
        }
        None if let Err(refused) = not_paused(&state, &chat.persona).await => return Err(refused),
        None if let Some(model) = &request.model
            && !request.other_reader_confirmed
            && let Some(refused) = other_reader(&chat, model) =>
        {
            return Err(refused.into());
        }
        None => SessionStart {
            workspace: chat.workspace.clone(),
            model: request.model,
            editor: false,
            agent: Some(chat.persona.id().to_owned()),
            variant: match request.variant {
                None => withnav_harness::session::VariantChoice::Default,
                Some(None) => withnav_harness::session::VariantChoice::Clear,
                Some(Some(name)) => withnav_harness::session::VariantChoice::Exact(name),
            },
            resume: None,
        },
    };
    let confirmed = start
        .model
        .clone()
        .filter(|_| request.other_reader_confirmed);
    let created = create_session(&chat.service, start).await;
    if let (Some(model), Ok(body)) = (confirmed, &created)
        && let Some(id) = serde_json::to_value(body)
            .ok()
            .and_then(|body| parse_session_id(body["session_id"].as_str()?.to_owned()).ok())
        && let Err(error) = chat.service.confirm_reader(id, &model)
    {
        return Err(error.into());
    }
    Ok(json(created))
}

/// `GET /api/v1/personas/{persona}/conversations/{id}`: the conversation's state and
/// selection.
pub(super) async fn get(
    State(state): State<HostState>,
    raw: Params<(String, String)>,
) -> Result<Response, Refusal> {
    let (persona, raw) = params(raw)?;
    let chat = chat(&state, &persona)?;
    Ok(json(
        async {
            let id = chat.reachable(raw).await?;
            chat.service.session_summary(id).await
        }
        .await,
    ))
}

/// `DELETE /api/v1/personas/{persona}/conversations/{id}`: stops and deletes it with its
/// children; `204`.
pub(super) async fn delete(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw: Params<(String, String)>,
    request: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    owner(caller)?;
    let (persona, raw) = params(raw)?;
    let chat = chat(&state, &persona)?;
    empty_body(request)?;
    let id = chat.reachable(raw).await?;
    let chat = chat.clone();
    Ok(super::persona_lifecycle::to_the_end(async move {
        match chat.service.delete(id).await {
            Ok(()) => StatusCode::NO_CONTENT.into_response(),
            Err(error) => session_problem(error),
        }
    })
    .await)
}

/// `POST /api/v1/personas/{persona}/conversations/{id}/messages` body: `nav`'s message without a target, which
/// is always the conversation's root agent. Content is text, images already uploaded to this
/// conversation and at most one skill.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnerMessage {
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
    Image(ImageBlock),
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

/// An image by the id its upload answered; what else is known of it is read from the store.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ImageBlock {
    attachment_id: Ulid,
}

/// `POST /api/v1/personas/{persona}/conversations/{id}/messages`: the owner's message,
/// acknowledged once the conversation has recorded it; never waits for the reply.
pub(super) async fn send(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw_id: Params<(String, String)>,
    raw: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    owner(caller)?;
    let (persona, raw_id) = params(raw_id)?;
    let chat = chat(&state, &persona)?;
    let request: OwnerMessage = object(raw, NO_OWN_LIMIT)?;
    let id = chat.reachable(raw_id).await?;
    chat.service.routable_handle(id).await?;
    not_paused(&state, &chat.persona).await?;
    let mode = parse_mode(request.mode.as_deref())?;
    let content = owner_content(request.content)?;
    known_images(&chat, id, &content).await?;
    let names_a_file = content.iter().any(|block| {
        matches!(block, ContentBlock::Text { text } if text.contains(crate::persona_files::FOLDER))
    });
    let _files = match (names_a_file, conversations(&state)) {
        (true, Ok(served)) => Some(served.attached.lock().await),
        _ => None,
    };
    let command = build_command(
        id,
        PostMessageRequest {
            answer: None,
            target_actor_id: ROOT_ACTOR_ID.into(),
            mode: None,
            content,
        },
        mode,
    );
    Ok(json(chat.service.send(command).await))
}

/// Refuses, as unknown, an image this very conversation does not hold. The harness checks it again
/// when it accepts the message, but as a malformed one; here it is `404` like its other routes.
async fn known_images(chat: &Chat, id: Ulid, content: &[ContentBlock]) -> Result<(), Refusal> {
    let ids: Vec<String> = content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Image(image) => Some(image.attachment_id.clone()),
            _ => None,
        })
        .collect();
    if ids.is_empty() {
        return Ok(());
    }
    let Some(store) = chat.service.attachments() else {
        return Err(ServerError::AttachmentStore.into());
    };
    tokio::task::spawn_blocking(move || store.meta(&id.to_string(), &ids))
        .await
        .unwrap_or_else(|error| Err(AttachmentError::Db(error.to_string())))
        .map(drop)
        .map_err(|error| image_problem(error).into())
}

/// The owner's blocks: each text passes through [`OwnerText`], the only form the owner's words
/// take in this crate, and at most one skill is named. Anything else (tool blocks) is refused
/// before the conversation sees it.
fn owner_content(blocks: Vec<OwnerBlock>) -> Result<Vec<ContentBlock>, ServerError> {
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
            OwnerBlock::Image(ImageBlock { attachment_id }) => {
                content.push(ContentBlock::Image(ImageRef {
                    attachment_id: attachment_id.to_string(),
                    media_type: String::new(),
                    name: String::new(),
                    size: 0,
                    width: 0,
                    height: 0,
                }));
            }
        }
    }
    if !content
        .iter()
        .any(|b| matches!(b, ContentBlock::Text { .. } | ContentBlock::Image(_)))
    {
        return Err(ServerError::MalformedBody(
            "a message needs text or an image".into(),
        ));
    }
    Ok(content)
}

/// `POST /api/v1/personas/{persona}/conversations/{id}/stop`: ends the conversation, as
/// `nav web`'s stop button; it is resumed with `POST .../conversations` `{"resume"}`.
pub(super) async fn stop(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw: Params<(String, String)>,
    request: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    owner(caller)?;
    let (persona, raw) = params(raw)?;
    let chat = chat(&state, &persona)?;
    empty_body(request)?;
    Ok(json(
        async {
            let id = chat.reachable(raw).await?;
            chat.service.close_session(id).await?;
            Ok(withnav_client_api::protocol::StopResponse {
                accepted: true,
                actor_state: "stopped".into(),
            })
        }
        .await,
    ))
}

/// `POST /api/v1/personas/{persona}/conversations/{id}/model` body: exactly one of a model alias or a variant
/// (`null` clears it).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelChoice {
    #[serde(default)]
    model: Option<String>,
    #[serde(default, deserialize_with = "present_or_null")]
    variant: Option<Option<String>>,
    /// The owner accepts that another model than the persona's only one reads the conversation.
    #[serde(default)]
    other_reader_confirmed: bool,
}

/// Refuses, until the owner confirms it, a model other than the one a persona keeps to.
fn other_reader(chat: &Chat, model: &str) -> Option<Response> {
    let host = chat.service.host();
    let only = host.only_model.as_deref()?;
    (only != model).then(|| {
        problem::problem(
            StatusCode::CONFLICT,
            "other_reader",
            vec![assistant_api::web::Diagnostic {
                code: "other_reader".to_owned(),
                path: "/model".to_owned(),
                step_id: None,
                message: format!(
                    "Ce persona n’utilise que {only}. Avec {model}, cet autre modèle lira la conversation."
                ),
            }],
        )
    })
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

/// `POST /api/v1/personas/{persona}/conversations/{id}/model`: switches the conversation's
/// model or variant through the same session operation as `nav`'s `/model` and `/variant`; the
/// answer is that operation's outcome (`ok: false` with `error` when it was refused).
pub(super) async fn select_model(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw_id: Params<(String, String)>,
    raw: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    owner(caller)?;
    let (persona, raw_id) = params(raw_id)?;
    let chat = chat(&state, &persona)?;
    let choice: ModelChoice = object(raw, NO_OWN_LIMIT)?;
    let (name, argument) = match (&choice.model, &choice.variant) {
        (Some(model), None) => ("model", model.as_str()),
        (None, Some(Some(variant))) => ("variant", variant.as_str()),
        (None, Some(None)) => ("variant", withnav_harness::session::CLEAR_WORD),
        _ => {
            return Err(
                ServerError::MalformedBody("give exactly one of model or variant".into()).into(),
            );
        }
    };
    if name == "model"
        && !choice.other_reader_confirmed
        && let Some(refused) = other_reader(&chat, argument)
    {
        return Err(refused.into());
    }
    let outcome = async {
        let argument = selection_word(argument)?;
        let id = chat.reachable(raw_id).await?;
        if name == "model" && choice.other_reader_confirmed {
            chat.service.confirm_reader(id, argument)?;
        }
        chat.service.run_command(id, name, argument).await
    }
    .await;
    Ok(match outcome {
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
    })
}

/// What the owner answers to the question a conversation waits on.
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Reply {
    Permission(AnswerPermissionRequest),
    Choice(ChoiceReply),
    Secret(SecretReply),
    Ignore(NoFields),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SecretReply {
    value: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChoiceReply {
    selected: Vec<usize>,
    #[serde(default)]
    custom: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct NoFields {}

/// `POST /api/v1/personas/{persona}/conversations/{id}/questions/{question_id}`: the owner's
/// answer to a question, named by a `permission.requested`'s `request_id` or an `agent.yield`'s
/// `question_call_id`. It is taken from a paused persona too: a pause cuts no turn.
pub(super) async fn answer_question(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw_ids: Params<(String, String, String)>,
    raw: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    owner(caller)?;
    let (persona, raw_id, question) = params(raw_ids)?;
    let chat = chat(&state, &persona)?;
    let id = chat.reachable(raw_id).await?;
    Ok(match object(raw, NO_OWN_LIMIT)? {
        Reply::Permission(answer) => decide(&chat, id, &question, answer).await?,
        Reply::Choice(ChoiceReply { selected, custom }) => {
            chat.service.answering_handle(id).await?;
            let answer = PostMessageRequest {
                answer: Some(AskAnswer {
                    question_call_id: question,
                    selected,
                    custom,
                }),
                target_actor_id: ROOT_ACTOR_ID.into(),
                mode: None,
                content: Vec::new(),
            };
            let command = build_command(id, answer, DeliveryMode::NextTurn);
            json(chat.service.send(command).await)
        }
        Reply::Secret(SecretReply { value }) => {
            let Some(config_dir) = state.config_dir.as_deref() else {
                return Err(problem::internal().into());
            };
            chat.service.answering_handle(id).await?;
            match secret_requests::answer(&chat.service, config_dir, id, &question, &value).await {
                Ok(()) => {
                    super::admin::secrets_in_service(&state).await;
                    Json(serde_json::json!({ "accepted": true })).into_response()
                }
                Err(error) => session_problem(error),
            }
        }
        Reply::Ignore(NoFields {}) => match chat.service.ignore_question(id, &question).await {
            Ok(()) => Json(serde_json::json!({ "accepted": true })).into_response(),
            Err(error) => session_problem(error),
        },
    })
}

/// The owner's decision on a permission request, as `nav`'s. What one card may allow for good is
/// the persona's gate's to say, when the request is raised (`grants.rs`).
async fn decide(
    chat: &Chat,
    id: Ulid,
    question: &str,
    request: AnswerPermissionRequest,
) -> Result<Response, Refusal> {
    let Ok(request_id) = question.parse::<Ulid>() else {
        return Err(ServerError::PermissionStale.into());
    };
    let answer = captain_answer(request.decision, request.message)?;
    let answered = chat
        .service
        .answer_permission_bound(id, request_id, answer, request.call_digest, request.turn_id)
        .await;
    Ok(match answered {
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
    })
}

/// `GET /api/v1/personas/{persona}/conversations/{id}/events`: the conversation's events as
/// `nav` streams them (`id:` = event `seq`, `Last-Event-ID` resumes, `resync` for a rejected
/// cursor). An absent or unreadable `Last-Event-ID` replays everything; it is never read as `0`.
/// The stream ends once the browser's session is revoked or expires.
pub(super) async fn events(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    raw: Params<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, Refusal> {
    let (persona, raw) = params(raw)?;
    let chat = chat(&state, &persona)?;
    let cursor = withnav_session_http::sse::parse_last_event_id(&headers);
    let subscription = async {
        let id = chat.reachable(raw).await?;
        chat.service.subscribe(id, cursor).await
    }
    .await;
    Ok(match subscription {
        Ok(subscription) => {
            let stream =
                withnav_session_http::sse::sse_from_subscription(subscription).into_response();
            super::devices::until_revoked(&state, caller, &headers, stream)
        }
        Err(error) => session_problem(error),
    })
}

/// `GET /api/v1/personas/{persona}/conversations/{id}/skills`: the skills a message may name.
pub(super) async fn skills(
    State(state): State<HostState>,
    raw: Params<(String, String)>,
) -> Result<Response, Refusal> {
    let (persona, raw) = params(raw)?;
    let chat = chat(&state, &persona)?;
    Ok(json(
        async {
            let id = chat.reachable(raw).await?;
            chat.service.skills(id).await
        }
        .await,
    ))
}

/// `GET /api/v1/personas/{persona}/conversations/{id}/context`: the estimate of the next
/// request's context.
pub(super) async fn context(
    State(state): State<HostState>,
    raw: Params<(String, String)>,
) -> Result<Response, Refusal> {
    let (persona, raw) = params(raw)?;
    let chat = chat(&state, &persona)?;
    Ok(json(
        async {
            let id = chat.reachable(raw).await?;
            chat.service.context(id).await
        }
        .await,
    ))
}
