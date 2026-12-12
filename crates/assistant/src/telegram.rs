//! The owner's direct Telegram chat with the Coordinator: opt-in, off unless
//! `config/telegram.json` names the owner and the chat and `serve` is given the bot token in
//! its environment ([`TOKEN_ENV`]). Without that file nothing here runs and Telegram is never
//! contacted.
//!
//! The channel long-polls the Bot API (`getUpdates`) and answers with `sendMessage`, over the
//! crate's `reqwest`. A message is the owner's only in the configured private chat, from the
//! configured user, a person (not a bot) writing it themselves (not forwarded, not through a
//! bot); anything else is ignored without an answer. The owner's text then goes to the
//! Coordinator as [`OwnerText`], through [`PersonaHost::converse`]: the same service, the same
//! permission flow and the same owner source as the web app's messages.
//!
//! Telegram has one conversation of its own, the active thread: a Coordinator conversation it
//! alone starts (at the first message), continues, and `/new` closes. A closed thread is an
//! ordinary conversation of the Coordinator in the web app, which can continue it; Telegram
//! never resumes it. While the thread waits on a permission card (or still runs), a Telegram
//! message is not delivered: the owner answers the card in the web app, and no text is ever
//! read as an answer to it.
//!
//! State (`data/telegram-state.json`): the next update to read and the active thread. The
//! offset is saved before an update is handled, so an update is handled at most once, across
//! restarts too; a message older than [`STALE`] is not answered, and the first start skips
//! whatever waited before it (the whole pending queue, through the latest update). The bot token is never written, logged or put in an error: a
//! request error is reported without its URL.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use withnav_harness::session::SessionId;

use crate::host::HostError;
use crate::persona_host::{HostCore, OwnerText, PersonaHost};
use crate::personas::Persona;

/// The opt-in file, in the assistant's configuration directory.
pub const CONFIG_FILE: &str = "telegram.json";
/// The environment variable `serve` reads the bot token from.
pub const TOKEN_ENV: &str = "ASSISTANT_TELEGRAM_BOT_TOKEN";
/// The channel's state, in the assistant's data directory.
const STATE_FILE: &str = "telegram-state.json";
/// The Bot API.
const API: &str = "https://api.telegram.org";
/// How long one `getUpdates` waits for a message.
const POLL: Duration = Duration::from_secs(25);
/// How long the owner's message may take to be answered before the reply says so.
const TURN: Duration = Duration::from_secs(300);
/// A message older than this when read is not answered: it waited while the host was off.
const STALE: Duration = Duration::from_secs(600);
/// The most characters of one Telegram message (the API's limit is 4096).
const CHUNK: usize = 4000;
/// How long to wait after a failed poll.
const RETRY: Duration = Duration::from_secs(5);

/// `config/telegram.json`: who the owner is and the private chat with the bot.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TelegramConfig {
    /// The owner's numeric Telegram user id.
    pub owner_user_id: i64,
    /// The private chat's id (the owner's user id, for a private chat with the bot).
    pub chat_id: i64,
}

