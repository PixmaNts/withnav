//! The channel's setup from the Administration page: where the bot token comes from, the
//! owner's places in `config/telegram.json`, and two probes of the Bot API that send no message.
//!
//! The file is checked by the same [`parse`] that reads it at start, so nothing is written that
//! the next start would refuse, and a file it already refuses is left untouched. The token is
//! accepted once, stored in the vault and never returned, logged or put in an error.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use assistant_api::admin::{
    AdminTelegramBot, AdminTelegramCandidate, AdminTelegramCandidates, AdminTelegramChannelWrite,
    AdminTelegramForum, AdminTelegramState, AdminTelegramToken, AdminTelegramTopic,
    TelegramProbeFailure, TelegramTokenSource,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinSet;

use assistant_engine::Engine;

use super::TelegramChannel;
use super::{
    API_ENV, BotError, CONFIG_FILE, TOKEN_ENV, TOKEN_SECRET, TelegramConfig, api_override, bot_api,
    bot_call, parse, relayed, unknown_persona,
};
use crate::persona_host::PersonaHost;

/// How long a probe of the Bot API may take.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
/// The most updates one detection reads, the Bot API's own limit.
const DETECT_LIMIT: u64 = 100;
/// The most characters of a name or a title shown for a candidate.
const NAME_CHARS: usize = 64;
/// The longest bot token accepted from the page.
const TOKEN_MAX: usize = 200;
/// The longest detection code a page may ask to be matched.
const CODE_MAX: usize = 12;

/// Where the bot token the host was given comes from, when it is not the stored secret.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OuterSource {
    Credential,
    Environment,
}

/// The token the service manager or the environment gives, which wins over the stored secret;
/// an error is a credential that is there and cannot be read, which keeps the channel from
/// starting.
pub type OuterToken = Result<Option<(OuterSource, String)>, String>;

/// The systemd credential, else the environment variable, as `serve` reads them at start. A
/// blank value leaves the stored secret to be read, and a blank credential still hides the
/// environment variable.
pub fn outer_token() -> OuterToken {
    let filled = |source, value: String| (!value.trim().is_empty()).then_some((source, value));
    let credential =
        crate::credentials::read_credential(crate::credentials::TELEGRAM_BOT_TOKEN_CREDENTIAL)
            .map_err(|error| error.to_string())?;
    Ok(match credential {
        Some(value) => filled(OuterSource::Credential, value),
        None => std::env::var(TOKEN_ENV)
            .ok()
            .and_then(|value| filled(OuterSource::Environment, value)),
    })
}

/// Why a setup request is refused.
#[derive(Debug)]
pub enum SetupError {
    /// The document or the token is not acceptable: the field's pointer and why.
    Invalid {
        path: &'static str,
        message: String,
    },
    /// The revision moved; holds the current one.
    Stale(String),
    /// The file on disk is one the loader refuses; it is not rewritten.
    FileInvalid(String),
    /// A credential or the environment gives the token: a typed one would not be used.
    TokenOverridden,
    VaultLocked(crate::vault::VaultState),
    /// No token is stored.
    NoStoredToken,
    /// The channel of this process is polling: a second reader would disturb it.
    ChannelRunning,
    Internal(String),
}

/// What the running host knows about its Telegram channel: where the token comes from, the Bot
/// API address, whether the channel polls, and what it reads.
pub struct TelegramRuntime {
    outer: OuterToken,
    api: Option<OsString>,
    status: Mutex<Status>,
    /// Asks the supervisor to look at what is saved, and hears when it has.
    applied: Mutex<Option<mpsc::UnboundedSender<oneshot::Sender<()>>>>,
}

#[derive(Default)]
struct Status {
    running: bool,
    /// Why the channel did not start, when it should have.
    start_problem: Option<String>,
}

/// What the file says, as the loader reads it, and the digest of the token an enabled channel
/// would use: a token without a channel, or a rewrite meaning the same, changes neither.
type Fingerprint = (Result<Option<TelegramConfig>, String>, Option<[u8; 32]>);

