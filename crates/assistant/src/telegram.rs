//! The owner's Telegram channel to the personas: opt-in, off unless `config/telegram.json` names
//! the owner and where they write, and `serve` is given the bot token in its environment
//! ([`TOKEN_ENV`]). Without that file nothing here runs and Telegram is never contacted.
//!
//! The channel long-polls the Bot API (`getUpdates`) and answers with `sendMessage`, over the
//! crate's `reqwest`. Two places count, both the owner's alone:
//!
//! - the private chat with the bot (`chat_id`): the Coordinator's;
//! - one forum supergroup (`forum`): each declared topic talks to its persona, and the General
//!   topic, which has no id of its own, to the Coordinator. A topic the file does not declare is
//!   ignored without an answer.
//!
//! A message is the owner's only from the configured user, in one of those places, a person (not
//! a bot) writing it themselves (not forwarded, not through a bot); anything else is ignored
//! without an answer. The owner's text then goes to the place's persona as [`OwnerText`],
//! through [`PersonaHost::converse`]: the same service, the same permission flow and the same
//! owner source as the web app's messages.
//!
//! Each place has one conversation of its own, its active thread: a conversation of the persona
//! that Telegram alone starts (at the first message there), continues, and `/new` closes. A
//! closed thread is an ordinary conversation of the persona in the web app, which can continue
//! it; Telegram never resumes it. A turn never blocks the channel: places are served side by
//! side, and a message for a place whose previous turn still runs, or whose thread waits on a
//! permission card, is not delivered and is answered with why (no text is ever read as an answer
//! to a card).
//!
//! State (`data/telegram-state.json`): the next update to read, the active thread of each place
//! and what notifications already said. The offset is saved before an update is handled, so an
//! update is handled at most once, across restarts too; a message older than [`STALE`] is not
//! answered, and the first start skips whatever waited before it (the whole pending queue,
//! through the latest update). The bot token is never written, logged or put in an error: a
//! request error is reported without its URL.
//!
//! A `sendMessage` the Bot API refuses with 429 is retried after the `retry_after` it names, a
//! few times at most and only for waits up to [`MAX_RETRY_WAIT`]; past that the answer is
//! dropped and logged, never retried for long.
//!
//! With `notify` on, the channel also tells the owner's private chat, in one line per event, that
//! a workflow run failed or timed out or that an effect's outcome is unknown (an incident to
//! resolve in the web app). Lines carry no message text and no data, only the workflow id and
//! the cause; events are grouped into one message, and at most `max_per_hour` messages go out
//! per hour (the rest wait for the next one). What already existed when notifications were first
//! switched on is never announced.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, SystemTime};

use assistant_api::web::{RunQuery, TaskQuery};
use assistant_engine::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::task::JoinSet;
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
/// How many times one `sendMessage` is tried when the Bot API answers 429.
const SEND_ATTEMPTS: u32 = 3;
/// The longest `retry_after` the channel waits for; a longer one drops the answer.
const MAX_RETRY_WAIT: Duration = Duration::from_secs(30);
/// The id Telegram gives a forum's General topic; a message there may or may not carry it.
const GENERAL_TOPIC: i64 = 1;
/// A notification budget is counted over this window, in seconds.
const NOTIFY_WINDOW: u64 = 3600;
/// The notification messages per hour when the file names no bound.
const NOTIFY_PER_HOUR: u32 = 6;
/// The largest bound the file may name.
const NOTIFY_MAX_PER_HOUR: u32 = 60;
/// The most event lines in one notification; the rest is counted in a last line.
const NOTIFY_LINES: usize = 10;
/// How many announced events the state remembers, newest last.
const NOTIFIED_KEPT: usize = 500;
/// How many of each kind of event one scan reads, newest first.
const ALERT_SCAN: u32 = 50;
/// The key of the private chat's thread in the state.
const PRIVATE: &str = "private";
/// The key of the forum's General topic's thread in the state.
const GENERAL: &str = "forum:general";

/// What the opt-in file looks like, in an error.
const SHAPE: &str = "expected {\"owner_user_id\": <number>, \"chat_id\": <number>, \
    \"forum\": {\"chat_id\": <number>, \"topics\": {\"<topic id>\": \"<persona>\"}}, \
    \"notify\": {\"enabled\": <true|false>, \"max_per_hour\": <number>}}; chat_id, forum and \
    notify are optional";

