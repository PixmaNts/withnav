//! Creating a session, or resuming a stored one under its own id.

use std::path::PathBuf;

use ulid::Ulid;
use withnav_client_api::protocol::CreateSessionResponse;
use withnav_harness::bus::event::ROOT_ACTOR_ID;
use withnav_harness::error::ServerError;
use withnav_harness::session::{Service, VariantChoice};

use crate::request::CreateSessionRequest;

/// A validated session start: a new session with its selection, or the resume of `resume`.
#[derive(Debug)]
pub struct SessionStart {
    pub workspace: PathBuf,
    pub model: Option<String>,
    pub editor: bool,
    /// The primary agent a new session runs as; a resumed one keeps its stored agent.
    pub agent: Option<String>,
    pub variant: VariantChoice,
    pub resume: Option<Ulid>,
}

impl CreateSessionRequest {
    /// Validates the request in a fixed order: a resume id that is not a session id is
    /// `SessionNotFound`, then a relative workspace and a resume carrying a selection are
    /// malformed.
    pub fn into_start(self) -> Result<SessionStart, ServerError> {
        let resume: Option<Ulid> = match self.resume.as_deref().map(str::parse) {
            None => None,
            Some(Ok(parsed)) => Some(parsed),
            Some(Err(_)) => {
                return Err(ServerError::SessionNotFound(
                    self.resume.expect("a resume id was given"),
                ));
            }
        };
        // A relative workspace would resolve against the owner's working directory, which is
        // whichever directory the first client happened to start it from.
        if !std::path::Path::new(&self.workspace).is_absolute() {
            return Err(ServerError::MalformedBody(
                "workspace must be an absolute path".to_string(),
            ));
        }
        if resume.is_some()
            && (self.editor.is_some()
                || self.model.is_some()
                || self.agent.is_some()
                || self.variant.is_some())
        {
            return Err(ServerError::MalformedBody(
                "resume accepts only workspace and resume; saved editor and selection are retained"
                    .to_string(),
            ));
        }
        Ok(SessionStart {
            workspace: PathBuf::from(self.workspace),
            model: self.model,
            editor: self.editor.unwrap_or(false),
            agent: self.agent,
            variant: match self.variant {
                None => VariantChoice::Default,
                Some(None) => VariantChoice::Clear,
                Some(Some(name)) => VariantChoice::Exact(name),
            },
            resume,
        })
    }
}

/// Starts or resumes the session; the body names its id and root actor.
pub async fn create_session(
    service: &Service,
    start: SessionStart,
) -> Result<CreateSessionResponse, ServerError> {
    let id = match start.resume {
        Some(_) => {
            service
                .create_or_resume_session(
                    &start.workspace,
                    start.model.as_deref(),
                    false,
                    start.resume,
                )
                .await?
                .0
        }
        None => {
            service
                .create_session_with(
                    &start.workspace,
                    start.model.as_deref(),
                    start.editor,
                    start.variant,
                    start.agent.as_deref(),
                )
                .await?
        }
    };
    Ok(CreateSessionResponse {
        session_id: id.to_string(),
        root_actor_id: ROOT_ACTOR_ID.into(),
        actor_state: "idle".into(),
    })
}
