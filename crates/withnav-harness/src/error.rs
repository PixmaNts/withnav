use std::path::PathBuf;

use thiserror::Error;

pub use crate::provider::error::{ConfigError, ProviderError, SseError};

#[derive(Debug, Error)]
pub enum ToolError {
    #[error("path traversal outside configured roots: {0}")]
    PathTraversal(PathBuf),
    #[error("path not found: {0}")]
    NotFound(PathBuf),
    #[error("no match found for the requested edit")]
    NoMatch,
    #[error("ambiguous edit: {count} matches found (use replace_all)")]
    AmbiguousMatch { count: usize },
    #[error("tool execution timed out")]
    Timeout,
    #[error("tool execution canceled")]
    Canceled,
    #[error("tool denied [{code}]: {message}")]
    Denied { code: String, message: String },
    #[error("tool I/O error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Error)]
pub enum AgentError {
    #[error(transparent)]
    Provider(#[from] ProviderError),
    /// The host restricted the conversation to a model that cannot be used.
    #[error("{0}")]
    Unreadable(String),
    #[error(transparent)]
    Tool(#[from] ToolError),
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Sse(#[from] SseError),
    #[error(transparent)]
    Bus(#[from] BusError),
    #[error(transparent)]
    Server(#[from] ServerError),
    /// The conversation outgrew the model's context window and the automatic
    /// compaction could not make room.
    #[error("{0}")]
    Compaction(String),
}

#[derive(Debug, Error)]
pub enum BusError {
    #[error("event sequencer is closed for this session")]
    SequencerClosed,
    #[error("session not found: {0}")]
    SessionNotFound(String),
    #[error("session event sequence space exhausted")]
    SeqSpaceExhausted,
    #[error("history write failed: {0}")]
    History(String),
    #[error("actor inbox is full; command rejected")]
    InboxFull,
}

#[derive(Debug, Error)]
pub enum ServerError {
    #[error("session {session} is a read-only archive: {reason}")]
    SessionArchived { session: String, reason: String },
    #[error("child is not parked on its step budget")]
    ChildNotParked,
    #[error("child sessions are read-only to clients")]
    ChildReadOnly,
    #[error("the WithNav server is shutting down; start a new conversation after it restarts")]
    ShuttingDown,
    #[error("top-up limit reached; the Captain can continue it")]
    BudgetTopupLimit,
    #[error("subagent capacity reached: {capacity} children are running; wait for one to finish")]
    SubagentCapacity { capacity: usize },
    #[error("subagent settings unavailable: {0}")]
    SubagentSettings(String),
    #[error(
        "session {session} has more than {max} ancestors: its conversation tree is corrupt, so its secrets owner is unknown"
    )]
    SessionTreeTooDeep { session: String, max: usize },
    #[error("server bind error: {0}")]
    Bind(#[from] std::io::Error),
    #[error("session not found: {0}")]
    SessionNotFound(String),
    #[error("inbox is full; command rejected")]
    InboxFull,
    #[error("session is stopping; command rejected")]
    SessionStopping,
    #[error("conversation is stopped; resume it first")]
    ResumeRequired,
    /// A host with a tool gate checks every action of its sessions: it never lets yolo or
    /// bypass skip that check.
    #[error("{mode} is refused: this host checks every action of its sessions")]
    PermissionSkipRefused { mode: &'static str },
    #[error("no such permission request is waiting: it was answered, cancelled or never existed")]
    PermissionStale,
    #[error("no such secret request is waiting: it was answered, cancelled or never existed")]
    SecretStale,
    /// The secrets file could not be written; the detail goes to the server log only.
    #[error("the secret could not be saved; see the server log")]
    SecretNotSaved,
    /// The image attachment store failed; the detail goes to the server log only.
    #[error("the attachment store failed; see the server log")]
    AttachmentStore,
    #[error("message content must be text")]
    NonTextContent,
    #[error("non-loopback bind refused: {0} (pass --allow-non-loopback to override)")]
    NonLoopbackBind(std::net::SocketAddr),
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error("model resolution error: {0}")]
    Model(#[from] crate::error::ProviderError),
    #[error("malformed request body: {0}")]
    MalformedBody(String),
    #[error(transparent)]
    Mcp(#[from] crate::mcp::McpUiError),
    #[error(
        "Chat alias '{alias}' (provider '{provider}', model '{model}') has no known context window: the provider's model list did not report one. Set \"context_window\" for it in {models_path}, or make the provider reachable and try again."
    )]
    NoContextWindow {
        alias: String,
        provider: String,
        model: String,
        models_path: String,
    },
    #[error(
        "Session {session} was started on {saved} and alias '{alias}' now maps to {current}. A conversation never moves to another model on its own: point '{alias}' back at the saved model in {models_path}, or start a new session."
    )]
    ModelIdentityChanged {
        session: String,
        alias: String,
        saved: String,
        current: String,
        models_path: String,
    },
    #[error(
        "Session {session} has an unreadable saved model resolution ({reason}); it cannot be resumed until the sessions.model_resolution column of that row is fixed or cleared."
    )]
    SavedResolutionInvalid { session: String, reason: String },
    #[error("unknown agent '{agent}': the primary agents are {available}")]
    UnknownAgent { agent: String, available: String },
    #[error(
        "Session {session} runs as agent '{agent}', which is not available ({reason}); add the agent back or fix its file to resume it. The conversation is kept as it is."
    )]
    SavedAgentUnavailable {
        session: String,
        agent: String,
        reason: String,
    },
    #[error("model alias '{alias}' has no variant '{variant}'; {offered}")]
    UnknownVariant {
        alias: String,
        variant: String,
        /// What the alias offers, worded for the reader.
        offered: String,
    },
    #[error(
        "alias '{alias}' has default_variant '{variant}', which it does not offer now (a generated variant comes from the provider's reported effort tiers). Fix `default_variant` for '{alias}' in {models_path}, or name a variant when creating the session."
    )]
    DefaultVariantUnavailable {
        alias: String,
        variant: String,
        models_path: String,
    },
    #[error(
        "Session {session} runs with variant '{variant}', but alias '{alias}' no longer offers it. A conversation never changes variant on its own: add the variant back to '{alias}' in {models_path} (or make the provider report that effort tier again), or start a new session."
    )]
    VariantUnavailable {
        session: String,
        alias: String,
        variant: String,
        models_path: String,
    },
    #[error(
        "cannot confirm that alias '{alias}' offers variant '{variant}': its list of variants comes from the provider's model list, which is not available and has no earlier copy. Try again when the provider is reachable."
    )]
    VariantOfferUnknown { alias: String, variant: String },
    #[error("Chat alias '{alias}' cannot be used: {reason}")]
    ImpossibleBudget { alias: String, reason: String },
    #[error("history store error: {0}")]
    History(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_path_traversal_display_contains_path() {
        let p = PathBuf::from("/etc/passwd");
        let e = ToolError::PathTraversal(p.clone());
        assert!(e.to_string().contains("/etc/passwd"));
    }

    #[test]
    fn error_denied_display_contains_code_and_message() {
        let e = ToolError::Denied {
            code: "plugin_denied".to_string(),
            message: "blocked by policy".to_string(),
        };
        let s = e.to_string();
        assert!(s.contains("plugin_denied"));
        assert!(s.contains("blocked by policy"));
    }

    #[test]
    fn error_ambiguous_match_display_contains_count() {
        let e = ToolError::AmbiguousMatch { count: 3 };
        assert!(e.to_string().contains('3'));
    }

    #[test]
    fn error_agent_wraps_provider_via_from() {
        let e: AgentError = ProviderError::MissingApiKey.into();
        assert!(matches!(e, AgentError::Provider(_)));
        assert!(!e.to_string().is_empty());
    }

    #[test]
    fn error_agent_wraps_bus_via_from() {
        let e: AgentError = BusError::SequencerClosed.into();
        assert!(matches!(e, AgentError::Bus(_)));
        assert!(!e.to_string().is_empty());
    }

    #[test]
    fn error_agent_wraps_server_via_from() {
        let e: AgentError = ServerError::InboxFull.into();
        assert!(matches!(e, AgentError::Server(_)));
        assert!(!e.to_string().is_empty());
    }

    #[test]
    fn error_bus_session_not_found_display_contains_id() {
        let e = BusError::SessionNotFound("sess_1".into());
        assert!(e.to_string().contains("sess_1"));
    }

    #[test]
    fn error_server_bind_wraps_io_error() {
        let e = ServerError::Bind(std::io::Error::new(
            std::io::ErrorKind::AddrInUse,
            "address in use",
        ));
        assert!(e.to_string().contains("address in use"));
        let a: AgentError = e.into();
        assert!(matches!(a, AgentError::Server(_)));
    }

    #[test]
    fn error_server_variants_display_non_empty() {
        assert!(
            !ServerError::SessionNotFound("s".into())
                .to_string()
                .is_empty()
        );
        assert!(!ServerError::InboxFull.to_string().is_empty());
        assert!(!ServerError::NonTextContent.to_string().is_empty());
    }
}