/// The channel in service: dropping it aborts its task.
#[derive(Default)]
struct Served {
    task: JoinSet<TelegramChannel>,
    stop: Option<watch::Sender<bool>>,
    former: Option<TelegramChannel>,
}

impl Served {
    fn start(&mut self, channel: TelegramChannel, dirs_data: PathBuf) {
        let (stop, stopped) = watch::channel(false);
        self.stop = Some(stop);
        self.task.spawn(async move {
            // Held as long as the channel runs, for health in this or another process.
            let _mark = crate::health::mark_telegram_running(&dirs_data)
                .inspect_err(|error| tracing::warn!(%error, "the Telegram channel is not marked"))
                .ok();
            channel.run_until(stopped).await;
            channel
        });
    }

    /// Ends the reading, and keeps what the next channel takes over.
    async fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop.send_replace(true);
        }
        if let Some(Ok(channel)) = self.task.join_next().await {
            self.former = Some(channel);
        }
    }
}

impl TelegramRuntime {
    /// `api` is the value of [`API_ENV`], `running` whether a channel is in service.
    pub fn new(outer: OuterToken, api: Option<OsString>, running: bool) -> Self {
        Self {
            outer,
            api,
            status: Mutex::new(Status {
                running,
                start_problem: None,
            }),
            applied: Mutex::new(None),
        }
    }

    #[must_use]
    pub fn with_start_problem(self, problem: Option<String>) -> Self {
        self.status().start_problem = problem;
        self
    }