/// `config/telegram.json` as written, before it is checked.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    owner_user_id: i64,
    #[serde(default)]
    chat_id: Option<i64>,
    #[serde(default)]
    forum: Option<RawForum>,
    #[serde(default)]
    notify: Option<RawNotify>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawForum {
    chat_id: i64,
    #[serde(default)]
    topics: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawNotify {
    #[serde(default)]
    enabled: bool,
    #[serde(default = "default_per_hour")]
    max_per_hour: u32,
}

fn default_per_hour() -> u32 {
    NOTIFY_PER_HOUR
}

/// `config/telegram.json`: who the owner is and where they talk to the assistant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelegramConfig {
    /// The owner's numeric Telegram user id.
    pub owner_user_id: i64,
    /// The private chat with the bot, the Coordinator's (its id is the owner's user id).
    pub private_chat: Option<i64>,
    /// The forum supergroup, when the owner uses one.
    pub forum: Option<ForumConfig>,
    pub notify: NotifyConfig,
}

/// The owner's forum supergroup and the persona each of its topics talks to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForumConfig {
    /// The supergroup's id (a negative number, `-100…`).
    pub chat_id: i64,
    /// Topic id to persona id. The General topic is not here: it is the Coordinator's.
    pub topics: BTreeMap<i64, String>,
}

/// Whether, and how often, the channel tells the owner's private chat about failures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotifyConfig {
    pub enabled: bool,
    /// The most notification messages per hour.
    pub max_per_hour: u32,
}

impl Default for NotifyConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            max_per_hour: NOTIFY_PER_HOUR,
        }
    }
}

/// Reads the opt-in file: `None` when it is absent.
///
/// # Errors
/// An unreadable or malformed file, a non-positive owner id, a private chat that is not the
/// owner's (a private chat's id is the user's id), no place to talk in, a forum that is not a
/// supergroup id, a topic id that is not a whole number above 1 or names no persona, or a
/// notification bound outside 1 to 60. A topic's persona is checked against the host's own
/// personas when the channel is built ([`PersonaHost::telegram`]).
pub fn config(config_dir: &Path) -> Result<Option<TelegramConfig>, String> {
    let path = config_dir.join(CONFIG_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    // The parse error names where it stopped, never what it read: a misplaced token must not
    // come back out in a message.
    let raw: RawConfig = serde_json::from_str(&text).map_err(|error| {
        format!(
            "{}: {SHAPE} (line {}, column {})",
            path.display(),
            error.line(),
            error.column()
        )
    })?;
    let shown = path.display();
    if raw.owner_user_id <= 0 {
        return Err(format!(
            "{shown}: owner_user_id is a positive number, the owner's Telegram user id"
        ));
    }
    if raw.chat_id.is_some_and(|chat| chat != raw.owner_user_id) {
        return Err(format!(
            "{shown}: the chat is the owner's private chat with the bot: chat_id equals \
             owner_user_id, a positive number"
        ));
    }
    if raw.chat_id.is_none() && raw.forum.is_none() {
        return Err(format!(
            "{shown}: name the owner's private chat (chat_id), a forum, or both"
        ));
    }
    let forum = raw
        .forum
        .map(|forum| {
            if forum.chat_id >= 0 {
                return Err(format!(
                    "{shown}: forum.chat_id is a supergroup's id, a negative number (-100…)"
                ));
            }
            let mut topics = BTreeMap::new();
            for (key, persona) in forum.topics {
                let topic = key
                    .parse::<i64>()
                    .ok()
                    .filter(|topic| *topic > GENERAL_TOPIC)
                    .ok_or_else(|| {
                        format!(
                            "{shown}: a forum topic id is a whole number above 1 (the General \
                             topic is the Coordinator's and is not declared)"
                        )
                    })?;
                let persona = persona.trim();
                if persona.is_empty() {
                    return Err(format!("{shown}: forum topic {topic} must name a persona"));
                }
                topics.insert(topic, persona.to_owned());
            }
            Ok(ForumConfig {
                chat_id: forum.chat_id,
                topics,
            })
        })
        .transpose()?;
    let notify = match raw.notify {
        None => NotifyConfig::default(),
        Some(notify) if (1..=NOTIFY_MAX_PER_HOUR).contains(&notify.max_per_hour) => NotifyConfig {
            enabled: notify.enabled,
            max_per_hour: notify.max_per_hour,
        },
        Some(_) => {
            return Err(format!(
                "{shown}: notify.max_per_hour is between 1 and {NOTIFY_MAX_PER_HOUR}"
            ));
        }
    };
    Ok(Some(TelegramConfig {
        owner_user_id: raw.owner_user_id,
        private_chat: raw.chat_id,
        forum,
        notify,
    }))
}

/// The conversation Telegram continues in one place: which persona's, and which session.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Thread {
    persona: String,
    session: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct State {
    /// The next update id to read; `None` before the first start.
    offset: Option<i64>,
    /// The Coordinator's active thread in the private chat, as the first version stored it
    /// (before places had threads of their own); moved into `threads` when read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thread: Option<String>,
    /// The active thread of each place, by key (`private`, `forum:general`, `forum:topic:<id>`).
    #[serde(default)]
    threads: BTreeMap<String, Thread>,
    /// The events a notification already announced; `None` until notifications are first on,
    /// when what exists is recorded without being announced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    notified: Option<Vec<String>>,
    /// When (unix seconds) the notification messages of the last hour went out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    notices: Vec<u64>,
}

/// A failure the channel reports, never holding the token.
#[derive(Debug, thiserror::Error)]
pub enum ChannelError {
    #[error("Telegram request failed: {0}")]
    Request(String),
    #[error("Telegram answered: {0}")]
    Api(String),
    #[error("Telegram asked to wait {0:?}")]
    RateLimited(Duration),
    #[error("the channel's state at {0}: {1}")]
    State(PathBuf, String),
    #[error("reading the engine's failures: {0}")]
    Alerts(String),
    #[error("the assistant is stopping")]
    Stopped,
}

/// Where a message goes: a chat, and a forum topic in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Target {
    chat_id: i64,
    topic: Option<i64>,
}

