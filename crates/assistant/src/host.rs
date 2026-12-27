//! The assistant process: the shared session service started over the assistant's directories
//! and composition, a health report, and one question answered in a session.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::oneshot;

use serde_json::{Value, json};
use withnav_harness::bus::command::{Command, ContentBlock, DeliveryMode};
use withnav_harness::bus::event::ROOT_ACTOR_ID;
use withnav_harness::provider::openai::ClientCache;
use withnav_harness::session::{Service, SessionId};

use crate::dirs::AssistantDirs;
use crate::profile;

/// The source the owner's own words carry: the terminal, as WithNav's `nav run`.
const OWNER_SOURCE: &str = "user:cli";

#[derive(Debug, thiserror::Error)]
pub enum HostError {
    #[error(transparent)]
    Dirs(#[from] crate::dirs::DirsError),
    #[error(transparent)]
    Definition(#[from] crate::personas::DefinitionError),
    #[error(transparent)]
    PersonaMcp(#[from] crate::persona_mcp::ConfigError),
    #[error(transparent)]
    Service(#[from] withnav_harness::error::ServerError),
    #[error("no answer within {0:?}")]
    Timeout(Duration),
    #[error("the session's event stream ended before the turn did")]
    StreamEnded,
    #[error("persona skills: {0}")]
    Skills(String),
    /// The turn was never started: nothing was sent to the session, so no tool ran.
    #[error("the turn did not start: {0}")]
    NotStarted(#[source] Box<HostError>),
}

/// The answer to one question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub session_id: SessionId,
    /// How the turn ended (`done`, `error`, `cancelled`, ...).
    pub outcome: String,
    /// The text of the model's last response in the turn.
    pub text: String,
    /// Provider finish reason for the final response, if reported.
    pub finish_reason: Option<String>,
    /// A stable error code when the turn failed.
    pub error_code: Option<String>,
}

/// A permission request a turn stopped on: the session waits for the owner's answer.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PermissionAsk {
    pub request_id: String,
    /// The tool the call needs, and the harness's one-line account of what it would do.
    pub tool: String,
    pub reason: String,
    /// The call's arguments as the card holds them: JSON, unless the harness shortened them.
    pub arguments: String,
    /// What Always would save, as the card offers it; `None` when it does not offer it.
    pub always_label: Option<String>,
}

/// What a yielded turn waits for from the owner, besides a permission request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    /// An `ask`: the next message is its result.
    Question {
        question: String,
        options: Vec<String>,
    },
    /// The turn stopped on its step limit or the watchdog: a message goes on.
    Pause,
}

impl Asked {
    /// The `agent.yield` event: only a question of the model names the call that waits.
    fn read(payload: &Value) -> Self {
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        if payload["question_call_id"].is_null() {
            Self::Pause
        } else {
            let options = payload["choices"]["options"].as_array();
            Self::Question {
                question: text(&payload["question"]),
                options: options
                    .into_iter()
                    .flatten()
                    .map(|option| match option["description"].as_str() {
                        Some(description) => format!("{} : {description}", text(&option["label"])),
                        None => text(&option["label"]),
                    })
                    .collect(),
            }
        }
    }
}

/// How a turn ended.
#[derive(Debug, Clone, PartialEq)]
pub struct TurnEnd {
    /// `done`, `error`, `yielded`, ...
    pub outcome: String,
    /// The text of the model's last response in the turn.
    pub text: String,
    /// Set when the turn stopped on a permission request of its own session.
    pub permission: Option<PermissionAsk>,
    /// Set when the turn stopped on anything else it waits for.
    pub asked: Option<Asked>,
    /// The tools whose calls the turn started (`tool.pre_call`), in order; a held call is not
    /// among them.
    pub tools_started: Vec<String>,
    /// The answers the turn drew, in order: a channel that cannot draw writes them as text.
    pub drawn: Vec<assistant_api::display::Answer>,
    /// Fixed, owner-facing diagnosis; never the provider's text.
    pub(crate) failure_reason: Option<&'static str>,
}

fn turn_failure_reason(error: &serde_json::Value) -> &'static str {
    const GENERIC: &str = "The persona's turn failed.";
    if error["code"].as_str() != Some("provider") {
        return GENERIC;
    }
    let message = error["message"].as_str().unwrap_or_default();
    let Some((status, detail)) = message
        .strip_prefix("provider API error (status ")
        .and_then(|rest| rest.split_once("): "))
    else {
        return if message == "no API key found for provider"
            || message.starts_with("auth store error: ")
        {
            "The model provider refused authentication."
        } else {
            GENERIC
        };
    };
    if matches!(status, "402" | "429" | "503") {
        let detail = detail.to_ascii_lowercase();
        let explicit_quota = detail.contains("insufficient_quota")
            || detail.contains("quota exhausted")
            || detail.contains("exceeded your current quota");
        // The router uses 503 for both ordinary outages and quota-filtered targets.
        let exhausted_window = detail
            .split_once("all targets were skipped by pre-dispatch filters (")
            .is_some_and(|(_, filters)| filters.starts_with("weekly (7d) 100% conn:"));
        if explicit_quota || (status == "503" && exhausted_window) {
            return "The model provider's quota is exhausted.";
        }
    }
    match status {
        "401" | "403" => "The model provider refused authentication.",
        "429" => "The model provider is rate limiting requests.",
        "502" | "503" | "504" => "The model provider is temporarily unavailable.",
        _ => GENERIC,
    }
}

fn not_started(error: impl Into<HostError>) -> HostError {
    HostError::NotStarted(Box::new(error.into()))
}

/// Sends `prompt` into the live session `id` under `source` and waits for the turn to end.
pub(crate) async fn send_and_wait(
    service: &Service,
    id: SessionId,
    source: &str,
    prompt: &str,
    timeout: Duration,
) -> Result<TurnEnd, HostError> {
    send_content_and_wait(service, id, source, text_content(prompt), timeout, || {}).await
}

/// [`send_and_wait`] with a message that is not text alone.
pub(crate) async fn send_content_and_wait(
    service: &Service,
    id: SessionId,
    source: &str,
    content: Vec<ContentBlock>,
    timeout: Duration,
    submitted: impl FnOnce() + Send,
) -> Result<TurnEnd, HostError> {
    send_and_wait_inner(service, id, source, content, timeout, false, submitted).await
}

fn text_content(prompt: &str) -> Vec<ContentBlock> {
    vec![ContentBlock::Text {
        text: prompt.to_owned(),
    }]
}

/// An owner-started task may close the session while the turn's evidence is being read.
pub(crate) async fn send_and_wait_owner_task(
    service: &Service,
    id: SessionId,
    source: &str,
    prompt: &str,
    timeout: Duration,
) -> Result<TurnEnd, HostError> {
    let content = text_content(prompt);
    send_and_wait_inner(service, id, source, content, timeout, true, || {}).await
}

async fn send_and_wait_inner(
    service: &Service,
    id: SessionId,
    source: &str,
    content: Vec<ContentBlock>,
    timeout: Duration,
    observe_close: bool,
    submitted: impl FnOnce() + Send,
) -> Result<TurnEnd, HostError> {
    // Subscribe before sending: the turn's events are read live, after the replay.
    let mut subscription = service.subscribe(id, None).await.map_err(not_started)?;
    service
        .send(Command {
            command_id: ulid::Ulid::generate(),
            session_id: id,
            source_actor_id: source.into(),
            target_actor_id: ROOT_ACTOR_ID.into(),
            mode: DeliveryMode::NextTurn,
            content,
            created_at: std::time::SystemTime::now(),
        })
        .await
        .map_err(not_started)?;
    submitted();
    let live = subscription.live.take().ok_or(HostError::StreamEnded)?;
    wait_turn(live, timeout, observe_close, None).await
}

/// Answers the permission request `request` of session `id`, resuming the conversation when it
/// stopped since, and waits for the resumed turn to end. A request that no longer waits is
/// [`withnav_harness::error::ServerError::PermissionStale`].
pub(crate) async fn answer_and_wait(
    service: &Service,
    id: SessionId,
    request: &str,
    decision: withnav_harness::agent::permissions::PermissionDecision,
    timeout: Duration,
    resolved: oneshot::Sender<bool>,
) -> Result<TurnEnd, HostError> {
    let waiting = request
        .parse::<ulid::Ulid>()
        .map_err(|_| not_started(withnav_harness::error::ServerError::PermissionStale))?;
    // Before subscribing: a conversation that no longer runs is resumed first.
    service.answering_handle(id).await.map_err(not_started)?;
    let mut subscription = service.subscribe(id, None).await.map_err(not_started)?;
    let live = subscription
        .live
        .take()
        .ok_or_else(|| not_started(HostError::StreamEnded))?;
    // Refused (stale, stopped, held): the session never took the answer, so the call did not
    // run. Accepted, or already started by a parallel review: the call runs.
    let answered = service
        .answer_permission_bound(
            id,
            waiting,
            withnav_harness::session::CaptainAnswer::Decide(decision),
            None,
            None,
        )
        .await
        .map_err(not_started)?;
    if answered == withnav_harness::session::AnswerOutcome::Held {
        return Err(not_started(
            withnav_harness::error::ServerError::PermissionStale,
        ));
    }
    wait_turn(live, timeout, false, Some((request, resolved))).await
}

async fn wait_turn(
    mut live: tokio::sync::mpsc::Receiver<withnav_harness::bus::event::EventEnvelope>,
    timeout: Duration,
    observe_close: bool,
    mut resolved: Option<(&str, oneshot::Sender<bool>)>,
) -> Result<TurnEnd, HostError> {
    let mut text = String::new();
    let mut permission = None;
    let mut asked = None;
    let mut tools_started = Vec::new();
    let mut drawn = Vec::new();
    let wait = async {
        while let Some(event) = live.recv().await {
            match event.kind.as_str() {
                "llm.response" => {
                    if let Some(said) = event.payload["message"]["text"].as_str()
                        && !said.is_empty()
                    {
                        text = said.to_owned();
                    }
                }
                "tool.pre_call" => {
                    if let Some(name) = event.payload["name"].as_str() {
                        tools_started.push(name.to_owned());
                    }
                }
                "tool.post_call" => {
                    let answer = event.payload["metadata"][crate::displays::tool::DISPLAY].clone();
                    drawn.extend(serde_json::from_value(answer).ok());
                }
                "permission.requested" if event.payload["child_session_id"].is_null() => {
                    let field = |name: &str| event.payload[name].as_str().map(str::to_owned);
                    permission = field("request_id").map(|request_id| PermissionAsk {
                        request_id,
                        tool: field("tool").unwrap_or_default(),
                        reason: field("reason").unwrap_or_default(),
                        arguments: field("arguments").unwrap_or_default(),
                        always_label: field("always_label"),
                    });
                }
                "agent.yield" => asked = Some(Asked::read(&event.payload)),
                // Told as soon as the answer took effect, with whether its rule was saved.
                "permission.resolved" => {
                    let answered = resolved
                        .as_ref()
                        .is_some_and(|(id, _)| event.payload["request_id"] == *id);
                    if answered && let Some((_, resolved)) = resolved.take() {
                        let _ = resolved.send(event.payload["always_saved"] == true);
                    }
                }
                "turn.end" => {
                    let outcome = event.payload["outcome"]
                        .as_str()
                        .unwrap_or("unknown")
                        .to_owned();
                    let failure_reason =
                        (outcome == "error").then(|| turn_failure_reason(&event.payload["error"]));
                    return Ok((outcome, failure_reason));
                }
                // A closed session may not have started its first turn. Keep any tool
                // evidence already seen rather than waiting for a turn.end that cannot arrive.
                "session.end" if observe_close => return Ok(("session_ended".to_owned(), None)),
                _ => {}
            }
        }
        Err(HostError::StreamEnded)
    };
    let (outcome, failure_reason) = tokio::time::timeout(timeout, wait)
        .await
        .map_err(|_| HostError::Timeout(timeout))??;
    if outcome != "yielded" {
        permission = None;
        asked = None;
    }
    Ok(TurnEnd {
        outcome,
        text,
        permission,
        asked,
        tools_started,
        drawn,
        failure_reason,
    })
}

/// A running assistant: the shared session service over its own directories.
pub struct Assistant {
    dirs: AssistantDirs,
    service: Service,
}

impl Assistant {
    /// Creates the directories and starts the session service. Fails when a directory overlaps
    /// WithNav's or the conversation database cannot be opened.
    pub fn start(dirs: AssistantDirs) -> Result<Self, HostError> {
        dirs.check_apart_from_withnav()?;
        dirs.create()?;
        // Again once the directories exist: creating them follows whatever the missing part of
        // a path had become in between.
        dirs.check_apart_from_withnav()?;
        Self::start_unchecked(dirs)
    }