    fn status(&self) -> std::sync::MutexGuard<'_, Status> {
        self.status.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Starts the channel `config/telegram.json` asks for, then keeps it as what the owner
    /// saves: started, replaced or stopped on [`Self::apply`], the former one having stopped
    /// reading before the next starts. The first start is made before this returns.
    pub fn supervise(
        self: Arc<Self>,
        host: &PersonaHost,
        engine: Engine,
        backups: Option<Arc<crate::auto_backup::AutoBackups>>,
    ) -> impl Future<Output = ()> + Send + 'static + use<> {
        let core = Arc::downgrade(host.core());
        let (ask, mut asked) = mpsc::unbounded_channel::<oneshot::Sender<()>>();
        *self.applied.lock().unwrap_or_else(|e| e.into_inner()) = Some(ask);
        let dress = move |channel: TelegramChannel| {
            channel
                .with_engine(engine.clone())
                .with_backups(backups.clone())
        };
        let mut served = Served::default();
        let config_dir = host.core().dirs.config_dir.clone();
        let data_dir = host.core().dirs.data_dir.clone();
        let mut read = self.fingerprint(&config_dir);
        match self.build(host) {
            Ok(Some(channel)) => {
                eprintln!("Telegram: {}", channel.summary());
                served.start(dress(channel), data_dir.clone());
                self.status().running = true;
            }
            Ok(None) => {}
            Err(error) => {
                eprintln!("Telegram: not started: {error}");
                self.status().start_problem = Some(error);
            }
        }
        async move {
            while let Some(done) = asked.recv().await {
                let Some(core) = core.upgrade() else {
                    break;
                };
                let host = PersonaHost::from_core(core);
                let next = self.fingerprint(&config_dir);
                let failed = self.status().start_problem.is_some();
                if next != read || failed {
                    read = next;
                    // The new channel is built and its token checked while the former one
                    // still reads: a refused token changes nothing of what works.
                    let built = match self.build(&host) {
                        Ok(Some(channel)) => match channel.refused().await {
                            Some(why) => Err((why, true)),
                            None => Ok(Some(channel)),
                        },
                        Ok(None) => Ok(None),
                        Err(why) => Err((why, false)),
                    };
                    let mut problem = None;
                    let mut running = false;
                    match built {
                        Ok(Some(mut channel)) => {
                            served.stop().await;
                            if let Some(former) = &served.former {
                                channel.succeed(former);
                            }
                            served.start(dress(channel), data_dir.clone());
                            running = true;
                        }
                        Ok(None) => served.stop().await,
                        Err((why, keep_former)) => {
                            if !keep_former {
                                served.stop().await;
                            }
                            running = served.stop.is_some();
                            tracing::warn!(%why, "Telegram: not taken up");
                            problem = Some(why);
                        }
                    }
                    *self.status() = Status {
                        running,
                        start_problem: problem,
                    };
                }
                let _ = done.send(());
            }
        }
    }

    fn build(&self, host: &PersonaHost) -> Result<Option<TelegramChannel>, String> {
        let token = match &self.outer {
            Ok(token) => token.as_ref().map(|(_, token)| token.clone()),
            Err(error) => return Err(error.clone()),
        };
        host.telegram(token, self.api.clone())
    }

    /// Why what is saved is not what runs, when it is not.
    pub fn start_problem(&self) -> Option<String> {
        self.status().start_problem.clone()
    }

    /// Puts what is saved in service, and returns once it is. Nothing to do without a
    /// supervisor.
    pub async fn apply(&self) {
        let sent = self
            .applied
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(|ask| {
                let (done, heard) = oneshot::channel();
                ask.send(done).ok().map(|()| heard)
            });
        if let Some(heard) = sent {
            let _ = heard.await;
        }
    }

    fn fingerprint(&self, config_dir: &Path) -> Fingerprint {
        let config = read_file(config_dir)
            .and_then(|text| text.map(|text| parse(CONFIG_FILE, &text)).transpose());
        let token = matches!(&config, Ok(Some(config)) if config.enabled)
            .then(|| self.token(config_dir).ok().flatten())
            .flatten()
            .map(|token| Sha256::digest(token.as_bytes()).into());
        (config, token)
    }

    /// The token the next start would use, with the precedence of the channel itself.
    fn token(&self, config_dir: &Path) -> Result<Option<String>, String> {
        let token = match &self.outer {
            Ok(Some((_, token))) => Some(token.clone()),
            Ok(None) => {
                crate::secrets::get(config_dir, TOKEN_SECRET).map_err(|error| error.to_string())?
            }
            Err(error) => return Err(error.clone()),
        };
        Ok(token
            .map(|token| token.trim().to_owned())
            .filter(|token| !token.is_empty()))
    }

    /// The channel's setup as it is on disk now; `personas` are those a topic can name.
    pub fn state(
        &self,
        config_dir: &Path,
        personas: &[String],
    ) -> Result<AdminTelegramState, SetupError> {
        let text = read_file(config_dir).map_err(SetupError::Internal)?;
        let (config, problem) = match &text {
            Some(text) => match parse(CONFIG_FILE, text) {
                Ok(config) => (Some(config), None),
                Err(problem) => (None, Some(problem)),
            },
            None => (None, None),
        };
        let vault = crate::vault::status(config_dir)
            .map_err(|error| SetupError::Internal(error.to_string()))?
            .state;
        let stored = crate::secrets::list(config_dir)
            .map_err(|error| SetupError::Internal(error.to_string()))?
            .iter()
            .any(|secret| secret.name == TOKEN_SECRET);
        let source = match &self.outer {
            Ok(Some((OuterSource::Environment, _))) => TelegramTokenSource::Environment,
            Ok(Some((OuterSource::Credential, _))) | Err(_) => TelegramTokenSource::Credential,
            Ok(None) if stored => TelegramTokenSource::Secret,
            Ok(None) => TelegramTokenSource::None,
        };
        let token = AdminTelegramToken {
            source,
            editable: matches!(self.outer, Ok(None)),
            stored,
            vault: vault.as_str().to_owned(),
            problem: self.outer.as_ref().err().cloned(),
        };
        let (channel_running, start_problem) = {
            let status = self.status();
            (status.running, status.start_problem.clone())
        };
        Ok(AdminTelegramState {
            revision: revision_of(text.as_deref()),
            configured: text.is_some(),
            problem,
            enabled: config.as_ref().is_some_and(|config| config.enabled),
            owner_user_id: config.as_ref().map(|config| config.owner_user_id),
            chat_id: config.as_ref().and_then(|config| config.private_chat),
            forum: config.and_then(forum_of),
            token,
            channel_running,
            start_problem,
            personas: personas.to_vec(),
        })
    }

    /// Writes the channel's places at the revision read, keeping the file's other fields.
    pub fn write(
        &self,
        config_dir: &Path,
        request: &AdminTelegramChannelWrite,
        personas: &[String],
    ) -> Result<AdminTelegramState, SetupError> {
        let old = read_file(config_dir).map_err(SetupError::Internal)?;
        let current = revision_of(old.as_deref());
        if request.revision != current {
            return Err(SetupError::Stale(current));
        }
        let mut document = match &old {
            Some(text) => {
                parse(CONFIG_FILE, text).map_err(SetupError::FileInvalid)?;
                serde_json::from_str::<Value>(text)
                    .map_err(|_| SetupError::FileInvalid(CONFIG_FILE.to_owned()))?
            }
            None => json!({}),
        };
        let Some(object) = document.as_object_mut() else {
            return Err(SetupError::FileInvalid(CONFIG_FILE.to_owned()));
        };
        // Absent means on: the key is written only to turn the channel off.
        if request.enabled {
            object.remove("enabled");
        } else {
            object.insert("enabled".to_owned(), json!(false));
        }
        object.insert("owner_user_id".to_owned(), json!(request.owner_user_id));
        match request.chat_id {
            Some(chat) => {
                object.insert("chat_id".to_owned(), json!(chat));
            }
            None => {
                object.remove("chat_id");
            }
        }
        match &request.forum {
            Some(forum) => {
                let mut topics = serde_json::Map::new();
                let mut seen = BTreeSet::new();
                for AdminTelegramTopic { topic, persona } in &forum.topics {
                    // A JSON object would silently keep one of two rows of the same topic.
                    if !seen.insert(*topic) {
                        return Err(invalid(
                            "/forum/topics",
                            format!("topic {topic} is declared twice"),
                        ));
                    }
                    topics.insert(topic.to_string(), json!(persona));
                }
                object.insert(
                    "forum".to_owned(),
                    json!({"chat_id": forum.chat_id, "topics": topics}),
                );
            }
            None => {
                object.remove("forum");
            }
        }
        let text = serde_json::to_string_pretty(&document)
            .map_err(|error| SetupError::Internal(error.to_string()))?;
        let config = parse(CONFIG_FILE, &text).map_err(refused)?;
        // Only a channel that starts checks its personas, so turning it off is never blocked
        // by a persona removed since.
        if config.enabled {
            for (topic, id) in config.forum.iter().flat_map(|forum| &forum.topics) {
                if !personas.contains(id) {
                    let known = personas.iter().map(String::as_str);
                    return Err(invalid("/forum/topics", unknown_persona(*topic, id, known)));
                }
            }
        }
        crate::dirs::create_private(config_dir)
            .map_err(|error| SetupError::Internal(error.to_string()))?;
        crate::private_file::write_private(&config_dir.join(CONFIG_FILE), text.as_bytes())
            .map_err(SetupError::Internal)?;
        self.state(config_dir, personas)
    }

    /// Stores the bot token in the vault, where the channel reads it when no credential and no
    /// environment variable gives one.
    pub fn store_token(&self, config_dir: &Path, token: &str) -> Result<(), SetupError> {
        if !matches!(self.outer, Ok(None)) {
            return Err(SetupError::TokenOverridden);
        }
        let token = token.trim();
        // The token is part of the request's path: nothing that could change that path.
        let shaped = (1..=TOKEN_MAX).contains(&token.len())
            && token
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b":_-".contains(&byte));
        if !shaped {
            return Err(invalid(
                "/token",
                "a bot token holds letters, digits, ':', '_' and '-' only, as BotFather gives it",
            ));
        }
        crate::secrets::set(config_dir, TOKEN_SECRET, token).map_err(vault_error)
    }

    /// Forgets the stored token; a credential or environment variable is not touched.
    pub fn remove_token(&self, config_dir: &Path) -> Result<(), SetupError> {
        match crate::secrets::remove(config_dir, TOKEN_SECRET).map_err(vault_error)? {
            true => Ok(()),
            false => Err(SetupError::NoStoredToken),
        }
    }

    /// One probe call with the token in use, or why it could not be made.
    async fn probe(
        &self,
        config_dir: &Path,
        method: &str,
        body: &Value,
    ) -> Result<Value, TelegramProbeFailure> {
        let token = self
            .token(config_dir)
            .map_err(|_| TelegramProbeFailure::TokenUnreadable)?
            .ok_or(TelegramProbeFailure::NoToken)?;
        let api = api_override(self.api.clone())
            .and_then(bot_api)
            .map_err(|error| {
                tracing::warn!(%error, "{API_ENV} is refused");
                TelegramProbeFailure::Unreachable
            })?;
        let client = reqwest::Client::builder()
            .timeout(PROBE_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| TelegramProbeFailure::Unreachable)?;
        bot_call(&client, &api, &token, method, body)
            .await
            .map_err(|error| match error {
                BotError::Request(_) | BotError::Unreachable(_) => {
                    TelegramProbeFailure::Unreachable
                }
                BotError::RateLimited(_) => TelegramProbeFailure::RateLimited,
                BotError::Refused { code, .. } => match code {
                    401 | 404 => TelegramProbeFailure::Unauthorized,
                    409 => TelegramProbeFailure::Conflict,
                    _ => TelegramProbeFailure::Refused,
                },
            })
    }

    /// `getMe`: proves the token is valid without sending anything.
    pub async fn test(&self, config_dir: &Path) -> AdminTelegramBot {
        match self.probe(config_dir, "getMe", &json!({})).await {
            Ok(me) => AdminTelegramBot {
                ok: true,
                bot: me["username"].as_str().map(shown),
                reason: None,
            },
            Err(reason) => AdminTelegramBot {
                ok: false,
                bot: None,
                reason: Some(reason),
            },
        }
    }

    /// Who wrote to the bot among the updates waiting. No offset is sent, so nothing is
    /// confirmed and the channel reads them all the same; message texts are never returned.
    /// `code` is what the page asked the owner to send: only whether a private chat sent
    /// exactly it is told. Refused while the channel polls: the Bot API allows one reader.
    pub async fn detect(
        &self,
        config_dir: &Path,
        code: Option<&str>,
    ) -> Result<AdminTelegramCandidates, SetupError> {
        let shaped = |code: &str| {
            (1..=CODE_MAX).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_alphanumeric())
        };
        if code.is_some_and(|code| !shaped(code)) {
            return Err(invalid("/code", "a code holds 1 to 12 letters and digits"));
        }
        if self.status().running {
            return Err(SetupError::ChannelRunning);
        }
        // The same kinds as the channel asks for: Telegram remembers the last list given.
        let body = json!({"timeout": 0, "limit": DETECT_LIMIT,
                          "allowed_updates": ["message", "callback_query"]});
        Ok(match self.probe(config_dir, "getUpdates", &body).await {
            Ok(updates) => AdminTelegramCandidates {
                ok: true,
                reason: None,
                candidates: candidates(&updates, code),
            },
            Err(reason) => AdminTelegramCandidates {
                ok: false,
                reason: Some(reason),
                candidates: Vec::new(),
            },
        })
    }
}

