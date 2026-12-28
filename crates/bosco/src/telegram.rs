//! The owner's Telegram channel to the personas: opt-in, off unless `config/telegram.json` names
//! the owner and where they write, and `serve` is given the bot token in its environment
//! ([`TOKEN_ENV`]). Without that file nothing here runs and Telegram is never contacted.
//!
//! The channel long-polls the Bot API (`getUpdates`) and answers with `sendMessage`, over the
//! crate's `reqwest`. Two places count, both the owner's alone:
//!
//! - the private chat with the bot (`chat_id`): Bosco's;
//! - one forum supergroup (`forum`): each declared topic talks to its persona, and the General
//!   topic, which has no id of its own, to Bosco. A topic the file does not declare is
//!   ignored without an answer.
//!
//! Reading a message or a button: `telegram/place.rs` says whether it is his and where it is,
//! `telegram/conversation.rs` carries it to the persona and follows what the conversation says.
//! No turn is waited for, and the channel holds no question, so a button answers after a restart.
//!
//! State (`data/telegram-state.json`): the next update to read, the conversation of each place
//! with the last event shown and its questions not settled, and the task results already sent. The
//! offset is saved before an update is handled, so an
//! update is handled at most once, across restarts too; a message older than [`STALE`] is not
//! answered, and the first start skips whatever waited before it (the whole pending queue,
//! through the latest update). The bot token is never written, logged or put in an error: a
//! request error is reported without its URL.
//!
//! A `sendMessage` the Bot API refuses with 429 is retried after the `retry_after` it names, a
//! few times at most and only for waits up to [`MAX_RETRY_WAIT`]; one that found no connection
//! is retried as many times. Past that the answer is dropped and logged, never retried for long.
//! An automatic notice that never left is kept for the next sweep; one whose outcome is unknown
//! is not repeated.
//!
//! What Bosco sends on its own is `telegram/outbound.rs`; the questions of workflows and apps are
//! `telegram/run_questions.rs`, an outside agent's `telegram/agent_questions.rs`.

mod admin;
mod agent_questions;
mod bot;
mod config;
mod conversation;
mod media;
mod messages;
mod outbound;
mod phone_question;
mod place;
mod run_questions;
mod state;

pub use admin::{OuterSource, OuterToken, SetupError, TelegramRuntime, outer_token};
pub use bot::{API_ENV, ChannelError};
pub use config::{CONFIG_FILE, ForumConfig, TOKEN_ENV, TOKEN_SECRET, TelegramConfig, config};
pub(crate) use config::{check_hh_mm, configured_channel_enabled, hh_mm_minutes, web_app_url};
pub(crate) use messages::reaches_him;
#[cfg(test)]
pub(crate) use messages::{test_channel, test_press_silence};
pub(crate) use phone_question::{shown_call, shown_line};
pub(crate) use run_questions::settled_question_fr;
pub(crate) use state::skip_replayed;

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, SystemTime};

use bosco_core::time::zone::{OwnerZone, Zone};
use bosco_engine::Engine;
use serde_json::{Value, json};
use tokio::task::JoinSet;

use crate::persona_host::{HostCore, PersonaHost};
use crate::personas::Persona;
use bot::{BotError, api_override, bot_api, bot_call, bot_client};
use config::{parse, unknown_persona};
use place::Said;

/// The channel's state, in Bosco's data directory.
const STATE_FILE: &str = "telegram-state.json";