    /// [`Self::start`] without comparing against this machine's WithNav directories, for tests
    /// that already run in a temporary home.
    #[doc(hidden)]
    pub fn start_unchecked(dirs: AssistantDirs) -> Result<Self, HostError> {
        dirs.create()?;
        let service = crate::persona_mcp::start_service(
            dirs.session_config(),
            None,
            Arc::new(ClientCache::new()),
            Arc::new(withnav_harness::session::NoHooks),
        )?;
        Ok(Self { dirs, service })
    }

    pub fn dirs(&self) -> &AssistantDirs {
        &self.dirs
    }

    pub fn service(&self) -> &Service {
        &self.service
    }

    /// Each conversational persona's definition file and working root, its definitions read
    /// (the built-ins written where absent) and its root checked and created as a persona host's
    /// start does.
    pub fn personas(&self) -> Result<Value, HostError> {
        let roster = crate::personas::Roster::load(&self.dirs.personas_dir)?;
        let roots = roster.roots(&self.dirs, &crate::dirs::withnav_dirs())?;
        Ok(roots
            .into_iter()
            .map(|(persona, root)| {
                let definition =
                    crate::personas::definition_file(&self.dirs.personas_dir, &persona);
                (
                    persona.id().to_owned(),
                    json!({"definition": definition, "root": root}),
                )
            })
            .collect::<serde_json::Map<_, _>>()
            .into())
    }