/// A place the owner writes in, and who answers there.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Place {
    /// Its thread's key in the state.
    key: String,
    persona: Persona,
    target: Target,
}

/// The owner's text in one place, and when it was sent.
#[derive(Debug)]
struct Incoming {
    place: Place,
    text: String,
    sent: SystemTime,
}

/// One thing the owner is told about: a stable key, so it is told once, and its line.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Alert {
    key: String,
    line: String,
}

struct Inner {
    config: TelegramConfig,
    /// The forum's topics, each with the persona it talks to.
    topics: BTreeMap<i64, Persona>,
    token: String,
    api: String,
    poll: Duration,
    client: reqwest::Client,
    state: PathBuf,
    host: Weak<HostCore>,
    /// Where failures are read for notifications; set by [`TelegramChannel::with_engine`].
    engine: OnceLock<Engine>,
    /// Held while the state is read, changed and written, so concurrent turns never lose each
    /// other's change.
    io: Mutex<()>,
    /// The keys of the places whose turn is running.
    busy: Mutex<HashSet<String>>,
}

/// The owner's Telegram channel to the personas.
pub struct TelegramChannel {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for TelegramChannel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TelegramChannel")
            .field("config", &self.inner.config)
            .finish_non_exhaustive()
    }
}

impl PersonaHost {
    /// The owner's Telegram channel over this host, when `config/telegram.json` opts in and
    /// `token` (the bot token, from [`TOKEN_ENV`]) is given; `Ok(None)` otherwise, nothing read
    /// from Telegram.
    ///
    /// # Errors
    /// A malformed opt-in file, a topic naming a persona this host does not run, or the file
    /// without a token.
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
        let mut topics = BTreeMap::new();
        for (topic, id) in config.forum.iter().flat_map(|forum| &forum.topics) {
            let Some(persona) = core.services.keys().find(|p| p.id() == id) else {
                let known: Vec<&str> = core.services.keys().map(Persona::id).collect();
                return Err(format!(
                    "{CONFIG_FILE}: forum topic {topic} names the persona \"{}\", which this host \
                     does not run (it runs: {})",
                    clip(id, 40),
                    known.join(", ")
                ));
            };
            topics.insert(*topic, persona.clone());
        }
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
            inner: Arc::new(Inner {
                config,
                topics,
                token: token.trim().to_owned(),
                api: api.trim_end_matches('/').to_owned(),
                poll,
                client,
                state: core.dirs.data_dir.join(STATE_FILE),
                host: Arc::downgrade(core),
                engine: OnceLock::new(),
                io: Mutex::new(()),
                busy: Mutex::default(),
            }),
        }))
    }
}