/// One line per person, chat and topic that wrote, in the order first seen.
fn candidates(updates: &Value, code: Option<&str>) -> Vec<AdminTelegramCandidate> {
    let mut found: Vec<AdminTelegramCandidate> = Vec::new();
    for message in updates
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|update| update.get("message"))
    {
        let (from, chat) = (&message["from"], &message["chat"]);
        let (Some(user_id), Some(chat_id), Some(chat_type)) = (
            from["id"].as_i64(),
            chat["id"].as_i64(),
            chat["type"].as_str(),
        ) else {
            continue;
        };
        if from["is_bot"] == true
            || relayed(message)
            || !matches!(chat_type, "private" | "supergroup")
        {
            continue;
        }
        let topic = (message["is_topic_message"] == true)
            .then(|| message["message_thread_id"].as_i64())
            .flatten();
        let sent_code = chat_type == "private"
            && code.is_some()
            && message["text"].as_str().map(str::trim) == code;
        if let Some(known) = found
            .iter_mut()
            .find(|known| (known.user_id, known.chat_id, known.topic) == (user_id, chat_id, topic))
        {
            known.sent_code |= sent_code;
            continue;
        }
        let name = [&from["first_name"], &from["last_name"]]
            .iter()
            .filter_map(|part| part.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        found.push(AdminTelegramCandidate {
            user_id,
            name: shown(&name),
            // Telegram's own alphabet: nothing else can pass for part of the line.
            username: from["username"].as_str().map(|name| {
                name.chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .take(NAME_CHARS)
                    .collect()
            }),
            chat_id,
            chat_type: chat_type.to_owned(),
            chat_title: chat["title"].as_str().map(shown),
            topic,
            sent_code,
        });
    }
    found
}