    /// What is running and where it keeps its data.
    pub fn health(&self) -> Value {
        let host = profile::composition();
        let config = self.service.config();
        json!({
            "product": "bosco",
            "version": env!("CARGO_PKG_VERSION"),
            "status": "ok",
            "config_dir": config.config_dir,
            "data_dir": config.data_dir,
            "history_db": config.history_db,
            "workspace": self.dirs.workspace,
            "personas_dir": self.dirs.personas_dir,
            "persona_roots": self.dirs.persona_roots,
            "models": {
                "path": self.dirs.models_path(),
                "present": self.dirs.models_path().is_file(),
            },
            "agents": host.agents.iter().flat_map(|a| a.all()).map(|a| a.id.to_string()).collect::<Vec<_>>(),
            "tools": [],
            "local_instructions": host.local_instructions,
            "flows": {
                "triggers": host.flows.catalogue.triggers.iter().map(|t| t.name.clone()).collect::<Vec<_>>(),
                "builtins": (host.flows.builtins)().into_iter().map(|(d, _)| d.flow.name).collect::<Vec<_>>(),
            },
        })
    }

    /// Opens a session as the assistant agent, sends `prompt` as the owner and waits for the
    /// turn to end. `model` overrides the one `config.json` assigns to the agent.
    pub async fn ask(
        &self,
        prompt: &str,
        model: Option<&str>,
        timeout: Duration,
    ) -> Result<Reply, HostError> {
        run_turn(
            &self.service,
            &self.dirs,
            profile::AGENT,
            OWNER_SOURCE,
            prompt,
            model,
            timeout,
        )
        .await
    }