/// How long one `getUpdates` waits for a message.
const POLL: Duration = Duration::from_secs(25);
/// A message older than this when read is not answered: it waited while the host was off.
const STALE: Duration = Duration::from_secs(600);
/// The most characters of one Telegram message (the API's limit is 4096).
const CHUNK: usize = 4000;
/// How long to wait after a failed poll, or before another try of what did not leave.
const RETRY: Duration = Duration::from_secs(5);
/// How many times one `sendMessage` is tried when the Bot API answers 429 or cannot be reached.
const SEND_ATTEMPTS: u32 = 3;
/// The longest `retry_after` the channel waits for; a longer one drops the answer.
const MAX_RETRY_WAIT: Duration = Duration::from_secs(30);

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
    /// Where questions, results and messages are read; set by [`TelegramChannel::with_engine`].
    engine: OnceLock<Engine>,
    /// Held while the state is read, changed and written, so concurrent turns never lose each
    /// other's change.
    /// Shared with the channel that replaces this one: they write the same state file.
    io: Arc<Mutex<()>>,
    /// Held while a place's conversation is opened. Shared too: the former channel may be at it.
    opening: Arc<tokio::sync::Mutex<()>>,
    /// Held over a pass of the follower. Shared too: the former channel may be sending.
    following: Arc<tokio::sync::Mutex<()>>,
    /// The wall clock a waiting message ages on; `SystemTime::now` unless a test fixes it.
    now: Arc<dyn Fn() -> SystemTime + Send + Sync>,
    /// The pause before another try after a failure; [`RETRY`] unless a test shortens it.
    retry: Duration,
    /// How long one file may take to arrive.
    download_timeout: Duration,
    before_submit: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Shared with the channel that replaces this one, which may read the rest of an album.
    albums: Arc<Mutex<media::Albums>>,
    /// The receipts this process wrote: any other was left by one that stopped.
    ours: Arc<Mutex<HashSet<i64>>>,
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
    /// `token` (the bot token, from [`TOKEN_ENV`]) is given; `Ok(None)` without the file or when
    /// it says `"enabled": false`, nothing read from Telegram. `api` is the Bot API override from [`API_ENV`] (`var_os`), when set.
    ///
    /// # Errors
    /// A malformed opt-in file, a topic naming a persona this host does not run, a refused or
    /// non-Unicode `api` override, or the file without a token.
    pub fn telegram(
        &self,
        token: Option<String>,
        api: Option<OsString>,
    ) -> Result<Option<TelegramChannel>, String> {
        let core = self.core();
        if !config(&core.dirs.config_dir)?.is_some_and(|config| config.enabled) {
            return Ok(None);
        }
        let api = bot_api(api_override(api)?)?;
        self.telegram_at(token, &api, POLL)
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
        let Some(config) = config(&core.dirs.config_dir)?.filter(|config| config.enabled) else {
            return Ok(None);
        };
        let mut topics = BTreeMap::new();
        for (topic, id) in config.forum.iter().flat_map(|forum| &forum.topics) {
            let served = core.services();
            let Some((persona, _)) = served.iter().find(|(p, _)| p.id() == id) else {
                return Err(unknown_persona(
                    *topic,
                    id,
                    served.iter().map(|(p, _)| p.id()),
                ));
            };
            topics.insert(*topic, persona.clone());
        }
        let token = match token.filter(|t| !t.trim().is_empty()) {
            Some(token) => Some(token),
            None => crate::secrets::get(&core.dirs.config_dir, TOKEN_SECRET)
                .map_err(|error| format!("the secret {TOKEN_SECRET} cannot be read: {error}"))?,
        };
        let Some(token) = token.filter(|t| !t.trim().is_empty()) else {
            return Err(format!(
                "{CONFIG_FILE} enables Telegram but neither {TOKEN_ENV} nor the secret \
                 {TOKEN_SECRET} is set"
            ));
        };
        let client = bot_client(poll)?;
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
                io: Arc::default(),
                opening: Arc::default(),
                following: Arc::default(),
                now: Arc::new(SystemTime::now),
                retry: RETRY,
                download_timeout: Duration::from_secs(30),
                before_submit: None,
                albums: Arc::default(),
                ours: Arc::default(),
            }),
        }))
    }
}

impl TelegramChannel {
    /// Gives the channel the engine whose questions, results and messages it sends. Without it,
    /// nothing is ever sent on its own.
    #[must_use]
    pub fn with_engine(self, engine: Engine) -> Self {
        // Set once, before the channel runs; a second call changes nothing.
        let _ = self.inner.engine.set(engine);
        self
    }