/// Reads the opt-in file: `None` when it is absent.
///
/// # Errors
/// An unreadable or malformed file, a non-positive id, or a chat that is not the owner's
/// private chat (a private chat's id is the user's id).
pub fn config(config_dir: &Path) -> Result<Option<TelegramConfig>, String> {
    let path = config_dir.join(CONFIG_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    let config: TelegramConfig = serde_json::from_str(&text).map_err(|_| {
        format!(
            "{}: expected {{\"owner_user_id\": <number>, \"chat_id\": <number>}}",
            path.display()
        )
    })?;
    if config.owner_user_id <= 0 || config.chat_id != config.owner_user_id {
        return Err(format!(
            "{}: the chat is the owner's private chat with the bot: chat_id equals \
             owner_user_id, a positive number",
            path.display()
        ));
    }
    Ok(Some(config))
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct State {
    /// The next update id to read; `None` before the first start.
    offset: Option<i64>,
    /// The active thread: the Coordinator conversation Telegram continues.
    thread: Option<String>,
}

/// A failure the channel reports, never holding the token.
#[derive(Debug, thiserror::Error)]
pub enum ChannelError {
    #[error("Telegram request failed: {0}")]
    Request(String),
    #[error("Telegram answered: {0}")]
    Api(String),
    #[error("the channel's state at {0}: {1}")]
    State(PathBuf, String),
    #[error("the assistant is stopping")]
    Stopped,
}

/// The owner's Telegram channel to the Coordinator.
pub struct TelegramChannel {
    config: TelegramConfig,
    token: String,
    api: String,
    poll: Duration,
    client: reqwest::Client,
    state: PathBuf,
    host: Weak<HostCore>,
}

impl std::fmt::Debug for TelegramChannel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TelegramChannel")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl PersonaHost {
    /// The owner's Telegram channel over this host, when `config/telegram.json` opts in and
    /// `token` (the bot token, from [`TOKEN_ENV`]) is given; `Ok(None)` otherwise, nothing read
    /// from Telegram.
    ///
    /// # Errors
    /// A malformed opt-in file, or the file without a token.
    pub fn telegram(&self, token: Option<String>) -> Result<Option<TelegramChannel>, String> {
        self.telegram_at(token, API, POLL)
    }

    /// [`PersonaHost::telegram`] against another Bot API address and poll wait: a test's local
    /// fake.
    #[doc(hidden)]
    pub fn telegram_at(
        &self,
        token: Option<String>,
        api: &str,
        poll: Duration,
    ) -> Result<Option<TelegramChannel>, String> {
        let core = self.core();
        let Some(config) = config(&core.dirs.config_dir)? else {
            return Ok(None);
        };
        let Some(token) = token.filter(|t| !t.trim().is_empty()) else {
            return Err(format!(
                "{CONFIG_FILE} enables Telegram but {TOKEN_ENV} is not set"
            ));
        };
        let client = reqwest::Client::builder()
            .timeout(poll + Duration::from_secs(15))
            .build()
            .map_err(|e| e.without_url().to_string())?;
        Ok(Some(TelegramChannel {
            config,
            token: token.trim().to_owned(),
            api: api.trim_end_matches('/').to_owned(),
            poll,
            client,
            state: core.dirs.data_dir.join(STATE_FILE),
            host: Arc::downgrade(core),
        }))
    }
}

impl TelegramChannel {
    /// Polls and answers until the host stops.
    pub async fn run(self) {
        loop {
            match self.poll_once().await {
                Ok(_) => {}
                Err(ChannelError::Stopped) => return,
                Err(error) => {
                    tracing::warn!(%error, "Telegram channel");
                    tokio::time::sleep(RETRY).await;
                }
            }
        }
    }

    /// Reads one batch of updates and handles each; returns how many were the owner's messages
    /// it delivered or answered.
    ///
    /// # Errors
    /// A failed request, an unreadable state, or a stopped host.
    pub async fn poll_once(&self) -> Result<usize, ChannelError> {
        let mut state = self.load()?;
        let Some(offset) = state.offset else {
            // First start: whatever waited before it is skipped, never answered. Offset -1 asks
            // for the latest update alone (the Bot API counts a negative offset from the end of
            // the queue); confirming past it drops every earlier one, however many there are,
            // where a plain first read would see only the oldest 100 and leave the rest to run.
            let updates = self.updates(Some(-1), Duration::ZERO).await?;
            let next = updates
                .iter()
                .filter_map(update_id)
                .max()
                .map_or(0, |id| id + 1);
            state.offset = Some(next);
            self.save(&state)?;
            return Ok(0);
        };
        let mut handled = 0;
        for update in self.updates(Some(offset), self.poll).await? {
            let Some(id) = update_id(&update) else {
                continue;
            };
            if id < state.offset.unwrap_or(offset) {
                continue;
            }
            // Saved before the update is handled: it is never handled twice.
            state.offset = Some(id + 1);
            self.save(&state)?;
            let Some((text, sent)) = self.owners(&update) else {
                continue;
            };
            if SystemTime::now()
                .duration_since(sent)
                .is_ok_and(|age| age > STALE)
            {
                continue;
            }
            self.handle(&mut state, text).await?;
            handled += 1;
        }
        Ok(handled)
    }

    /// The owner's text in `update` and when it was sent, if the update is the owner's own
    /// message in the configured private chat.
    fn owners(&self, update: &Value) -> Option<(String, SystemTime)> {
        let message = update.get("message")?;
        let chat = message.get("chat")?;
        let from = message.get("from")?;
        let relayed = [
            "forward_origin",
            "forward_from",
            "forward_from_chat",
            "forward_date",
            "via_bot",
            "sender_chat",
        ]
        .iter()
        .any(|field| message.get(field).is_some());
        let owner = chat["type"] == "private"
            && chat["id"].as_i64() == Some(self.config.chat_id)
            && from["id"].as_i64() == Some(self.config.owner_user_id)
            && from["is_bot"] != true;
        if !owner || relayed {
            return None;
        }
        let text = message.get("text")?.as_str()?.trim().to_owned();
        let sent = SystemTime::UNIX_EPOCH + Duration::from_secs(message.get("date")?.as_u64()?);
        (!text.is_empty()).then_some((text, sent))
    }

    async fn handle(&self, state: &mut State, text: String) -> Result<(), ChannelError> {
        let core = self.host.upgrade().ok_or(ChannelError::Stopped)?;
        let host = PersonaHost::from_core(core);
        let coordinator = Persona::Coordinator;
        let service = host.service(&coordinator).ok_or(ChannelError::Stopped)?;
        let thread = state
            .thread
            .as_deref()
            .and_then(|t| t.parse::<SessionId>().ok());
        if is_new(&text) {
            if let Some(id) = thread {
                // Stopped, not deleted: it stays in the web app's history, where it can go on.
                let _ = service.close_session(id).await;
            }
            state.thread = None;
            self.save(state)?;
            return self
                .send(
                    "Conversation closed. It stays in the web app, where it can continue. Your \
                     next message here starts a new one.",
                )
                .await;
        }
        if let Some(id) = thread
            && let Ok(summary) = service.session_summary(id).await
            && matches!(summary.actor_state.as_str(), "waiting" | "running")
        {
            let why = if summary.actor_state == "waiting" {
                "waits for your answer in the web app (a permission or a question): answer it there"
            } else {
                "is still working: its answer will be in the web app"
            };
            return self
                .send(&format!("Not delivered: the conversation {why}."))
                .await;
        }
        let reply = host
            .converse(&coordinator, thread, &OwnerText::authenticated(text), TURN)
            .await;
        let answer = match reply {
            Ok(reply) => {
                state.thread = Some(reply.session_id.to_string());
                self.save(state)?;
                let mut answer = reply.text;
                if let Some(ask) = reply.permission {
                    answer.push_str(&format!(
                        "\n\nWaiting for your approval of {} in the web app; nothing runs until \
                         you answer there.",
                        ask.tool
                    ));
                } else if reply.outcome != "done" {
                    answer.push_str(&format!("\n\n(The turn ended: {}.)", reply.outcome));
                }
                answer
            }
            Err(HostError::Timeout(_)) => {
                "Still working: the answer will be in the web app.".to_owned()
            }
            Err(error) => {
                tracing::warn!(%error, "a Telegram message was not delivered");
                "Not delivered: the assistant could not start the turn.".to_owned()
            }
        };
        self.send(&answer).await
    }

    async fn updates(
        &self,
        offset: Option<i64>,
        wait: Duration,
    ) -> Result<Vec<Value>, ChannelError> {
        let mut body = json!({"timeout": wait.as_secs(), "allowed_updates": ["message"]});
        if let Some(offset) = offset {
            body["offset"] = json!(offset);
        }
        match self.call("getUpdates", &body).await? {
            Value::Array(updates) => Ok(updates),
            _ => Err(ChannelError::Api("getUpdates returned no list".into())),
        }
    }

    /// Sends `text` to the owner's chat, in parts within Telegram's limit.
    async fn send(&self, text: &str) -> Result<(), ChannelError> {
        let text = if text.trim().is_empty() {
            "(no text answer)"
        } else {
            text
        };
        let chars: Vec<char> = text.chars().collect();
        for part in chars.chunks(CHUNK) {
            let part: String = part.iter().collect();
            self.call(
                "sendMessage",
                &json!({"chat_id": self.config.chat_id, "text": part}),
            )
            .await?;
        }
        Ok(())
    }

    /// One Bot API call; its errors never hold the URL, which holds the token.
    async fn call(&self, method: &str, body: &Value) -> Result<Value, ChannelError> {
        let url = format!("{}/bot{}/{method}", self.api, self.token);
        let response = self
            .client
            .post(url)
            .json(body)
            .send()
            .await
            .map_err(|e| ChannelError::Request(e.without_url().to_string()))?;
        let answer: Value = response
            .json()
            .await
            .map_err(|e| ChannelError::Request(e.without_url().to_string()))?;
        if answer["ok"] != true {
            let description = answer["description"].as_str().unwrap_or("not ok");
            return Err(ChannelError::Api(format!(
                "{method}: {}",
                description.replace(&self.token, "[token]")
            )));
        }
        Ok(answer["result"].clone())
    }

    fn load(&self) -> Result<State, ChannelError> {
        match std::fs::read_to_string(&self.state) {
            Ok(text) => serde_json::from_str(&text)
                .map_err(|e| ChannelError::State(self.state.clone(), e.to_string())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(State::default()),
            Err(error) => Err(ChannelError::State(self.state.clone(), error.to_string())),
        }
    }

    fn save(&self, state: &State) -> Result<(), ChannelError> {
        let bytes = serde_json::to_vec(state).expect("the state serializes");
        crate::persona_editor::write_atomically(&self.state, &bytes)
            .map_err(|e| ChannelError::State(self.state.clone(), e.to_string()))
    }
}

fn update_id(update: &Value) -> Option<i64> {
    update.get("update_id")?.as_i64()
}

/// Whether `text` is the `/new` command, alone or addressed to the bot.
fn is_new(text: &str) -> bool {
    let command = text.split_whitespace().next().unwrap_or_default();
    command == "/new" || command.starts_with("/new@")
}