/// A name a stranger chose, without control, direction or invisible characters, and bounded.
fn shown(value: &str) -> String {
    value
        .chars()
        .filter(|c| !c.is_control() && !is_format(*c))
        .take(NAME_CHARS)
        .collect()
}

/// Unicode's format characters (bidirectional controls, zero-width marks, tags) and its line
/// and paragraph separators, none of which `char::is_control` covers.
fn is_format(c: char) -> bool {
    matches!(
        u32::from(c),
        0xAD | 0x600..=0x605 | 0x61C | 0x6DD | 0x70F | 0x890..=0x891 | 0x8E2 | 0x180E
            | 0x200B..=0x200F | 0x2028..=0x202E | 0x2060..=0x206F | 0xFEFF | 0xFFF9..=0xFFFB
            | 0x110BD | 0x110CD | 0x13430..=0x1343F | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A
            | 0xE0000..=0xE007F
    )
}

fn forum_of(config: TelegramConfig) -> Option<AdminTelegramForum> {
    config.forum.map(|forum| AdminTelegramForum {
        chat_id: forum.chat_id,
        topics: forum
            .topics
            .into_iter()
            .map(|(topic, persona)| AdminTelegramTopic { topic, persona })
            .collect(),
    })
}

fn invalid(path: &'static str, message: impl Into<String>) -> SetupError {
    SetupError::Invalid {
        path,
        message: message.into(),
    }
}

/// The loader's refusal of a document from the page, placed at the field it names.
fn refused(message: String) -> SetupError {
    let message = message
        .strip_prefix(&format!("{CONFIG_FILE}: "))
        .unwrap_or(&message)
        .to_owned();
    let path = if message.starts_with("owner_user_id") {
        "/owner_user_id"
    } else if message.starts_with("forum.chat_id") {
        "/forum/chat_id"
    } else if message.contains("chat_id equals") {
        "/chat_id"
    } else if message.contains("topic") {
        "/forum/topics"
    } else {
        ""
    };
    SetupError::Invalid { path, message }
}

fn vault_error(error: crate::secrets::SecretError) -> SetupError {
    match error {
        crate::secrets::SecretError::Locked(state) => SetupError::VaultLocked(state),
        error => SetupError::Internal(error.to_string()),
    }
}

fn read_file(config_dir: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(config_dir.join(CONFIG_FILE)) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{CONFIG_FILE}: {error}")),
    }
}

fn revision_of(text: Option<&str>) -> String {
    match text {
        Some(text) => format!("sha256:{}", hex::encode(Sha256::digest(text.as_bytes()))),
        None => "absent".to_owned(),
    }
}