    /// Shortens the pause before another try (tests).
    #[doc(hidden)]
    #[must_use]
    pub fn with_retry_pause(mut self, pause: Duration) -> Self {
        if let Some(inner) = Arc::get_mut(&mut self.inner) {
            inner.retry = pause;
        }
        self
    }

    /// Shortens how long one file may take to arrive (tests).
    #[doc(hidden)]
    #[must_use]
    pub fn with_download_timeout(mut self, timeout: Duration) -> Self {
        if let Some(inner) = Arc::get_mut(&mut self.inner) {
            inner.download_timeout = timeout;
        }
        self
    }

    /// Runs once a conversation is open and its images stored, before the turn is sent
    /// (tests).
    #[doc(hidden)]
    #[must_use]
    pub fn with_before_submit(mut self, hook: Arc<dyn Fn() + Send + Sync>) -> Self {
        if let Some(inner) = Arc::get_mut(&mut self.inner) {
            inner.before_submit = Some(hook);
        }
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
        format!("answering {}", parts.join(" and "))
    }

    /// Why Telegram refuses the token, when it does: nothing is sent to anyone to know it. A
    /// Bot API that does not answer refuses nothing; the channel then tries again as it reads.
    async fn refused(&self) -> Option<String> {
        let inner = &self.inner;
        match bot_call(&inner.client, &inner.api, &inner.token, "getMe", &json!({})).await {
            Err(BotError::Refused { description, .. }) => {
                Some(format!("Telegram refuse le jeton du bot ({description})"))
            }
            _ => None,
        }
    }

    /// Takes over what `former`, which reads no more, shares with this channel.
    #[doc(hidden)]
    pub fn succeed(&mut self, former: &TelegramChannel) {
        if let Some(inner) = Arc::get_mut(&mut self.inner) {
            inner.io = Arc::clone(&former.inner.io);
            inner.opening = Arc::clone(&former.inner.opening);
            inner.following = Arc::clone(&former.inner.following);
            inner.albums = Arc::clone(&former.inner.albums);
            inner.ours = Arc::clone(&former.inner.ours);
        }
    }

    /// Polls and answers until the host stops. No turn is waited for, so a long one never leaves
    /// the owner's other messages unread.
    pub async fn run(self) {
        let (_keep, stop) = tokio::sync::watch::channel(false);
        self.run_until(stop).await;
    }

    /// [`TelegramChannel::run`] until `stop` says true. The read under way is given up, which
    /// takes no update from the queue; the turns started go on, and are shown by the next channel.
    async fn run_until(&self, mut stop: tokio::sync::watch::Receiver<bool>) {
        let mut jobs = JoinSet::new();
        // Beside the polling: an agent's question must not wait for the end of a long read.
        // A stop is heeded between two questions, never halfway through sending one.
        let inner = Arc::clone(&self.inner);
        let mut stopping = stop.clone();
        tokio::spawn(async move {
            let Some(mut changed) = inner.host.upgrade().map(|h| h.agent_runs.asks.subscribe())
            else {
                return;
            };
            loop {
                inner.send_agent_questions().await;
                tokio::select! {
                    biased;
                    _ = stopping.wait_for(|stop| *stop) => return,
                    more = changed.changed() => if more.is_err() {
                        return;
                    },
                }
            }
        });
        let inner = Arc::clone(&self.inner);
        let stopping = stop.clone();
        // A task of its own: a stop never waits for what it is sending.
        tokio::spawn(async move { inner.follow_until(stopping).await });
        loop {
            while jobs.try_join_next().is_some() {}
            let read = tokio::select! {
                biased;
                _ = stop.wait_for(|stop| *stop) => break,
                read = self.inner.read_batch(&mut jobs) => read,
            };
            // With Telegram out of reach nothing is sent: a send whose outcome is unknown is not
            // made again. A refusal of the read alone (another reader of the bot) does not hold it.
            let unreachable = matches!(
                read,
                Err(ChannelError::Request(_) | ChannelError::Unreachable(_))
            );
            let wait = match read {
                Ok(_) => None,
                Err(ChannelError::Stopped) => break,
                Err(ChannelError::RateLimited(wait)) => Some(wait.clamp(RETRY, MAX_RETRY_WAIT)),
                Err(error) => {
                    tracing::warn!(%error, "Telegram channel");
                    Some(self.inner.retry)
                }
            };
            if let Some(wait) = wait {
                tokio::select! {
                    biased;
                    _ = stop.wait_for(|stop| *stop) => break,
                    () = tokio::time::sleep(wait) => {}
                }
            }
            if unreachable {
                continue;
            }
            // A stop leaves what is being sent to finish on its own.
            let inner = Arc::clone(&self.inner);
            let due = tokio::spawn(async move { inner.send_due().await });
            tokio::select! {
                biased;
                _ = stop.wait_for(|stop| *stop) => break,
                _ = due => {}
            }
        }
        jobs.detach_all();
    }