impl TelegramChannel {
    /// Gives the channel the engine whose failures it announces when `notify` is on. Without
    /// it, nothing is ever announced.
    #[must_use]
    pub fn with_engine(self, engine: Engine) -> Self {
        // Set once, before the channel runs; a second call changes nothing.
        let _ = self.inner.engine.set(engine);
        self
    }

    /// One line saying what the channel does, for the start-up log; no id, no token.
    pub fn summary(&self) -> String {
        let config = &self.inner.config;
        let mut parts = Vec::new();
        if config.private_chat.is_some() {
            parts.push("the owner's private chat".to_owned());
        }
        if let Some(forum) = &config.forum {
            parts.push(format!("a forum with {} topics", forum.topics.len()));
        }
        let notify = if config.notify.enabled {
            format!(
                "failure notifications on (at most {} an hour)",
                config.notify.max_per_hour
            )
        } else {
            "failure notifications off".to_owned()
        };
        format!("answering {}; {notify}", parts.join(" and "))
    }

    /// Polls and answers until the host stops. A turn runs beside the polling, so a long one
    /// never leaves the owner's other messages unread.
    pub async fn run(self) {
        let mut jobs = JoinSet::new();
        loop {
            while jobs.try_join_next().is_some() {}
            match self.inner.read_batch(&mut jobs).await {
                Ok(_) => {}
                Err(ChannelError::Stopped) => return,
                Err(ChannelError::RateLimited(wait)) => {
                    tokio::time::sleep(wait.clamp(RETRY, MAX_RETRY_WAIT)).await;
                }
                Err(error) => {
                    tracing::warn!(%error, "Telegram channel");
                    tokio::time::sleep(RETRY).await;
                }
            }
            self.inner.notify().await;
        }
    }

    /// Reads one batch of updates, handles each, waits for their turns and then announces any
    /// new failure; returns how many were the owner's messages it delivered or answered.
    ///
    /// # Errors
    /// A failed request, an unreadable state, or a stopped host.
    pub async fn poll_once(&self) -> Result<usize, ChannelError> {
        let mut jobs = JoinSet::new();
        let handled = self.inner.read_batch(&mut jobs).await?;
        while jobs.join_next().await.is_some() {}
        self.inner.notify().await;
        Ok(handled)
    }

    /// [`TelegramChannel::poll_once`] without waiting for the turns it starts, which stay in
    /// `jobs`: what [`TelegramChannel::run`] does, so a test can see the channel read on while
    /// a turn runs.
    ///
    /// # Errors
    /// As [`TelegramChannel::poll_once`].
    #[doc(hidden)]
    pub async fn poll_detached(&self, jobs: &mut JoinSet<()>) -> Result<usize, ChannelError> {
        self.inner.read_batch(jobs).await
    }
}

impl Inner {
    /// Reads one batch of updates and starts a job for each of the owner's messages; returns how
    /// many it started a job for.
    async fn read_batch(self: &Arc<Self>, jobs: &mut JoinSet<()>) -> Result<usize, ChannelError> {
        if self.host.strong_count() == 0 {
            return Err(ChannelError::Stopped);
        }
        let Some(offset) = self.load()?.offset else {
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
            self.update_state(|state| state.offset = Some(next))?;
            return Ok(0);
        };
        let mut handled = 0;
        for update in self.updates(Some(offset), self.poll).await? {
            let Some(id) = update_id(&update) else {
                continue;
            };
            // Saved before the update is handled: it is never handled twice.
            let fresh = self.update_state(|state| {
                let fresh = state.offset.is_none_or(|next| id >= next);
                if fresh {
                    state.offset = Some(id + 1);
                }
                fresh
            })?;
            if !fresh {
                continue;
            }
            let Some(message) = self.owners(&update) else {
                continue;
            };
            if SystemTime::now()
                .duration_since(message.sent)
                .is_ok_and(|age| age > STALE)
            {
                continue;
            }
            self.dispatch(message, jobs);
            handled += 1;
        }
        Ok(handled)
    }