    /// Stops every session and the MCP servers.
    pub async fn close(&self) {
        self.service.close_all().await;
    }
}

pub(crate) async fn run_turn(
    service: &Service,
    dirs: &AssistantDirs,
    agent: &str,
    source: &str,
    prompt: &str,
    model: Option<&str>,
    timeout: Duration,
) -> Result<Reply, HostError> {
    let deadline = tokio::time::Instant::now() + timeout;
    // Keep creation running after the deadline so its eventual session can be closed; dropping
    // create_session mid-publication could strand an actor without its session id.
    let svc = service.clone();
    let workspace = dirs.workspace.clone();
    let agent = agent.to_owned();
    let model = model.map(str::to_owned);
    let (tx, rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let created = svc
            .create_session_as(&workspace, model.as_deref(), false, Some(&agent))
            .await
            .map(|id| PendingSession {
                service: svc,
                id,
                armed: true,
            });
        let _ = tx.send(created);
    });
    let mut pending = tokio::time::timeout_at(deadline, rx)
        .await
        .map_err(|_| HostError::Timeout(timeout))?
        .map_err(|_| HostError::StreamEnded)??;
    let id = pending.id;
    let result = tokio::time::timeout_at(deadline, async {
        // Subscribe before sending: the turn's events are read live, after the replay.
        let mut subscription = service.subscribe(id, None).await?;
        service
            .send(Command {
                command_id: ulid::Ulid::generate(),
                session_id: id,
                source_actor_id: source.into(),
                target_actor_id: ROOT_ACTOR_ID.into(),
                mode: DeliveryMode::NextTurn,
                content: vec![ContentBlock::Text {
                    text: prompt.to_owned(),
                }],
                created_at: std::time::SystemTime::now(),
            })
            .await?;
        let mut live = subscription.live.take().ok_or(HostError::StreamEnded)?;
        let mut text = String::new();
        let mut finish_reason = None;
        let mut error_code = None;
        let wait = async {
            while let Some(event) = live.recv().await {
                match event.kind.as_str() {
                    "llm.response" => {
                        text = event.payload["message"]["text"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned();
                        finish_reason = event.payload["finish_reason"].as_str().map(str::to_owned);
                    }
                    "turn.end" => {
                        error_code = event.payload["error"]["code"].as_str().map(str::to_owned);
                        return Ok(event.payload["outcome"]
                            .as_str()
                            .unwrap_or("unknown")
                            .to_owned());
                    }
                    _ => {}
                }
            }
            Err(HostError::StreamEnded)
        };
        let outcome = wait.await?;
        Ok(Reply {
            session_id: id,
            outcome,
            text,
            finish_reason,
            error_code,
        })
    })
    .await;
    match result {
        Ok(Ok(reply)) => {
            pending.armed = false;
            Ok(reply)
        }
        result => match result {
            Ok(Err(error)) => Err(error),
            Err(_) => Err(HostError::Timeout(timeout)),
            _ => unreachable!(),
        },
    }
}

struct PendingSession {
    service: Service,
    id: SessionId,
    armed: bool,
}

impl Drop for PendingSession {
    fn drop(&mut self) {
        if self.armed {
            let service = self.service.clone();
            let id = self.id;
            tokio::spawn(async move {
                let _ = service.close_session(id).await;
            });
        }
    }
}

#[cfg(test)]
mod turn_failure_tests {
    use super::turn_failure_reason;
    use serde_json::json;