    /// Reads one batch of updates, handles each, waits for the turns to end and then shows them
    /// and sends what is due; returns how many were the owner's messages it delivered or answered.
    ///
    /// # Errors
    /// A failed request, an unreadable state, or a stopped host.
    pub async fn poll_once(&self) -> Result<usize, ChannelError> {
        let mut jobs = JoinSet::new();
        let handled = self.inner.read_batch(&mut jobs).await?;
        while jobs.join_next().await.is_some() {}
        self.inner.at_rest().await;
        let (_keep, never) = tokio::sync::watch::channel(false);
        self.inner.follow_all(&never).await;
        self.inner.send_agent_questions().await;
        self.inner.send_due().await;
        Ok(handled)
    }

    /// [`TelegramChannel::poll_once`] without waiting or showing anything; what goes on beside
    /// the polling stays in `jobs`.
    ///
    /// # Errors
    /// As [`TelegramChannel::poll_once`].
    #[doc(hidden)]
    pub async fn poll_detached(&self, jobs: &mut JoinSet<()>) -> Result<usize, ChannelError> {
        self.inner.read_batch(jobs).await
    }
}

impl Inner {
    /// The owner's zone as the engine holds it now; the default one without an engine.
    fn zone(&self) -> (&'static str, &'static dyn Zone) {
        self.engine
            .get()
            .map_or_else(|| OwnerZone::default().get(), Engine::owner_zone)
    }