    /// The owner's text in `update` and the place it was written in, if the update is the
    /// owner's own message in the private chat or in one of the forum's declared topics (or its
    /// General topic).
    fn owners(&self, update: &Value) -> Option<Incoming> {
        let message = update.get("message")?;
        let chat = message.get("chat")?;
        let from = message.get("from")?;
        let relayed = [
            "forward_origin",
            "forward_from",
            "forward_from_chat",
            "forward_date",
            "is_automatic_forward",
            "via_bot",
            "sender_chat",
        ]
        .iter()
        .any(|field| message.get(field).is_some());
        let person =
            from["id"].as_i64() == Some(self.config.owner_user_id) && from["is_bot"] != true;
        if !person || relayed {
            return None;
        }
        let chat_id = chat["id"].as_i64()?;
        let place = if chat["type"] == "private" && Some(chat_id) == self.config.private_chat {
            Place {
                key: PRIVATE.to_owned(),
                persona: Persona::Coordinator,
                target: Target {
                    chat_id,
                    topic: None,
                },
            }
        } else if chat["type"] == "supergroup"
            && self.config.forum.as_ref().map(|forum| forum.chat_id) == Some(chat_id)
        {
            // A message carries its topic only when `is_topic_message` says it was written in
            // one: a reply written in the General topic can carry the id of the message it
            // answers, which may be any number, a declared topic's among them.
            let topic = if message["is_topic_message"] == true {
                Some(message["message_thread_id"].as_i64()?)
            } else {
                None
            };
            match topic.filter(|topic| *topic != GENERAL_TOPIC) {
                None => Place {
                    key: GENERAL.to_owned(),
                    persona: Persona::Coordinator,
                    target: Target {
                        chat_id,
                        topic: None,
                    },
                },
                Some(topic) => Place {
                    key: format!("forum:topic:{topic}"),
                    persona: self.topics.get(&topic)?.clone(),
                    target: Target {
                        chat_id,
                        topic: Some(topic),
                    },
                },
            }
        } else {
            return None;
        };
        let text = message.get("text")?.as_str()?.trim().to_owned();
        let sent = SystemTime::UNIX_EPOCH + Duration::from_secs(message.get("date")?.as_u64()?);
        (!text.is_empty()).then_some(Incoming { place, text, sent })
    }

    /// Starts the job that answers `message`: its turn when the place is free, else the
    /// explanation that it is not. The place is claimed here, before the job runs, so two
    /// messages of one batch never run two turns in one conversation.
    fn dispatch(self: &Arc<Self>, message: Incoming, jobs: &mut JoinSet<()>) {
        let Incoming { place, text, .. } = message;
        let this = Arc::clone(self);
        let claimed = self
            .busy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(place.key.clone());
        if !claimed {
            jobs.spawn(async move {
                let said = "Not delivered: the previous message in this conversation is still \
                            being worked on. Its answer comes here, or in the web app if it takes \
                            more than 5 minutes. Write again once it has.";
                if let Err(error) = this.send(&place.target, said).await {
                    tracing::warn!(%error, "a Telegram notice was not delivered");
                }
            });
            return;
        }
        let claim = Claim {
            inner: Arc::clone(self),
            key: place.key.clone(),
        };
        jobs.spawn(async move {
            let _claim = claim;
            if let Err(error) = this.handle(&place, text).await {
                tracing::warn!(%error, "a Telegram message was not answered");
            }
        });
    }

