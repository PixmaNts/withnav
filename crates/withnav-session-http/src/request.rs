//! Requests of the session routes: their bodies, the server-assigned sender and the command a
//! posted message becomes.

use std::time::SystemTime;

use serde::Deserialize;
use ulid::Ulid;
use withnav_harness::bus::command::{Command, ContentBlock, DeliveryMode};
use withnav_harness::error::ServerError;

/// Distinguishes an omitted field (`None`, by `serde(default)`) from an
/// explicit `null` (`Some(None)`).
pub fn present_or_null<'de, D>(d: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(d).map(Some)
}

/// Frozen create-session request.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateSessionRequest {
    pub workspace: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub editor: Option<bool>,
    /// The primary agent a new session runs as (`build` when absent). A
    /// resumed session keeps the agent it was stored with.
    #[serde(default)]
    pub agent: Option<String>,
    /// The model variant to start on: a string is the exact name of a
    /// variant the alias offers, `null` means no variant, and an omitted
    /// field means the alias's default variant.
    #[serde(default, deserialize_with = "present_or_null")]
    pub variant: Option<Option<String>>,
    /// Optional id of a past conversation to resume (same id returned; the
    /// conversation continues with its stored events and transcript).
    #[serde(default)]
    pub resume: Option<String>,
}

/// `POST /v1/sessions/:id/messages` request. The server — never
/// the client — assigns `source_actor_id` (`user:http`), so the wire carries
/// no impersonatable sender field.
#[derive(Debug, Deserialize)]
pub struct PostMessageRequest {
    #[serde(default)]
    pub answer: Option<withnav_harness::tools::control::AskAnswer>,
    pub target_actor_id: String,
    #[serde(default)]
    pub mode: Option<String>,
    pub content: Vec<ContentBlock>,
}

/// The server-assigned sender for HTTP-submitted messages: clients can never
/// impersonate another actor by choosing it themselves.
pub const HTTP_USER_ACTOR_ID: &str = "user:http";

/// A session id from a path: anything that is not a ULID names no session.
pub fn parse_session_id(id: String) -> Result<Ulid, ServerError> {
    id.parse().map_err(|_| ServerError::SessionNotFound(id))
}

/// Builds the Command for a posted message with a server-assigned sender.
pub fn build_command(session_id: Ulid, request: PostMessageRequest, mode: DeliveryMode) -> Command {
    Command {
        command_id: Ulid::generate(),
        session_id,
        source_actor_id: HTTP_USER_ACTOR_ID.to_string(),
        target_actor_id: request.target_actor_id,
        mode,
        content: {
            let mut content = request.content;
            if let Some(answer) = request.answer {
                content.push(ContentBlock::AskAnswer { answer });
            }
            content
        },
        created_at: SystemTime::now(),
    }
}

/// A message's delivery mode: `next-turn` when omitted.
pub fn parse_mode(mode: Option<&str>) -> Result<DeliveryMode, ServerError> {
    match mode.unwrap_or("next-turn") {
        "next-turn" => Ok(DeliveryMode::NextTurn),
        "steer" => Ok(DeliveryMode::Steer),
        "interrupt" => Ok(DeliveryMode::Interrupt),
        other => Err(ServerError::MalformedBody(format!("unknown mode: {other}"))),
    }
}