    /// Reads one batch of updates and handles each of the owner's; returns how many.
    async fn read_batch(self: &Arc<Self>, jobs: &mut JoinSet<()>) -> Result<usize, ChannelError> {
        if self.host.strong_count() == 0 {
            return Err(ChannelError::Stopped);
        }
        let Some(offset) = self.offset()? else {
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
        if let Err(error) = self.tell_lost().await {
            tracing::warn!(%error, "a lost Telegram message was not told");
        }
        let mut handled = 0;
        for update in self.updates(Some(offset), self.poll).await? {
            let Some(id) = update_id(&update) else {
                continue;
            };
            let message = self.incoming(&update).filter(|message| {
                !SystemTime::now()
                    .duration_since(message.sent)
                    .is_ok_and(|age| age > STALE)
            });
            let receipt = message.as_ref().filter(|message| self.to_receive(message));
            let target = receipt.map(|message| message.place.target);
            if target.is_some() {
                self.ours
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(id);
            }
            // Saved before the update is handled, its receipt in the same write: it is never
            // handled twice, and a stop from here on is told.
            let fresh = self.update_state(|state| {
                let fresh = state.offset.is_none_or(|next| id >= next);
                if fresh {
                    state.offset = Some(id + 1);
                    if let Some(target) = target {
                        state.receiving.insert(id, (target.chat_id, target.topic));
                    }
                }
                fresh
            })?;
            if !fresh {
                continue;
            }
            if let Some(callback) = update.get("callback_query") {
                // A callback is answered at most once, like a message, and never blocks the poll.
                self.dispatch_callback(callback.clone(), jobs);
                handled += 1;
                continue;
            }
            let Some(message) = message else {
                continue;
            };
            self.dispatch(message, id, jobs).await;
            handled += 1;
        }
        Ok(handled)
    }

    /// Whether `message` is to be told as lost if a stop comes before it is submitted or refused.
    fn to_receive(&self, message: &place::Incoming) -> bool {
        match &message.said {
            Said::Other(_) => true,
            Said::Text(text) => {
                !text.starts_with('/')
                    && self
                        .albums
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .gathering(&message.place.key)
            }
        }
    }

    /// Starts the job that answers a callback, so the poll never waits on the engine.
    fn dispatch_callback(self: &Arc<Self>, callback: Value, jobs: &mut JoinSet<()>) {
        let this = Arc::clone(self);
        jobs.spawn(async move {
            if let Err(error) = this.handle_callback(&callback).await {
                tracing::warn!(%error, "a Telegram callback was not answered");
            }
        });
    }

    /// never records an answer and never resumes a run twice.
    async fn handle_callback(self: &Arc<Self>, callback: &Value) -> Result<(), ChannelError> {
        if !self.callback_is_owners(callback) {
            return Ok(());
        }
        let Some(message) = callback.get("message") else {
            return Ok(());
        };
        let query_id = callback["id"].as_str().unwrap_or_default().to_owned();
        let Some(data) = callback.get("data").and_then(Value::as_str) else {
            self.answer_callback(&query_id, None).await;
            return Ok(());
        };
        if let Some(extension) = data.strip_prefix(messages::SILENCE) {
            return self.silence(extension, &query_id, message).await;
        }
        if let Some(rest) = data.strip_prefix(conversation::PREFIX) {
            return self.press(rest, &query_id, message).await;
        }
        if let Some(rest) = data.strip_prefix(agent_questions::PREFIX) {
            self.press_agent_question(rest, &query_id, message).await;
            return Ok(());
        }
        self.press_engine_question(data, &query_id, message).await
    }
}

/// `text` without control characters, cut to `max` characters.
fn clip(text: &str, max: usize) -> String {
    text.chars().filter(|c| !c.is_control()).take(max).collect()
}

fn update_id(update: &Value) -> Option<i64> {
    update.get("update_id")?.as_i64()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::bot::API;
    use super::outbound::{result_answer, task_end_line, task_link};
    use super::place::Target;
    use super::*;

    fn written(text: &str) -> Result<Option<TelegramConfig>, String> {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE), text).unwrap();
        config(dir.path())
    }

    #[test]
    fn the_smallest_file_opts_in_to_the_private_chat() {
        let config = written(r#"{"owner_user_id": 7, "chat_id": 7}"#)
            .unwrap()
            .unwrap();
        assert_eq!(config.private_chat, Some(7));
        assert_eq!(config.forum, None);
    }

    #[test]
    fn a_forum_names_its_topics() {
        let config = written(
            r#"{"owner_user_id": 7, "forum": {"chat_id": -1005, "topics": {"3": "budget"}}}"#,
        )
        .unwrap()
        .unwrap();
        assert_eq!(config.private_chat, None);
        let forum = config.forum.unwrap();
        assert_eq!(forum.chat_id, -1005);
        assert_eq!(forum.topics, BTreeMap::from([(3, "budget".to_owned())]));
    }

    #[test]
    fn a_web_url_is_an_http_or_https_address_without_query_or_fragment() {
        for (given, expected) in [
            ("https://bosco.example/", "https://bosco.example"),
            ("https://bosco.example", "https://bosco.example"),
            (
                "http://127.0.0.1:8711/bosco/",
                "http://127.0.0.1:8711/bosco",
            ),
        ] {
            let config = written(&format!(
                r#"{{"owner_user_id": 7, "chat_id": 7, "web_url": "{given}"}}"#
            ))
            .unwrap()
            .unwrap();
            assert_eq!(config.web_url.as_deref(), Some(expected), "{given}");
        }
        for bad in ["ftp://x", "https://x/?a=1", "https://x/#f", "not a url", ""] {
            let error = written(&format!(
                r#"{{"owner_user_id": 7, "chat_id": 7, "web_url": "{bad}"}}"#
            ))
            .unwrap_err();
            assert!(error.contains("web_url"), "{bad}: {error}");
        }
        let absent = written(r#"{"owner_user_id": 7, "chat_id": 7}"#)
            .unwrap()
            .unwrap();
        assert_eq!(absent.web_url, None);
    }

    #[test]
    fn a_finished_task_line_ends_at_the_web_task_page_when_configured() {
        let id = "tâche/1 a-_.!~*'()";
        let line = task_end_line(
            "budget",
            "Pay the invoice",
            "done",
            id,
            Some("https://bosco.example"),
        );
        assert!(
            line.ends_with("https://bosco.example/#taches/t%C3%A2che%2F1%20a-_.!~*'()"),
            "{line}"
        );
        assert!(
            line.starts_with("budget — tâche terminée : Pay the invoice ; "),
            "{line}"
        );
        let unchanged = task_end_line("budget", "Pay the invoice", "done", "task-1", None);
        assert_eq!(
            unchanged,
            "budget — tâche terminée : Pay the invoice ; consultez la tâche dans l’interface web."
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
            r#"{"owner_user_id": 7, "chat_id": 7, "token": "123:secret"}"#,
            r#"{"owner_user_id": "123:secret", "chat_id": 7}"#,
        ] {
            let error = written(bad).unwrap_err();
            assert!(!error.contains("secret"), "{bad}: {error}");
        }
    }

    #[test]
    fn a_clipped_line_holds_no_control_characters_and_is_bounded() {
        let long = format!("wf\n{}", "x".repeat(200));
        let line = clip(&long, 60);
        assert_eq!(line.chars().count(), 60);
        assert!(!line.contains('\n'));
    }

    #[test]
    fn the_bot_api_override_takes_only_a_loopback_http_address() {
        assert_eq!(bot_api(None).unwrap(), API);
        for (given, expected) in [
            ("http://127.0.0.1:9", "http://127.0.0.1:9"),
            ("http://[::1]:9/", "http://[::1]:9"),
        ] {
            assert_eq!(bot_api(Some(given.to_owned())).unwrap(), expected);
        }
        for bad in [
            "https://api.telegram.org",
            "http://example.com:9",
            "http://127.0.0.1.example.com:9",
            "http://user@127.0.0.1:9",
            "http://127.0.0.1:9/x",
            "http://127.0.0.1:9?a=b",
            "ftp://127.0.0.1:9",
            "",
        ] {
            let error = bot_api(Some(bad.to_owned())).unwrap_err();
            assert!(error.contains(API_ENV), "{bad}: {error}");
            assert!(error.contains("loopback http address"), "{bad}: {error}");
        }
    }

    #[test]
    fn telegram_reference_and_answer_boundaries() {
        let base = web_app_url("https://example.org/a/b/").unwrap();
        assert_eq!(
            task_link(&base, "a /?#é"),
            "https://example.org/a/b/#taches/a%20%2F%3F%23%C3%A9"
        );
        let text = "é".repeat(1500);
        assert_eq!(result_answer(&format!("\r\t{text}")), text);
        assert_eq!(
            result_answer(&format!("{text}x")),
            format!("{text}… (suite dans l'interface web)")
        );
        assert_eq!(result_answer("a\nb\u{7f}"), "a\nb");
        for url in ["https://x/?", "http://x/#", "file:///x", ""] {
            assert!(web_app_url(url).is_err(), "{url}");
        }
    }

    #[test]
    fn telegram_override_never_selects_an_external_origin() {
        for host in [
            "localhost",
            "[::ffff:127.0.0.1]",
            "127.0.0.1@evil.example",
            "127.0.0.1.example",
            "%65vil.example",
        ] {
            let url = format!("http://{host}:8123");
            assert!(bot_api(Some(url.clone())).is_err(), "{url}");
        }
        for host in ["127.0.0.1", "[::1]"] {
            let url = format!("http://{host}:80");
            assert!(bot_api(Some(url.clone())).is_ok(), "{url}");
        }
    }

    #[test]
    fn a_web_url_is_at_most_200_characters() {
        let prefix = "https://example.org/";
        let allowed = format!("{prefix}{}", "a".repeat(200 - prefix.len()));
        assert_eq!(allowed.chars().count(), 200);
        assert_eq!(web_app_url(&allowed).unwrap(), allowed);
        let too_long = format!("{allowed}a");
        let error = web_app_url(&too_long).unwrap_err();
        assert!(error.contains("web_url"), "{error}");
        let error = written(&format!(
            r#"{{"owner_user_id": 7, "chat_id": 7, "web_url": "{too_long}"}}"#
        ))
        .unwrap_err();
        assert!(error.contains("web_url"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn a_bot_api_override_must_be_unicode() {
        use std::os::unix::ffi::OsStringExt;
        let bad = std::ffi::OsString::from_vec(vec![0xff]);
        let error = api_override(Some(bad)).unwrap_err();
        assert!(error.contains(API_ENV), "{error}");
        assert!(error.contains("loopback http address"), "{error}");
        assert_eq!(api_override(None).unwrap(), None);
        let value = api_override(Some("http://127.0.0.1:9".into())).unwrap();
        assert_eq!(value.as_deref(), Some("http://127.0.0.1:9"));
    }

    // Given a Bot API nothing listens to yet
    // When the owner is answered, and it listens before the next try
    // Then the answer arrives, once
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_answer_that_found_no_connection_is_sent_again() {
        let dir = tempfile::tempdir().unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = port.local_addr().unwrap();
        drop(port);
        let mut inner = test_inner(dir.path().join(STATE_FILE));
        inner.api = format!("http://{address}");
        let target = Target {
            chat_id: 7,
            topic: None,
        };
        let answering = tokio::spawn(async move { inner.send(&target, "Voici.").await });
        tokio::time::sleep(Duration::from_secs(1)).await;
        let server = wiremock::MockServer::builder()
            .listener(std::net::TcpListener::bind(address).unwrap())
            .start()
            .await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_json(json!({"ok": true, "result": {"message_id": 1}})),
            )
            .mount(&server)
            .await;
        answering.await.unwrap().unwrap();
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    // Given a line where a connection neither completes nor is refused, as behind a box that lost
    //   its own
    // When the channel sends
    // Then it is told that no connection was made
    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_connection_that_never_completes_is_one_that_was_not_made() {
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        // Nothing accepts, so the queue fills and further attempts get no answer.
        let listener = socket.listen(0).unwrap();
        let address = listener.local_addr().unwrap();
        let _held: Vec<_> = (0..4)
            .map_while(|_| {
                std::net::TcpStream::connect_timeout(&address, Duration::from_millis(300)).ok()
            })
            .collect();
        let dir = tempfile::tempdir().unwrap();
        let mut inner = test_inner(dir.path().join(STATE_FILE));
        inner.api = format!("http://{address}");
        inner.client = bot_client(Duration::ZERO).unwrap();
        let sent = inner.call("sendMessage", &json!({})).await;
        assert!(
            matches!(sent, Err(ChannelError::Unreachable(_))),
            "{sent:?}"
        );
    }

    pub(in crate::telegram) fn test_inner(state: PathBuf) -> Inner {
        Inner {
            config: TelegramConfig {
                enabled: true,
                owner_user_id: 7,
                private_chat: Some(7),
                forum: None,
                web_url: None,
            },
            topics: BTreeMap::new(),
            token: "t".into(),
            api: String::new(),
            poll: Duration::ZERO,
            client: reqwest::Client::new(),
            state,
            host: Weak::new(),
            engine: OnceLock::new(),
            io: Arc::default(),
            opening: Arc::default(),
            following: Arc::default(),
            now: Arc::new(SystemTime::now),
            retry: RETRY,
            download_timeout: Duration::from_secs(30),
            before_submit: None,
            albums: Arc::default(),
            ours: Arc::default(),
        }
    }

    // Given a secret store whose file holds a value of the wrong shape
    // When the store is listed
    // Then the error names the file's structure and where parsing stopped, never the value
    #[test]
    fn a_secret_store_error_never_carries_what_the_file_held() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        let _key = crate::vault::install_test_key(p);
        crate::secrets::set(p, "a", "FAKE_SENTINEL_930").unwrap();
        std::fs::write(
            crate::secrets::path(p),
            r#"{"version":1,"secrets":{"a":"FAKE_SENTINEL_930"}}"#,
        )
        .unwrap();
        let error = crate::secrets::list(p).err().unwrap().to_string();
        assert!(!error.contains("FAKE_SENTINEL_930"), "{error}");
        assert!(error.contains("line 1"), "{error}");
        assert!(error.contains("column"), "{error}");
    }

    // Given telegram.json naming a field it does not have, an MCP declaration naming a stored secret
    //   and a missing one, and a secret store readable by a group
    // When the config, the MCP scope and the store are read
    // Then each error names the rule, the missing secret and the file mode, never the value
    #[cfg(unix)]
    #[test]
    fn config_mcp_and_store_permission_errors_never_echo_a_stored_secret() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        let _key = crate::vault::install_test_key(p);
        let file = p.join(CONFIG_FILE);
        std::fs::write(&file, r#"{"owner_user_id":7,"chat_id":7,"notify":{}}"#).unwrap();
        let error = config(p).unwrap_err();
        assert!(error.contains("expected"), "{error}");
        crate::secrets::set(p, "fake_only", "FAKE_SENTINEL_930").unwrap();
        std::fs::write(
            p.join("persona-mcp.json"),
            r#"{"test":{"withnav":{"type":"http","url":"https://h/mcp","headers":{"Authorization":"{secret:fake_only} {secret:missing}"}}}}"#,
        )
        .unwrap();
        let why = || {
            let text = std::fs::read_to_string(p.join("persona-mcp.json")).unwrap();
            crate::persona_mcp::well_formed(p, &text).unwrap()["test"].clone()
        };
        let error = why();
        assert!(
            error.contains("missing") && !error.contains("FAKE_SENTINEL_930"),
            "{error}"
        );
        std::fs::set_permissions(
            crate::secrets::path(p),
            std::fs::Permissions::from_mode(0o640),
        )
        .unwrap();
        let error = why();
        assert!(
            error.contains("640") && !error.contains("FAKE_SENTINEL_930"),
            "{error}"
        );
    }

    // Given a state file already saved, and two sweeps that change nothing
    // When the state is updated without a change
    // Then the file keeps its inode and its bytes: an idle loop writes nothing
    #[cfg(unix)]
    #[test]
    fn a_state_that_did_not_change_is_not_rewritten() {
        use std::os::unix::fs::MetadataExt;
        let dir = tempfile::tempdir().unwrap();
        let inner = test_inner(dir.path().join(STATE_FILE));
        inner.update_state(|state| state.offset = Some(5)).unwrap();
        let first = std::fs::metadata(&inner.state).unwrap();
        let bytes = std::fs::read(&inner.state).unwrap();
        inner.update_state(|_| ()).unwrap();
        inner.update_state(|state| state.offset).unwrap();
        let second = std::fs::metadata(&inner.state).unwrap();
        assert_eq!(first.ino(), second.ino(), "the file was replaced");
        assert_eq!(std::fs::read(&inner.state).unwrap(), bytes);
        // A change still reaches the disk.
        inner.update_state(|state| state.offset = Some(6)).unwrap();
        assert_ne!(std::fs::read(&inner.state).unwrap(), bytes);
        assert_eq!(inner.load().unwrap().offset, Some(6));
        // An emptied file is damaged, never a first start.
        std::fs::write(&inner.state, b"").unwrap();
        assert!(inner.load().is_err());
    }
}