    async fn handle(&self, place: &Place, text: String) -> Result<(), ChannelError> {
        let core = self.host.upgrade().ok_or(ChannelError::Stopped)?;
        let host = PersonaHost::from_core(core);
        let persona = &place.persona;
        let Some(service) = host.service(persona) else {
            return self
                .send(&place.target, "Not delivered: this persona is not running.")
                .await;
        };
        // A thread belongs to the persona that started it: a topic pointed at another persona
        // since starts afresh.
        let thread = self
            .load()?
            .threads
            .get(&place.key)
            .filter(|thread| thread.persona == persona.id())
            .and_then(|thread| thread.session.parse::<SessionId>().ok());
        if is_new(&text) {
            if let Some(id) = thread {
                // Stopped, not deleted: it stays in the web app's history, where it can go on.
                let _ = service.close_session(id).await;
            }
            self.update_state(|state| {
                state.threads.remove(&place.key);
            })?;
            return self
                .send(
                    &place.target,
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
                format!(
                    "the {persona} conversation waits for your answer to a permission card or a \
                     question. Open it in the web app, answer there (approve or refuse), then \
                     write again here. Nothing written here answers a card"
                )
            } else {
                format!(
                    "the {persona} conversation is still working on an earlier turn. Its answer \
                     will be in the web app; write again here once it is done"
                )
            };
            return self
                .send(&place.target, &format!("Not delivered: {why}."))
                .await;
        }
        let reply = host
            .converse(persona, thread, &OwnerText::authenticated(text), TURN)
            .await;
        let answer = match reply {
            Ok(reply) => {
                self.update_state(|state| {
                    state.threads.insert(
                        place.key.clone(),
                        Thread {
                            persona: persona.id().to_owned(),
                            session: reply.session_id.to_string(),
                        },
                    );
                })?;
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
        self.send(&place.target, &answer).await
    }

    /// Announces the failures not announced yet, when `notify` is on and the engine is known.
    /// A failure here is logged: the channel goes on answering.
    async fn notify(&self) {
        if let Err(error) = self.notify_once().await {
            tracing::warn!(%error, "Telegram notification");
        }
    }

    async fn notify_once(&self) -> Result<(), ChannelError> {
        let notify = self.config.notify;
        let Some(engine) = self.engine.get().filter(|_| notify.enabled).cloned() else {
            return Ok(());
        };
        let found = tokio::task::spawn_blocking(move || alerts(&engine))
            .await
            .map_err(|_| ChannelError::Alerts("the read stopped".into()))??;
        let now = unix_now();
        let announce = self.update_state(|state| {
            let Some(seen) = &mut state.notified else {
                // First time on: what already failed is the owner's to find in the web app, not
                // a burst of old news.
                state.notified = Some(found.iter().map(|alert| alert.key.clone()).collect());
                return None;
            };
            let fresh: Vec<&Alert> = found
                .iter()
                .filter(|alert| !seen.contains(&alert.key))
                .collect();
            state
                .notices
                .retain(|at| now.saturating_sub(*at) < NOTIFY_WINDOW);
            if fresh.is_empty()
                || state.notices.len() >= usize::try_from(notify.max_per_hour).unwrap_or(usize::MAX)
            {
                // Over the hour's budget the events stay unannounced; the next message that may
                // go out carries them all.
                return None;
            }
            // Marked before it is sent: an announcement is made at most once.
            seen.extend(fresh.iter().map(|alert| alert.key.clone()));
            let excess = seen.len().saturating_sub(NOTIFIED_KEPT);
            seen.drain(..excess);
            state.notices.push(now);
            let mut lines: Vec<String> = fresh
                .iter()
                .take(NOTIFY_LINES)
                .map(|alert| alert.line.clone())
                .collect();
            if fresh.len() > NOTIFY_LINES {
                lines.push(format!(
                    "and {} more: see the web app.",
                    fresh.len() - NOTIFY_LINES
                ));
            }
            Some(lines.join("\n"))
        })?;
        if let Some(text) = announce {
            let target = Target {
                chat_id: self.config.owner_user_id,
                topic: None,
            };
            self.send(&target, &text).await?;
        }
        Ok(())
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

    /// Sends `text` to `target`, in parts within Telegram's limit.
    async fn send(&self, target: &Target, text: &str) -> Result<(), ChannelError> {
        let text = if text.trim().is_empty() {
            "(no text answer)"
        } else {
            text
        };
        let chars: Vec<char> = text.chars().collect();
        for part in chars.chunks(CHUNK) {
            let part: String = part.iter().collect();
            self.send_part(target, &part).await?;
        }
        Ok(())
    }

    /// One `sendMessage`, tried again after the wait the Bot API names when it answers 429
    /// (the bot sends too fast): [`SEND_ATTEMPTS`] times at most, and not at all when the wait
    /// is longer than [`MAX_RETRY_WAIT`], where the answer is dropped instead of held.
    async fn send_part(&self, target: &Target, part: &str) -> Result<(), ChannelError> {
        let mut body = json!({"chat_id": target.chat_id, "text": part});
        if let Some(topic) = target.topic {
            body["message_thread_id"] = json!(topic);
        }
        let mut attempt = 1;
        loop {
            match self.call("sendMessage", &body).await {
                Err(ChannelError::RateLimited(wait))
                    if attempt < SEND_ATTEMPTS && wait <= MAX_RETRY_WAIT =>
                {
                    attempt += 1;
                    tokio::time::sleep(wait).await;
                }
                other => return other.map(|_| ()),
            }
        }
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
        let status = response.status();
        let answer: Value = response
            .json()
            .await
            .map_err(|e| ChannelError::Request(e.without_url().to_string()))?;
        if answer["ok"] != true {
            if status.as_u16() == 429 || answer["error_code"] == 429 {
                let wait = answer["parameters"]["retry_after"].as_u64().unwrap_or(1);
                return Err(ChannelError::RateLimited(Duration::from_secs(wait)));
            }
            let description = answer["description"].as_str().unwrap_or("not ok");
            return Err(ChannelError::Api(format!(
                "{method}: {}",
                description.replace(&self.token, "[token]")
            )));
        }
        Ok(answer["result"].clone())
    }

    fn load(&self) -> Result<State, ChannelError> {
        let mut state: State = match std::fs::read_to_string(&self.state) {
            Ok(text) => serde_json::from_str(&text)
                .map_err(|e| ChannelError::State(self.state.clone(), e.to_string()))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => State::default(),
            Err(error) => return Err(ChannelError::State(self.state.clone(), error.to_string())),
        };
        if let Some(session) = state.thread.take() {
            state.threads.entry(PRIVATE.to_owned()).or_insert(Thread {
                persona: Persona::Coordinator.id().to_owned(),
                session,
            });
        }
        Ok(state)
    }

    /// Reads the state, applies `change` and writes it back, as one step no other turn can
    /// interleave with.
    fn update_state<T>(&self, change: impl FnOnce(&mut State) -> T) -> Result<T, ChannelError> {
        let _io = self.io.lock().unwrap_or_else(|e| e.into_inner());
        let mut state = self.load()?;
        let result = change(&mut state);
        let bytes = serde_json::to_vec(&state).expect("the state serializes");
        crate::persona_editor::write_atomically(&self.state, &bytes)
            .map_err(|e| ChannelError::State(self.state.clone(), e.to_string()))?;
        Ok(result)
    }
}

/// A place's claim on its running turn, released when the turn's job ends, whatever way.
struct Claim {
    inner: Arc<Inner>,
    key: String,
}

impl Drop for Claim {
    fn drop(&mut self) {
        self.inner
            .busy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.key);
    }
}

/// The failures the owner is told about, oldest first: runs that failed or timed out, and the
/// incidents of effects whose outcome is unknown. Each line holds an id and a cause, never data
/// a run handled.
fn alerts(engine: &Engine) -> Result<Vec<Alert>, ChannelError> {
    let failed = |error: assistant_engine::EngineError| ChannelError::Alerts(error.to_string());
    let mut found = Vec::new();
    for (state, shown) in [("failed", "failed"), ("timed_out", "timed out")] {
        let page = engine
            .runs(&RunQuery {
                state: Some(state.to_owned()),
                limit: Some(ALERT_SCAN),
                ..RunQuery::default()
            })
            .map_err(failed)?;
        for run in page.items.into_iter().rev() {
            let cause = run.failure_cause.as_deref().unwrap_or(state);
            found.push(Alert {
                key: format!("run:{}", run.id),
                line: format!(
                    "Run {shown}: {} (cause: {}).",
                    clip(&run.workflow_id, 60),
                    clip(cause, 40)
                ),
            });
        }
    }
    let page = engine
        .tasks(&TaskQuery {
            category: Some("effect_recovery".to_owned()),
            limit: Some(ALERT_SCAN),
            ..TaskQuery::default()
        })
        .map_err(failed)?;
    for task in page
        .items
        .into_iter()
        .rev()
        .filter(|t| t.kind == "incident")
    {
        found.push(Alert {
            key: format!("incident:{}", task.id),
            line: format!(
                "Incident: an effect's outcome is unknown ({}); resolve it in the web app.",
                clip(&task.id, 60)
            ),
        });
    }
    Ok(found)
}

/// `text` without control characters, cut to `max` characters.
fn clip(text: &str, max: usize) -> String {
    text.chars().filter(|c| !c.is_control()).take(max).collect()
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

fn update_id(update: &Value) -> Option<i64> {
    update.get("update_id")?.as_i64()
}

/// Whether `text` is the `/new` command, alone or addressed to the bot.
fn is_new(text: &str) -> bool {
    let command = text.split_whitespace().next().unwrap_or_default();
    command == "/new" || command.starts_with("/new@")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(text: &str) -> Result<Option<TelegramConfig>, String> {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE), text).unwrap();
        config(dir.path())
    }

    #[test]
    fn the_first_versions_file_still_opts_in_with_notifications_off() {
        let config = written(r#"{"owner_user_id": 7, "chat_id": 7}"#)
            .unwrap()
            .unwrap();
        assert_eq!(config.private_chat, Some(7));
        assert_eq!(config.forum, None);
        assert_eq!(config.notify, NotifyConfig::default());
        assert!(!config.notify.enabled);
    }

    #[test]
    fn a_forum_names_its_topics_and_notifications_are_opt_in() {
        let config = written(
            r#"{"owner_user_id": 7, "forum": {"chat_id": -1005, "topics": {"3": "budget"}},
                "notify": {"max_per_hour": 2}}"#,
        )
        .unwrap()
        .unwrap();
        assert_eq!(config.private_chat, None);
        let forum = config.forum.unwrap();
        assert_eq!(forum.chat_id, -1005);
        assert_eq!(forum.topics, BTreeMap::from([(3, "budget".to_owned())]));
        assert_eq!(
            config.notify,
            NotifyConfig {
                enabled: false,
                max_per_hour: 2
            }
        );
    }

    #[test]
    fn a_file_that_cannot_work_is_refused_without_echoing_what_it_held() {
        for bad in [
            r#"{"owner_user_id": 7}"#,
            r#"{"owner_user_id": 7, "chat_id": 8}"#,
            r#"{"owner_user_id": 7, "forum": {"chat_id": 5}}"#,
            r#"{"owner_user_id": 7, "forum": {"chat_id": -5, "topics": {"1": "ops"}}}"#,
            r#"{"owner_user_id": 7, "forum": {"chat_id": -5, "topics": {"x": "ops"}}}"#,
            r#"{"owner_user_id": 7, "forum": {"chat_id": -5, "topics": {"3": " "}}}"#,
            r#"{"owner_user_id": 7, "chat_id": 7, "notify": {"enabled": true, "max_per_hour": 0}}"#,
            r#"{"owner_user_id": 7, "chat_id": 7, "notify": {"max_per_hour": 61}}"#,
            r#"{"owner_user_id": 7, "chat_id": 7, "token": "123:secret"}"#,
            r#"{"owner_user_id": "123:secret", "chat_id": 7}"#,
        ] {
            let error = written(bad).unwrap_err();
            assert!(!error.contains("secret"), "{bad}: {error}");
        }
    }

    #[test]
    fn a_state_of_the_first_version_moves_its_thread_to_the_private_chat() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(STATE_FILE);
        std::fs::write(&path, r#"{"offset": 4, "thread": "ses_old"}"#).unwrap();
        let inner = Inner {
            config: TelegramConfig {
                owner_user_id: 7,
                private_chat: Some(7),
                forum: None,
                notify: NotifyConfig::default(),
            },
            topics: BTreeMap::new(),
            token: "t".into(),
            api: String::new(),
            poll: Duration::ZERO,
            client: reqwest::Client::new(),
            state: path,
            host: Weak::new(),
            engine: OnceLock::new(),
            io: Mutex::new(()),
            busy: Mutex::default(),
        };
        let state = inner.load().unwrap();
        assert_eq!(state.offset, Some(4));
        let thread = &state.threads[PRIVATE];
        assert_eq!(
            (thread.persona.as_str(), thread.session.as_str()),
            ("coordinator", "ses_old")
        );
        inner.update_state(|_| ()).unwrap();
        let after = std::fs::read_to_string(&inner.state).unwrap();
        assert!(!after.contains("\"thread\":\"ses_old\""), "{after}");
    }

    #[test]
    fn an_alert_line_holds_no_control_characters_and_is_bounded() {
        let long = format!("wf\n{}", "x".repeat(200));
        let line = clip(&long, 60);
        assert_eq!(line.chars().count(), 60);
        assert!(!line.contains('\n'));
    }
}