    #[test]
    fn provider_failures_use_only_fixed_diagnostics() {
        for (status, detail, expected) in [
            (
                503,
                "Service temporarily unavailable: all targets were skipped by pre-dispatch filters (weekly (7d) 100% conn:private-id)",
                "The model provider's quota is exhausted.",
            ),
            (
                429,
                "insufficient_quota: private-id",
                "The model provider's quota is exhausted.",
            ),
            (
                503,
                "Service temporarily unavailable: https://private.invalid",
                "The model provider is temporarily unavailable.",
            ),
            (
                401,
                "private-token",
                "The model provider refused authentication.",
            ),
            (
                403,
                "private-token",
                "The model provider refused authentication.",
            ),
            (
                429,
                "used 100% of requests per minute: private-id",
                "The model provider is rate limiting requests.",
            ),
            (400, "private-prompt", "The persona's turn failed."),
        ] {
            let event = json!({"code": "provider", "message": format!("provider API error (status {status}): {detail}")});
            assert_eq!(turn_failure_reason(&event), expected);
        }
        assert_eq!(
            turn_failure_reason(
                &json!({"code": "unknown", "message":"provider API error (status 503): quota exhausted"})
            ),
            "The persona's turn failed."
        );
        assert_eq!(
            turn_failure_reason(&serde_json::Value::Null),
            "The persona's turn failed."
        );
    }
}
