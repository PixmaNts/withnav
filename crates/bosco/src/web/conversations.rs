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
use std::sync::Arc;

use axum::extract::{FromRequestParts, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use bosco_core::api::web::Diagnostic;
use serde::{Deserialize, Serialize};
use serde_json::json;
use ulid::Ulid;
use withnav_client_api::attachment::ImageRef;
use withnav_harness::bus::command::{ContentBlock, DeliveryMode};
use withnav_harness::bus::event::ROOT_ACTOR_ID;
use withnav_harness::error::ServerError;
use withnav_harness::session::attachments::AttachmentStore;
use withnav_harness::session::{AnswerOutcome, Service, VariantChoice};
use withnav_harness::tools::control::AskAnswer;
use withnav_session_http::create::{SessionStart, create_session};
use withnav_session_http::permission::{AnswerPermissionRequest, captain_answer};
use withnav_session_http::request::{
    PostMessageRequest, build_command, parse_mode, parse_session_id, present_or_null,
};

use super::problem::{self, Refusal};
use super::request::{
    ByOwner, Empty, Object, PathOf, QueryOf, engine_read, off_runtime, to_the_end,
};
use super::{Caller, HostState};
use crate::persona_editor::PersonaEditor;
use crate::persona_host::{HostCore, OwnerText, PersonaHost};
use crate::personas::{Definition, Persona};
use crate::secret_requests;

/// The personas this host serves, each with its session service and the one workspace its
/// conversations run in, and the editor of their definitions.
#[derive(Clone)]
pub struct Conversations {
    pub(super) host: Arc<HostCore>,
    pub(super) editor: PersonaEditor,
    /// The files each conversation stored since this host started, by their path: the only ones
    /// the page may remove. Held while one is removed and while a message that names one is
    /// accepted, so a file is never removed under a message.
    pub(super) attached: Arc<tokio::sync::Mutex<AttachedFiles>>,
    /// Where the owner agreed to write attached files outside Bosco's own folders.
    pub(super) outside_confirmed: Arc<std::sync::Mutex<super::ConfirmedFolders>>,
    pub(super) limits: ConversationLimits,
    pub(super) searches: Arc<tokio::sync::Semaphore>,
    pub(super) uploads: Arc<tokio::sync::Semaphore>,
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
}

impl Conversations {
    /// The apps of the host these conversations run on.
    pub(super) fn apps(&self) -> Arc<crate::apps::Apps> {
        Arc::clone(&self.host.apps)
    }

    /// The conversational personas `host` serves, as they are at each request.
    pub fn from_host(host: &PersonaHost) -> Self {
        Self {
            host: host.core().clone(),
            editor: host.editor(),
            attached: Default::default(),
            outside_confirmed: Default::default(),
            limits: ConversationLimits::default(),
            searches: Arc::new(tokio::sync::Semaphore::new(0)),
            uploads: Arc::new(tokio::sync::Semaphore::new(0)),
        }
        .with_limits(ConversationLimits::default())
    }

    /// These conversations under other limits.
    pub fn with_limits(mut self, limits: ConversationLimits) -> Self {
        self.limits = limits;
        self.searches = Arc::new(tokio::sync::Semaphore::new(limits.searches));
        self.uploads = Arc::new(tokio::sync::Semaphore::new(limits.uploads));
        self
    }

    /// A place among `places`, waited for as long as the limits say; `None` when none came free.
    pub(super) async fn place(
        &self,
        places: &Arc<tokio::sync::Semaphore>,
    ) -> Option<tokio::sync::OwnedSemaphorePermit> {
        let place = Arc::clone(places).acquire_owned();
        tokio::time::timeout(self.limits.wait, place)
            .await
            .ok()?
            .ok()
    }

    /// The served persona whose id is `id`; mail extraction, the `bosco` alias and a
    /// persona this host does not serve are unknown.
    fn chat(&self, id: &str) -> Option<Chat> {
        let persona = self.host.live.current().persona(id)?.clone();
        Some(Chat {
            service: self.host.service(&persona)?,
            workspace: self.host.root(&persona)?,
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

    /// Where the images of its conversations are kept.
    pub(super) fn attachments(&self) -> Result<Arc<AttachmentStore>, ServerError> {
        self.service
            .attachments()
            .ok_or(ServerError::AttachmentStore)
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
impl FromRequestParts<HostState> for Arc<HostCore> {
    type Rejection = Refusal;

    async fn from_request_parts(_: &mut Parts, state: &HostState) -> Result<Self, Refusal> {
        Ok(Arc::clone(&conversations(state)?.host))
    }
}

#[derive(Deserialize)]
struct InPath {
    persona: String,
}

#[derive(Deserialize)]
struct ConversationInPath {
    id: String,
}

/// The persona the path names, among those served; any other is `404 not_found`.
impl FromRequestParts<HostState> for Chat {
    type Rejection = Refusal;

    async fn from_request_parts(parts: &mut Parts, state: &HostState) -> Result<Self, Refusal> {
        let PathOf(InPath { persona }) = PathOf::from_request_parts(parts, state).await?;
        let chat = conversations(state)?.chat(&persona);
        chat.ok_or_else(|| problem::not_found().into())
    }
}

/// A conversation the path names, one of its persona's own.
pub(super) struct Conversation {
    pub(super) chat: Chat,
    pub(super) id: Ulid,
}

impl FromRequestParts<HostState> for Conversation {
    type Rejection = Refusal;

    async fn from_request_parts(parts: &mut Parts, state: &HostState) -> Result<Self, Refusal> {
        let chat = Chat::from_request_parts(parts, state).await?;
        let PathOf(ConversationInPath { id }) = PathOf::from_request_parts(parts, state).await?;
        let id = chat.reachable(id).await?;
        Ok(Self { chat, id })
    }
}

/// A served persona and the editor of its definition.
pub(super) struct Served {
    pub(super) persona: Persona,
    pub(super) editor: PersonaEditor,
}

impl Served {
    pub(super) fn of(state: &HostState, persona: &str) -> Result<Self, Refusal> {
        let conversations = conversations(state)?;
        let chat = conversations.chat(persona).ok_or_else(problem::not_found)?;
        Ok(Self {
            persona: chat.persona,
            editor: conversations.editor.clone(),
        })
    }
}

impl FromRequestParts<HostState> for Served {
    type Rejection = Refusal;

    async fn from_request_parts(parts: &mut Parts, state: &HostState) -> Result<Self, Refusal> {
        let PathOf(InPath { persona }) = PathOf::from_request_parts(parts, state).await?;
        Self::of(state, &persona)
    }
}

/// Refuses new work for a persona the owner paused, with the reason: the engine starts nothing
/// for it either.
async fn not_paused(state: &HostState, persona: &Persona) -> Result<(), Refusal> {
    let paused = engine_read(state.engine.clone(), |engine| engine.paused_personas()).await?;
    if !paused.contains(persona.id()) {
        return Ok(());
    }
    let why = crate::persona_lifecycle::PAUSED.to_owned();
    Err(problem::issue(StatusCode::CONFLICT, "persona_paused", why).into())
}

/// A session failure as a problem. Client mistakes carry their message; server faults are
/// logged and answer `500 internal` without detail.
pub(super) fn session_problem(error: ServerError) -> Response {
    if let ServerError::SessionNotFound(_) | ServerError::ChildReadOnly = error {
        return problem::not_found();
    }
    let Some((status, code)) = mistake(&error) else {
        tracing::error!(%error, "conversation operation failed");
        return problem::internal();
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
        vec![bosco_core::api::web::Diagnostic {
            code: code.to_owned(),
            path,
            step_id: None,
            message: error.to_string(),
        }],
    )
}

/// The status and code of a client's mistake; `None` for a server's fault.
fn mistake(error: &ServerError) -> Option<(StatusCode, &'static str)> {
    Some(match error {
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
        _ => return None,
    })
}

/// The personas the owner can talk to here, in roster order, each with its displayed name when it
/// has one and `paused` while it is.
pub(super) async fn personas(State(state): State<HostState>) -> Result<impl IntoResponse, Refusal> {
    let conversations = conversations(&state)?;
    #[derive(Serialize)]
    struct Listed<'a> {
        id: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        name: Option<&'a str>,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        paused: bool,
    }
    let paused = engine_read(state.engine.clone(), |engine| engine.paused_personas()).await?;
    let live = conversations.host.live.current();
    let served = conversations.chats();
    let personas: Vec<_> = served
        .iter()
        .filter_map(|chat| {
            let definition = live.definition(&chat.persona)?;
            Some(Listed {
                id: chat.persona.id(),
                name: definition.header.name.as_deref(),
                paused: paused.contains(chat.persona.id()),
            })
        })
        .collect();
    Ok(Json(json!({ "personas": personas })))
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

/// What `definition` grants: its native tools, its tools of an MCP server, its whole servers.
fn granted<'d>(definition: &'d Definition, service: &Service) -> Vec<GrantedTool<'d>> {
    let status = service.mcp_status();
    let state_of = |id: &str| {
        let server = status.servers.iter().find(|server| server.server_id == id);
        Some(server.map_or_else(|| "not_declared".to_owned(), |server| server.state.clone()))
    };
    let native = definition.tools.iter().map(|name| GrantedTool {
        name: name.clone(),
        kind: "native",
        server: None,
        tool: None,
        server_state: None,
    });
    let mcp = definition.header.mcp.iter().map(|grant| GrantedTool {
        name: grant.wire(),
        kind: "mcp",
        server: Some(&grant.server),
        tool: Some(&grant.tool),
        server_state: state_of(&grant.server),
    });
    let servers = definition
        .header
        .mcp_servers
        .iter()
        .map(|server| GrantedTool {
            name: format!("mcp__{server}"),
            kind: "mcp_server",
            server: Some(server),
            tool: None,
            server_state: state_of(server),
        });
    native.chain(mcp).chain(servers).collect()
}

/// `?conversation=<id>`: the conversation whose live offer is shown with the grants.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ToolsQuery {
    conversation: Option<String>,
}

/// The tools the persona is granted, read from its definition and its service's MCP status, and
/// for one of its conversations what that conversation's model is offered now: `live` with its
/// `advertised` names while it runs, `advertised: null` once it is stopped. Informational only:
/// neither list authorizes a call. No conversation is read beyond its summary, woken or resumed.
pub(super) async fn tools(
    host: Arc<HostCore>,
    chat: Chat,
    QueryOf(query): QueryOf<ToolsQuery>,
) -> Result<impl IntoResponse, Refusal> {
    let conversation = match query.conversation {
        None => serde_json::Value::Null,
        Some(raw) => {
            let id = chat.reachable(raw).await?;
            let advertised = chat.service.advertised_tools(id);
            json!({
                "id": id.to_string(),
                "live": advertised.is_some(),
                "advertised": advertised,
            })
        }
    };
    let roster = host.live.current();
    let definition = roster.definition(&chat.persona);
    let definition = definition.ok_or_else(problem::not_found)?;
    Ok(Json(json!({
        "persona": chat.persona.id(),
        "root": chat.workspace,
        "tools": granted(definition, &chat.service),
        "conversation": conversation,
    })))
}

/// The workflow tools the persona's model receives in a conversation started now, read from the
/// engine's approved workflows: its pinned workflows as direct tools, then `workflow_search` and
/// `workflow_call`; an empty list when it may call no workflow. The persona's definition does not
/// list them, so `.../tools` never shows them. Informational only: each call is checked again
/// against the engine's execute grant. Reads no conversation and starts no turn.
pub(super) async fn workflow_tools(
    _: ByOwner,
    State(state): State<HostState>,
    chat: Chat,
) -> Result<impl IntoResponse, Refusal> {
    let id = chat.persona.id().to_owned();
    let callable = engine_read(state.engine, move |engine| engine.callable_workflows(&id)).await?;
    Ok(Json(json!({
        "persona": chat.persona.id(),
        "tools": crate::workflow_tools::offered(&callable),
    })))
}

/// The catalogue a conversation can choose from.
pub(super) async fn models(chat: Chat) -> Result<impl IntoResponse, Refusal> {
    let models = withnav_session_http::catalog::list_models(&chat.service, &chat.workspace);
    Ok(Json(models.await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NoQuery {}

/// The root conversations, newest activity first.
pub(super) async fn list(chat: Chat, _: QueryOf<NoQuery>) -> Result<impl IntoResponse, Refusal> {
    let workspace = chat.workspace_text()?;
    let listing = withnav_session_http::listing::list_sessions(&chat.service, workspace);
    let mut body = listing.await?;
    body.sessions.retain(|row| row.parent_session_id.is_none());
    Ok(Json(body))
}

/// A new conversation's selection, or the id to resume.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateConversation {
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

/// The session a request asks for: the resume of one of the persona's own, or a new one.
async fn start_of(
    state: &HostState,
    chat: &Chat,
    request: CreateConversation,
) -> Result<SessionStart, Refusal> {
    let mut start = SessionStart {
        workspace: chat.workspace.clone(),
        model: None,
        editor: false,
        agent: None,
        variant: VariantChoice::Default,
        resume: None,
    };
    if let Some(resume) = request.resume {
        if request.model.is_some() || request.variant.is_some() {
            let why = "resume accepts only resume; the saved selection is retained";
            return Err(ServerError::MalformedBody(why.into()).into());
        }
        start.resume = Some(chat.reachable(resume).await?);
        return Ok(start);
    }
    not_paused(state, &chat.persona).await?;
    if let Some(model) = &request.model
        && !request.other_reader_confirmed
    {
        one_reader(chat, model)?;
    }
    start.model = request.model;
    start.agent = Some(chat.persona.id().to_owned());
    start.variant = match request.variant {
        None => VariantChoice::Default,
        Some(None) => VariantChoice::Clear,
        Some(Some(name)) => VariantChoice::Exact(name),
    };
    Ok(start)
}

/// A new conversation with the persona, or the resume of one of its own.
pub(super) async fn create(
    _: ByOwner,
    State(state): State<HostState>,
    chat: Chat,
    Object(request): Object<CreateConversation>,
) -> Result<impl IntoResponse, Refusal> {
    let confirmed = request.other_reader_confirmed;
    let start = start_of(&state, &chat, request).await?;
    let confirmed = start.model.clone().filter(|_| confirmed);
    let created = create_session(&chat.service, start).await?;
    if let Some(model) = confirmed
        && let Some(id) = serde_json::to_value(&created)
            .ok()
            .and_then(|body| parse_session_id(body["session_id"].as_str()?.to_owned()).ok())
    {
        chat.service.confirm_reader(id, &model)?;
    }
    Ok(Json(created))
}

/// The conversation's state and selection.
pub(super) async fn get(
    Conversation { chat, id }: Conversation,
) -> Result<impl IntoResponse, Refusal> {
    Ok(Json(chat.service.session_summary(id).await?))
}

/// Stops and deletes it with its children; `204`.
pub(super) async fn delete(
    _: ByOwner,
    Conversation { chat, id }: Conversation,
    _: Empty,
) -> Result<StatusCode, Refusal> {
    to_the_end(async move {
        chat.service.delete(id).await?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `nav`'s message without a target, which is always the conversation's root agent. Content is
/// text, images already uploaded to this conversation and at most one skill.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OwnerMessage {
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

/// The owner's message, acknowledged once the conversation has recorded it; never waits for the
/// reply.
pub(super) async fn send(
    _: ByOwner,
    State(state): State<HostState>,
    Conversation { chat, id }: Conversation,
    Object(request): Object<OwnerMessage>,
) -> Result<impl IntoResponse, Refusal> {
    chat.service.routable_handle(id).await?;
    not_paused(&state, &chat.persona).await?;
    let mode = parse_mode(request.mode.as_deref())?;
    let content = owner_content(request.content)?;
    known_images(&chat, id, &content).await?;
    let names_a_file = content.iter().any(|block| {
        matches!(block, ContentBlock::Text { text } if text.contains(crate::persona_files::FOLDER))
    });
    let _files = match names_a_file {
        true => Some(conversations(&state)?.attached.lock().await),
        false => None,
    };
    let message = PostMessageRequest {
        answer: None,
        target_actor_id: ROOT_ACTOR_ID.into(),
        mode: None,
        content,
    };
    let command = build_command(id, message, mode);
    Ok(Json(chat.service.send(command).await?))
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
    let store = chat.attachments()?;
    off_runtime(move || store.meta(&id.to_string(), &ids)).await??;
    Ok(())
}

/// The owner's blocks: each text passes through [`OwnerText`], the only form the owner's words
/// take in this crate, and at most one skill is named. Anything else (tool blocks) is refused
/// before the conversation sees it.
fn owner_content(blocks: Vec<OwnerBlock>) -> Result<Vec<ContentBlock>, ServerError> {
    let mut content = Vec::with_capacity(blocks.len());
    let mut skills = 0;
    for block in blocks {
        content.push(match block {
            OwnerBlock::Text(TextBlock { text }) => {
                let text = OwnerText::authenticated(text);
                ContentBlock::Text {
                    text: text.as_str().to_owned(),
                }
            }
            OwnerBlock::Skill(SkillBlock { name }) => {
                skills += 1;
                if skills > 1 {
                    let why = "at most one skill per message";
                    return Err(ServerError::MalformedBody(why.into()));
                }
                ContentBlock::Skill { name }
            }
            OwnerBlock::Image(ImageBlock { attachment_id }) => ContentBlock::Image(ImageRef {
                attachment_id: attachment_id.to_string(),
                media_type: String::new(),
                name: String::new(),
                size: 0,
                width: 0,
                height: 0,
            }),
        });
    }
    if !content
        .iter()
        .any(|b| matches!(b, ContentBlock::Text { .. } | ContentBlock::Image(_)))
    {
        let why = "a message needs text or an image";
        return Err(ServerError::MalformedBody(why.into()));
    }
    Ok(content)
}

/// Ends the conversation, as `nav web`'s stop button; it is resumed with
/// `POST .../conversations` `{"resume"}`.
pub(super) async fn stop(
    _: ByOwner,
    Conversation { chat, id }: Conversation,
    _: Empty,
) -> Result<impl IntoResponse, Refusal> {
    chat.service.close_session(id).await?;
    Ok(Json(withnav_client_api::protocol::StopResponse {
        accepted: true,
        actor_state: "stopped".into(),
    }))
}

/// Exactly one of a model alias or a variant (`null` clears it).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ModelChoice {
    #[serde(default)]
    model: Option<String>,
    #[serde(default, deserialize_with = "present_or_null")]
    variant: Option<Option<String>>,
    /// The owner accepts that another model than the persona's only one reads the conversation.
    #[serde(default)]
    other_reader_confirmed: bool,
}

/// Refuses, until the owner confirms it, a model other than the one a persona keeps to.
fn one_reader(chat: &Chat, model: &str) -> Result<(), Refusal> {
    let host = chat.service.host();
    let Some(only) = host.only_model.as_deref().filter(|only| *only != model) else {
        return Ok(());
    };
    let message = format!(
        "Ce persona n’utilise que {only}. Avec {model}, cet autre modèle lira la conversation."
    );
    Err(refused_choice("other_reader", "/model", message))
}

/// `409` naming the field of the selection that was refused.
fn refused_choice(code: &str, path: &str, message: String) -> Refusal {
    let why = Diagnostic {
        code: code.to_owned(),
        path: path.to_owned(),
        step_id: None,
        message,
    };
    problem::problem(StatusCode::CONFLICT, code, vec![why]).into()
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

/// Switches the conversation's model or variant through the same session operation as `nav`'s
/// `/model` and `/variant`; the answer is that operation's outcome.
pub(super) async fn select_model(
    _: ByOwner,
    Conversation { chat, id }: Conversation,
    Object(choice): Object<ModelChoice>,
) -> Result<impl IntoResponse, Refusal> {
    let (name, argument) = match (&choice.model, &choice.variant) {
        (Some(model), None) => ("model", model.as_str()),
        (None, Some(Some(variant))) => ("variant", variant.as_str()),
        (None, Some(None)) => ("variant", withnav_harness::session::CLEAR_WORD),
        _ => {
            let why = "give exactly one of model or variant";
            return Err(ServerError::MalformedBody(why.into()).into());
        }
    };
    if name == "model" && !choice.other_reader_confirmed {
        one_reader(&chat, argument)?;
    }
    let argument = selection_word(argument)?;
    if name == "model" && choice.other_reader_confirmed {
        chat.service.confirm_reader(id, argument)?;
    }
    let outcome = chat.service.run_command(id, name, argument).await?;
    if outcome.ok {
        return Ok(Json(outcome));
    }
    // The shared operation refused the choice and published its `command.result`; the owner's
    // request did not change the conversation, which is a conflict with its state.
    let why = outcome.error;
    let why = why.unwrap_or_else(|| "the selection was refused".to_owned());
    Err(refused_choice(
        "selection_refused",
        &format!("/{name}"),
        why,
    ))
}

/// What the owner answers to the question a conversation waits on.
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum Reply {
    Permission(AnswerPermissionRequest),
    Choice(ChoiceReply),
    Secret(SecretReply),
    Ignore(NoFields),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SecretReply {
    value: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ChoiceReply {
    selected: Vec<usize>,
    #[serde(default)]
    custom: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NoFields {}

#[derive(Deserialize)]
pub(super) struct Asked {
    question_id: String,
}

fn accepted() -> Response {
    Json(json!({ "accepted": true })).into_response()
}

/// The owner's answer to a question, named by a `permission.requested`'s `request_id` or an
/// `agent.yield`'s `question_call_id`. It is taken from a paused persona too: a pause cuts no
/// turn.
pub(super) async fn answer_question(
    _: ByOwner,
    State(state): State<HostState>,
    Conversation { chat, id }: Conversation,
    PathOf(Asked { question_id }): PathOf<Asked>,
    Object(reply): Object<Reply>,
) -> Result<Response, Refusal> {
    match reply {
        Reply::Permission(answer) => decide(&chat, id, &question_id, answer).await,
        Reply::Choice(ChoiceReply { selected, custom }) => {
            chat.service.answering_handle(id).await?;
            let answer = PostMessageRequest {
                answer: Some(AskAnswer {
                    question_call_id: question_id,
                    selected,
                    custom,
                }),
                target_actor_id: ROOT_ACTOR_ID.into(),
                mode: None,
                content: Vec::new(),
            };
            let command = build_command(id, answer, DeliveryMode::NextTurn);
            Ok(Json(chat.service.send(command).await?).into_response())
        }
        Reply::Secret(SecretReply { value }) => {
            let config_dir = state.config_dir.as_deref();
            let config_dir = config_dir.ok_or_else(problem::internal)?;
            chat.service.answering_handle(id).await?;
            secret_requests::answer(&chat.service, config_dir, id, &question_id, &value).await?;
            super::admin::secrets_in_service(&state).await;
            Ok(accepted())
        }
        Reply::Ignore(NoFields {}) => {
            chat.service.ignore_question(id, &question_id).await?;
            Ok(accepted())
        }
    }
}

/// The owner's decision on a permission request, as `nav`'s. What one question may allow for good is
/// the persona's gate's to say, when the request is raised (`grants.rs`).
async fn decide(
    chat: &Chat,
    id: Ulid,
    question: &str,
    request: AnswerPermissionRequest,
) -> Result<Response, Refusal> {
    let request_id = question.parse::<Ulid>();
    let request_id = request_id.map_err(|_| ServerError::PermissionStale)?;
    let answer = captain_answer(request.decision, request.message)?;
    let answered = chat
        .service
        .answer_permission_bound(id, request_id, answer, request.call_digest, request.turn_id)
        .await;
    match answered? {
        AnswerOutcome::Accepted => Ok(accepted()),
        AnswerOutcome::Held => Ok(Json(json!({ "accepted": true, "held": true })).into_response()),
        // The review allowed the call before this answer: it already started, and the answer
        // never implies that it was undone.
        AnswerOutcome::AlreadyStarted => {
            Err(problem::conflict("permission_already_started").into())
        }
    }
}

/// The conversation's events as `nav` streams them (`id:` = event `seq`, `Last-Event-ID` resumes,
/// `resync` for a rejected cursor). An absent or unreadable `Last-Event-ID` replays everything; it
/// is never read as `0`. The stream ends once the browser's session is revoked or expires.
pub(super) async fn events(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    Conversation { chat, id }: Conversation,
    headers: HeaderMap,
) -> Result<Response, Refusal> {
    let cursor = withnav_session_http::sse::parse_last_event_id(&headers);
    let subscription = chat.service.subscribe(id, cursor).await?;
    let stream = withnav_session_http::sse::sse_from_subscription(subscription).into_response();
    Ok(super::devices::until_revoked(
        &state, caller, &headers, stream,
    ))
}

/// The skills a message may name.
pub(super) async fn skills(
    Conversation { chat, id }: Conversation,
) -> Result<impl IntoResponse, Refusal> {
    Ok(Json(chat.service.skills(id).await?))
}

/// The estimate of the next request's context.
pub(super) async fn context(
    Conversation { chat, id }: Conversation,
) -> Result<impl IntoResponse, Refusal> {
    Ok(Json(chat.service.context(id).await?))
}
