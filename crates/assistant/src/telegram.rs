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
//! few times at most and only for waits up to [`MAX_RETRY_WAIT`]; one that found no connection
//! is retried as many times. Past that the answer is dropped and logged, never retried for long.
//! An automatic notice that never left is kept for the next sweep; one whose outcome is unknown
//! is not repeated.
//!
//! With `notify` on, the channel also tells the owner's private chat when workflows fail: failed
//! and timed-out runs are grouped per workflow and cause into one line while the problem lasts,
//! with one reminder after six hours and one line when the workflow works again; unresolved tool
//! calls whose outcome is unknown are grouped per workflow into one line, keyed by the oldest
//! incident, with one reminder after six hours and nothing when they are resolved; a workflow
//! disabled after three failures is an incident line to resolve in the web app, a stopped webhook
//! source is told once per stop, a running run whose claim expired long ago with no taker is told
//! once, a home just restored is told once with the runs it stopped, nightly backups that failed twice in a row or gave nothing for three days are told once
//! until the next success, and terminal task notices are told too: a board-started task's ending line, and the
//! result of any task whose creation asked for it on Telegram, sent as its own message when the
//! task ends done with a text answer (its ending line is omitted then). Lines carry no message
//! text and no data, only ids, counts and causes; events are grouped into one message, and at most
//! `max_per_hour` messages go out per hour (the rest wait for the next one). What already existed
//! when notifications were first switched on is never announced.

mod admin;
mod approvals;
pub(crate) use approvals::{shown_call, shown_line};
mod media;
mod messages;

pub(crate) use messages::reaches_him;
#[cfg(test)]
pub(crate) use messages::{test_channel, test_press_silence};

pub use admin::{OuterSource, OuterToken, SetupError, TelegramRuntime, outer_token};

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, SystemTime};

use assistant_api::web::{
    CardItem, CardQuery, CardSubject, FinishedRun, MAX_LIMIT, SourceOutage, TaskDetail, TaskItem,
    TaskQuery, WorkflowItem, WorkflowQuery,
};
use assistant_core::display;
use assistant_core::time::quiet::{DEFAULT as QUIET_DEFAULT, QuietHours};
use assistant_core::time::zone::{OwnerZone, Zone, to_local};
use assistant_engine::cards::Surface;
use assistant_engine::{CardAnswered, Engine, WorkflowPauseAction};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::task::JoinSet;
use withnav_harness::session::{Service, SessionId};

use crate::host::{HostError, PermissionAsk};
use crate::persona_host::{HostCore, OwnerText, PersonaHost, PersonaReply};
use crate::personas::Persona;

/// The opt-in file, in the assistant's configuration directory.
pub const CONFIG_FILE: &str = "telegram.json";
/// The environment variable `serve` reads the bot token from.
pub const TOKEN_ENV: &str = "BOSCO_TELEGRAM_BOT_TOKEN";

/// The named secret read when [`TOKEN_ENV`] is not set.
pub const TOKEN_SECRET: &str = "telegram_bot_token";

/// Whether `config/telegram.json` asks for the channel.
pub(crate) fn configured_channel_enabled(config_dir: &std::path::Path) -> Result<bool, String> {
    Ok(config(config_dir)?.is_some_and(|config| config.enabled))
}
/// The environment variable that overrides the Bot API address, for a test's local fake: only a
/// loopback `http` address is accepted.
pub const API_ENV: &str = "BOSCO_TELEGRAM_API";
/// The characters `encodeURIComponent` leaves unencoded, so a task id in the web app's page link
/// keeps the same form the app's own router produces.
const URI_COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')');

/// The channel's state, in the assistant's data directory.
const STATE_FILE: &str = "telegram-state.json";
/// The Bot API.
const API: &str = "https://api.telegram.org";

/// The Bot API address: [`API`], or the override from [`API_ENV`] when set. The override exists
/// for a test's local fake, so it is accepted only as a loopback `http` address without path,
/// query, fragment or user info; anything else refuses the channel rather than send the token
/// elsewhere. An explicit default port is normalized away by the URL parser, so the scheme's
/// known default counts as the port.
fn bot_api(api: Option<String>) -> Result<String, String> {
    let Some(api) = api else {
        return Ok(API.to_owned());
    };
    let url = reqwest::Url::parse(&api).map_err(|_| refused_api())?;
    let ok = url.scheme() == "http"
        && matches!(url.host_str(), Some("127.0.0.1" | "[::1]"))
        && url.port_or_known_default().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(url.path(), "" | "/")
        && url.query().is_none()
        && url.fragment().is_none();
    if !ok {
        return Err(refused_api());
    }
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

/// A refused value for [`API_ENV`]: only a loopback `http` address is accepted.
fn refused_api() -> String {
    format!(
        "{API_ENV} accepts only a loopback http address \
         (http://127.0.0.1:<port> or http://[::1]:<port>)"
    )
}

/// The [`API_ENV`] value as read from the environment: unset is `None`; a value that is not
/// valid Unicode is refused like a bad address, naming the variable, never treated as absent.
fn api_override(value: Option<OsString>) -> Result<Option<String>, String> {
    value
        .map(|value| value.into_string().map_err(|_| refused_api()))
        .transpose()
}

/// How long one `getUpdates` waits for a message.
const POLL: Duration = Duration::from_secs(25);
/// How long the owner's message may take to be answered before the reply says so.
const TURN: Duration = Duration::from_secs(300);
/// A message older than this when read is not answered: it waited while the host was off.
const STALE: Duration = Duration::from_secs(600);
/// The most UTF-16 units of one Telegram message (the API's limit is 4096).
///
/// Telegram counts a message in UTF-16 units, where a character outside the Basic Multilingual
/// Plane counts for two. A text cut by characters can thus pass 4096 units while holding fewer
/// characters, and Telegram refuses that part whole: a long answer holding a hundred emoji
/// reached the owner nowhere (measured 2026-12-26).
const CHUNK: usize = 4000;
/// How long to wait after a failed poll, or before another try of what did not leave.
const RETRY: Duration = Duration::from_secs(5);
/// How many times one `sendMessage` is tried when the Bot API answers 429 or cannot be reached.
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
/// The most characters of a task's answer in its own result message.
const RESULT_CHARS: usize = 1500;
/// Appended to an answer cut to [`RESULT_CHARS`], pointing to the full result in the web app.
const RESULT_SUFFIX: &str = "… (suite dans l'application)";
/// The longest `web_url` the opt-in file may name, in characters.
const WEB_URL_MAX: usize = 200;
/// The default quiet hours and morning digest time, on the owner's wall clock.
const DEFAULT_QUIET_START: &str = "22:00";
const DEFAULT_QUIET_END: &str = "08:00";
const DEFAULT_DIGEST_AT: &str = "08:00";
/// How many announced events the state remembers, newest last.
const NOTIFIED_KEPT: usize = 500;
/// How many finished runs one engine batch reads.
const FINISHED_BATCH: u32 = 500;
/// How long an announced episode waits before one reminder with its new count, in seconds.
const EPISODE_REMINDER: u64 = 6 * 60 * 60;
/// How long an announced unknown-outcome group waits before one reminder with its new count.
const UNKNOWN_REMINDER: u64 = 6 * 60 * 60;
/// How many of each kind of event one scan reads, newest first.
const ALERT_SCAN: u32 = 50;
/// The key of the private chat's thread in the state.
const PRIVATE: &str = "private";
/// The key of the forum's General topic's thread in the state.
const GENERAL: &str = "forum:general";
/// The most ask cards sent in one sweep; a run rarely asks for more than one at a time, and the
/// cap stops a burst of cards from spamming the owner in one go.
const ASK_BATCH: usize = 8;
/// The most characters a card's context takes in its Telegram message, leaving room for the step,
/// the deadline and the buttons.
const ASK_CONTEXT_BUDGET: usize = 3500;
/// The most task, card and problem titles one digest section lists before counting the rest.
const DIGEST_TITLES: usize = 5;
/// The most characters of one title in a digest.
const DIGEST_TITLE_CHARS: usize = 80;
/// The longest digest, so it always goes out as one Telegram message.
const DIGEST_MAX_CHARS: usize = 3500;

/// What the opt-in file looks like, in an error.
const SHAPE: &str = "expected {\"owner_user_id\": <number>, \"chat_id\": <number>, \
    \"forum\": {\"chat_id\": <number>, \"topics\": {\"<topic id>\": \"<persona>\"}}, \
    \"notify\": {\"enabled\": <true|false>, \"max_per_hour\": <number>}, \
    \"web_url\": \"<http(s) URL>\", \"quiet_start\": \"HH:MM\", \"quiet_end\": \"HH:MM\", \
    \"digest_at\": \"HH:MM\" | null, \"enabled\": <true|false>}; chat_id, forum, notify, web_url, \
    quiet_start, quiet_end, digest_at and enabled are optional";

/// `config/telegram.json` as written, before it is checked.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    #[serde(default = "default_enabled")]
    enabled: bool,
    owner_user_id: i64,
    #[serde(default)]
    chat_id: Option<i64>,
    #[serde(default)]
    forum: Option<RawForum>,
    #[serde(default)]
    notify: Option<RawNotify>,
    #[serde(default)]
    web_url: Option<String>,
    #[serde(default = "default_quiet_start")]
    quiet_start: String,
    #[serde(default = "default_quiet_end")]
    quiet_end: String,
    #[serde(default = "default_digest_at")]
    digest_at: Option<String>,
}

fn default_enabled() -> bool {
    true
}

fn default_quiet_start() -> String {
    DEFAULT_QUIET_START.to_owned()
}

fn default_quiet_end() -> String {
    DEFAULT_QUIET_END.to_owned()
}

fn default_digest_at() -> Option<String> {
    Some(DEFAULT_DIGEST_AT.to_owned())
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
    /// Whether the channel runs; off, the file is kept and Telegram is never contacted.
    pub enabled: bool,
    /// The owner's numeric Telegram user id.
    pub owner_user_id: i64,
    /// The private chat with the bot, the Coordinator's (its id is the owner's user id).
    pub private_chat: Option<i64>,
    /// The forum supergroup, when the owner uses one.
    pub forum: Option<ForumConfig>,
    pub notify: NotifyConfig,
    /// The web app's address, for task links in notifications; absent keeps the generic hint.
    pub web_url: Option<String>,
    /// Quiet hours on the owner's wall clock, start included and end excluded.
    pub quiet_start: String,
    pub quiet_end: String,
    /// The morning digest time, or `None` when the digest is off.
    pub digest_at: Option<String>,
}

/// The owner's forum supergroup and the persona each of its topics talks to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForumConfig {
    /// The supergroup's id (a negative number, `-100…`).
    pub chat_id: i64,
    /// Topic id to persona id. The General topic is not here: it is the Coordinator's.
    pub topics: BTreeMap<i64, String>,
}

/// Whether, and how often, the channel tells the owner's private chat about failures and
/// requested task results.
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
/// notification bound outside 1 to 60, or a `web_url` that is not an absolute `http` or `https`
/// URL with a host, no query or fragment, of at most 200 characters. A topic's persona is
/// checked against the host's own personas when the channel is built ([`PersonaHost::telegram`]).
pub fn config(config_dir: &Path) -> Result<Option<TelegramConfig>, String> {
    let path = config_dir.join(CONFIG_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    parse(&path.display().to_string(), &text).map(Some)
}

/// Checks the text of the opt-in file; `shown` names it in an error. Every writer of the file
/// goes through this, so nothing is written that reading it would refuse.
fn parse(shown: &str, text: &str) -> Result<TelegramConfig, String> {
    // A file still carrying the removed notify.results switch is refused by name: a task's
    // result is requested per task now, never by a global switch.
    if serde_json::from_str::<Value>(text).ok().is_some_and(|raw| {
        raw.get("notify")
            .and_then(|notify| notify.get("results"))
            .is_some()
    }) {
        return Err(format!(
            "{shown}: notify.results has been removed: a task's result is sent to the owner on \
             Telegram only when the task's creation asked for it (send_result); remove \
             notify.results"
        ));
    }
    // The parse error names where it stopped, never what it read: a misplaced token must not
    // come back out in a message.
    let raw: RawConfig = serde_json::from_str(text).map_err(|error| {
        format!(
            "{shown}: {SHAPE} (line {}, column {})",
            error.line(),
            error.column()
        )
    })?;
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
    check_quiet_hours(&raw.quiet_start, &raw.quiet_end)
        .map_err(|error| format!("{shown}: {error}"))?;
    check_digest_at(raw.digest_at.as_deref()).map_err(|error| format!("{shown}: {error}"))?;
    let web_url = raw
        .web_url
        .map(|web_url| web_app_url(&web_url).map_err(|error| format!("{shown}: {error}")))
        .transpose()?;
    Ok(TelegramConfig {
        enabled: raw.enabled,
        owner_user_id: raw.owner_user_id,
        private_chat: raw.chat_id,
        forum,
        notify,
        web_url,
        quiet_start: raw.quiet_start,
        quiet_end: raw.quiet_end,
        digest_at: raw.digest_at,
    })
}

/// The quiet hours of `config/telegram.json`, or the default 22:00-08:00 when it is absent.
pub fn configured_quiet_hours(config_dir: &Path) -> Result<QuietHours, String> {
    match config(config_dir)? {
        Some(config) => {
            Ok(QuietHours::parse(&config.quiet_start, &config.quiet_end).unwrap_or(QUIET_DEFAULT))
        }
        None => Ok(QUIET_DEFAULT),
    }
}

/// Whether `now` falls inside the configured quiet hours on the wall clock of `zone`.
pub(crate) fn is_quiet_now(config: &TelegramConfig, now: SystemTime, zone: &dyn Zone) -> bool {
    QuietHours::parse(&config.quiet_start, &config.quiet_end)
        .unwrap_or(QUIET_DEFAULT)
        .is_quiet(OffsetDateTime::from(now), zone)
        .unwrap_or(false)
}

/// One `HH:MM` wall-clock time on the owner's clock.
pub(crate) fn check_hh_mm(field: &str, value: &str) -> Result<(), String> {
    let invalid = || format!("{field} is HH:MM in your time zone, from 00:00 to 23:59");
    let bytes = value.as_bytes();
    if bytes.len() != 5 || bytes[2] != b':' {
        return Err(invalid());
    }
    let digits = [bytes[0], bytes[1], bytes[3], bytes[4]];
    if !digits.iter().all(u8::is_ascii_digit) {
        return Err(invalid());
    }
    let hour = (bytes[0] - b'0') * 10 + (bytes[1] - b'0');
    let minute = (bytes[3] - b'0') * 10 + (bytes[4] - b'0');
    if hour > 23 || minute > 59 {
        return Err(invalid());
    }
    Ok(())
}

/// Quiet hours must be two valid times and start different from end.
pub(crate) fn check_quiet_hours(start: &str, end: &str) -> Result<(), String> {
    check_hh_mm("quiet_start", start)?;
    check_hh_mm("quiet_end", end)?;
    if start == end {
        return Err("quiet_end must differ from quiet_start".to_owned());
    }
    Ok(())
}

/// An optional digest time: absent means off, present must be `HH:MM`.
pub(crate) fn check_digest_at(value: Option<&str>) -> Result<(), String> {
    value
        .map(|value| check_hh_mm("digest_at", value))
        .unwrap_or(Ok(()))
}

/// The largest notification budget per hour the opt-in file accepts.
pub(crate) const fn max_per_hour_limit() -> u32 {
    NOTIFY_MAX_PER_HOUR
}

/// Checks `web_url`: an absolute `http` or `https` URL with a host, without query or fragment,
/// of at most [`WEB_URL_MAX`] characters, its trailing `/` dropped so a task page path can be
/// appended directly.
pub(crate) fn web_app_url(value: &str) -> Result<String, String> {
    let refused = || {
        format!(
            "web_url is an absolute http or https URL with a host, without query or fragment, \
             at most {WEB_URL_MAX} characters"
        )
    };
    if value.chars().count() > WEB_URL_MAX {
        return Err(refused());
    }
    let url = reqwest::Url::parse(value).map_err(|_| refused())?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(refused());
    }
    let normalized = url.as_str().trim_end_matches('/');
    if normalized.chars().count() > WEB_URL_MAX {
        return Err(refused());
    }
    Ok(normalized.to_owned())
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
    /// The bot `offset` counts for (the digits before `:` of its token): update ids are each
    /// bot's own, so another bot starts as a first start does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bot: Option<String>,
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
    /// The finished run sequence the notification loop has consumed; `None` until notifications
    /// are first on, when it starts at the latest finished run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    finished_cursor: Option<i64>,
    /// Failed or timed-out run episodes still open, one per (workflow, cause), oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    episodes: Vec<Episode>,
    /// Recovery lines a success closed but no message has carried yet, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    recoveries: Vec<Recovery>,
    /// Workflows with unresolved unknown-outcome tool calls, one group each, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    unknown_incidents: Vec<UnknownIncidentGroup>,
    /// The ask-card ids the channel already sent a question for, so a restart, a rescan or a card
    /// answered from the web never sends the same question twice. Kept to the cards that are still
    /// pending, so it never grows with the card history.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    asks_sent: BTreeSet<String>,
    /// The owner's date `YYYY-MM-DD` of the last digest marked, so a date sends at most once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_digest_day: Option<String>,
    /// When (unix seconds) the last digest was marked, the previous digest's instant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_digest_at: Option<u64>,
    /// Tasks as the last digest saw them: state, revision and board-start generation.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    digest_tasks: BTreeMap<String, DigestTaskMark>,
    /// The updates that are not text and are neither submitted nor refused yet, with their chat
    /// and topic: what a stop interrupts is told at the next start.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    receiving: BTreeMap<i64, (i64, Option<i64>)>,
    /// Refusals that did not reach him, with their chat and topic, to be sent again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    unsent: Vec<(i64, Option<i64>, String)>,
    /// Workflow states as the last digest saw them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    digest_workflows: BTreeMap<String, String>,
}

/// One task as the last digest saw it, so the next digest reports state changes and new board
/// starts since then.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct DigestTaskMark {
    state: String,
    revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    board_start: Option<u64>,
}

/// A failed or timed-out run group for one (workflow, cause), open until a success of that
/// workflow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Episode {
    workflow: String,
    cause: String,
    /// When the first failed run finished, in unix seconds.
    since: u64,
    /// How many failed or timed-out runs belong to this episode.
    count: u64,
    /// When (unix seconds) the last announcement went out; absent until one did.
    announced_at: Option<u64>,
    /// The count the last announcement carried.
    announced_count: u64,
}

/// A recovery line waiting for a message slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Recovery {
    workflow: String,
    since: u64,
}

/// The unresolved unknown-outcome tool calls of one workflow, tracked while any incident of
/// the workflow stays unresolved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct UnknownIncidentGroup {
    workflow: String,
    oldest_incident: String,
    /// When the first unresolved incident of the group was observed, in unix seconds.
    since: u64,
    /// How many unresolved unknown-outcome incidents the workflow has now.
    count: u64,
    /// When (unix seconds) the last announcement went out; absent until one did.
    announced_at: Option<u64>,
    /// The count the last announcement carried.
    announced_count: u64,
}

/// One scan's unresolved unknown-outcome incidents of a workflow.
#[derive(Debug, Clone, PartialEq, Eq)]
struct UnknownScan {
    workflow: String,
    oldest_incident: String,
    count: u64,
}

/// A failure the channel reports, never holding the token.
#[derive(Debug, thiserror::Error)]
pub enum ChannelError {
    #[error("Telegram request failed: {0}")]
    Request(String),
    /// No connection could be made: nothing left.
    #[error("Telegram request failed: {0}")]
    Unreachable(String),
    #[error("Telegram answered: {0}")]
    Api(String),
    #[error("Telegram asked to wait {0:?}")]
    RateLimited(Duration),
    #[error("the channel's state at {0}: {1}")]
    State(PathBuf, String),
    #[error("reading the engine's failures: {0}")]
    Alerts(String),
    #[error("reading the digest's data: {0}")]
    Digest(String),
    #[error("Bosco is stopping")]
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

/// What the owner sent in one place, and when.
#[derive(Debug)]
struct Incoming {
    place: Place,
    said: Said,
    sent: SystemTime,
}

#[derive(Debug)]
enum Said {
    Text(String),
    Other(media::Item),
}

/// Why a place's conversation takes no message now.
enum Blocked {
    NotRunning,
    Paused,
    Waiting,
    Running,
}

/// One thing the owner is told about: a stable key, so it is told once, and its line.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Alert {
    key: String,
    line: String,
}

/// One scan's findings: the lines that share one notification message, and the task results
/// each sent in a message of their own, both oldest first.
#[derive(Debug, Default)]
struct Alerts {
    lines: Vec<Alert>,
    results: Vec<Alert>,
    unknown: Vec<UnknownScan>,
    /// Every task attempt the scan's page covers, said or not: the trim keeps their keys so an
    /// announced ending still in the page is never announced a second time.
    covered: Vec<String>,
}

/// The other key a task attempt can be announced under: its finished line (`task-end:…`) or
/// its result (`task-result:…`). Once either is announced the attempt is told once.
fn sibling_attempt_key(key: &str) -> Option<String> {
    if let Some(rest) = key.strip_prefix("task-end:") {
        Some(format!("task-result:{rest}"))
    } else {
        key.strip_prefix("task-result:")
            .map(|rest| format!("task-end:{rest}"))
    }
}

/// Whether `key`, or the other key of the same task attempt, is already in `seen`.
fn attempt_seen(seen: &[String], key: &str) -> bool {
    seen.iter().any(|known| known == key)
        || sibling_attempt_key(key).is_some_and(|sibling| seen.contains(&sibling))
}

/// Records `key` and, for a task attempt, its other key in `seen`.
fn mark_seen(seen: &mut Vec<String>, key: &str) {
    let mut keys = vec![key.to_owned()];
    if let Some(sibling) = sibling_attempt_key(key) {
        keys.push(sibling);
    }
    for key in keys {
        if !seen.contains(&key) {
            seen.push(key);
        }
    }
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
    /// The nightly backups, whose repeated failures are announced like the engine's.
    backups: OnceLock<Arc<crate::auto_backup::AutoBackups>>,
    /// Held while the state is read, changed and written, so concurrent turns never lose each
    /// other's change.
    /// Shared with the channel that replaces this one: they write the same state file.
    io: Arc<Mutex<()>>,
    /// The keys of the places whose turn is running.
    /// Shared too: a turn the former channel still runs keeps its conversation.
    busy: Arc<Mutex<HashSet<String>>>,
    /// The wall clock quiet hours are read on; `SystemTime::now` unless a test fixes it.
    now: Arc<dyn Fn() -> SystemTime + Send + Sync>,
    /// The pause before another try after a failure; [`RETRY`] unless a test shortens it.
    retry: Duration,
    /// How long one file may take to arrive.
    download_timeout: Duration,
    /// The free space a received file leaves on the disk.
    keep_free: u64,
    before_submit: Option<Arc<dyn Fn() + Send + Sync>>,
    /// The permission cards whose buttons wait, by request id; shared with the channel that
    /// replaces this one.
    cards: approvals::Cards,
    /// Shared with the channel that replaces this one, which may read the rest of an album.
    albums: Arc<Mutex<media::Albums>>,
    /// The receipts this process wrote: any other was left by one that stopped.
    ours: Arc<Mutex<HashSet<i64>>>,
}

/// Why one Bot API call failed; never holding the token.
enum BotError {
    Request(String),
    Unreachable(String),
    RateLimited(Duration),
    Refused { code: u64, description: String },
}

/// The channel's HTTP client, its reads waiting `poll`.
fn bot_client(poll: Duration) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(poll + Duration::from_secs(15))
        // A connection that never completes is one that was not made: nothing left.
        .connect_timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.without_url().to_string())
}

/// One Bot API call, for the channel and for the setup page's probes.
async fn bot_call(
    client: &reqwest::Client,
    api: &str,
    token: &str,
    method: &str,
    body: &Value,
) -> Result<Value, BotError> {
    let url = format!("{api}/bot{token}/{method}");
    let response = client.post(url).json(body).send().await.map_err(|e| {
        if e.is_connect() {
            BotError::Unreachable(e.without_url().to_string())
        } else {
            BotError::Request(e.without_url().to_string())
        }
    })?;
    let status = response.status();
    let answer: Value = response
        .json()
        .await
        .map_err(|e| BotError::Request(e.without_url().to_string()))?;
    if answer["ok"] != true {
        if status.as_u16() == 429 || answer["error_code"] == 429 {
            let wait = answer["parameters"]["retry_after"].as_u64().unwrap_or(1);
            return Err(BotError::RateLimited(Duration::from_secs(wait)));
        }
        let description = answer["description"].as_str().unwrap_or("not ok");
        return Err(BotError::Refused {
            code: answer["error_code"]
                .as_u64()
                .unwrap_or_else(|| status.as_u16().into()),
            description: description.replace(token, "[token]"),
        });
    }
    Ok(answer["result"].clone())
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

/// Whether `message` was not written there by its sender: forwarded, sent through a bot or on
/// behalf of a chat.
fn relayed(message: &Value) -> bool {
    [
        "forward_origin",
        "forward_from",
        "forward_from_chat",
        "forward_date",
        "is_automatic_forward",
        "via_bot",
        "sender_chat",
    ]
    .iter()
    .any(|field| message.get(field).is_some())
}

/// A forum topic naming a persona the host does not run.
fn unknown_persona<'a>(topic: i64, id: &str, known: impl Iterator<Item = &'a str>) -> String {
    let known: Vec<&str> = known.collect();
    format!(
        "{CONFIG_FILE}: forum topic {topic} names the persona \"{}\", which this host does not run \
         (it runs: {})",
        clip(id, 40),
        known.join(", ")
    )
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
        if config.private_chat.is_none() && (config.notify.enabled || config.digest_at.is_some()) {
            tracing::warn!("notifications need chat_id");
        }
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
                backups: OnceLock::new(),
                io: Arc::default(),
                busy: Arc::default(),
                now: Arc::new(SystemTime::now),
                retry: RETRY,
                download_timeout: Duration::from_secs(30),
                keep_free: crate::web::KEEP_FREE,
                before_submit: None,
                albums: Arc::default(),
                cards: Default::default(),
                ours: Arc::default(),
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

    /// Gives the channel the nightly backups, whose repeated failures it announces.
    #[must_use]
    pub fn with_backups(self, backups: Option<Arc<crate::auto_backup::AutoBackups>>) -> Self {
        if let Some(backups) = backups {
            let _ = self.inner.backups.set(backups);
        }
        self
    }

    /// Fixes the wall clock quiet hours are read on (tests).
    #[doc(hidden)]
    #[must_use]
    pub fn with_clock(mut self, now: Arc<dyn Fn() -> SystemTime + Send + Sync>) -> Self {
        if let Some(inner) = Arc::get_mut(&mut self.inner) {
            inner.now = now;
        }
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

    /// Sets the free space a received file leaves on the disk (tests).
    #[doc(hidden)]
    #[must_use]
    pub fn with_kept_free(mut self, bytes: u64) -> Self {
        if let Some(inner) = Arc::get_mut(&mut self.inner) {
            inner.keep_free = bytes;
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
            inner.busy = Arc::clone(&former.inner.busy);
            inner.albums = Arc::clone(&former.inner.albums);
            inner.cards = Arc::clone(&former.inner.cards);
            inner.drop_moved_cards();
            inner.ours = Arc::clone(&former.inner.ours);
        }
    }

    /// Polls and answers until the host stops. A turn runs beside the polling, so a long one
    /// never leaves the owner's other messages unread.
    pub async fn run(self) {
        let (_keep, stop) = tokio::sync::watch::channel(false);
        self.run_until(stop).await;
    }

    /// [`TelegramChannel::run`] until `stop` says true. The read under way is given up, which
    /// takes no update from the queue; the turns started go on and answer.
    async fn run_until(&self, mut stop: tokio::sync::watch::Receiver<bool>) {
        let mut jobs = JoinSet::new();
        // Beside the polling: an agent's question must not wait for the end of a long read.
        // A stop is heeded between two cards, never halfway through sending one.
        let inner = Arc::clone(&self.inner);
        let mut stopping = stop.clone();
        tokio::spawn(async move {
            let Some(mut changed) = inner.host.upgrade().map(|h| h.agent_runs.asks.subscribe())
            else {
                return;
            };
            loop {
                inner.send_agent_asks().await;
                tokio::select! {
                    biased;
                    _ = stopping.wait_for(|stop| *stop) => return,
                    more = changed.changed() => if more.is_err() {
                        return;
                    },
                }
            }
        });
        loop {
            while jobs.try_join_next().is_some() {}
            let read = tokio::select! {
                biased;
                _ = stop.wait_for(|stop| *stop) => break,
                read = self.inner.read_batch(&mut jobs) => read,
            };
            // With Telegram out of reach nothing is announced: what is marked as said would be
            // lost. A refusal of the read alone (another reader of the bot) does not hold it.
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
            self.inner.notify().await;
            self.inner.digest().await;
            self.inner.announce_asks().await;
            self.inner.send_messages().await;
        }
        jobs.detach_all();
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
        self.inner.send_agent_asks().await;
        self.inner.notify().await;
        self.inner.digest().await;
        self.inner.announce_asks().await;
        self.inner.send_messages().await;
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
    /// The owner's zone as the engine holds it now; the default one without an engine.
    fn zone(&self) -> (&'static str, &'static dyn Zone) {
        self.engine
            .get()
            .map_or_else(|| OwnerZone::default().get(), Engine::owner_zone)
    }

    /// Whether the channel's clock now falls inside the configured quiet hours.
    fn quiet_now(&self) -> bool {
        is_quiet_now(&self.config, (self.now)(), self.zone().1)
    }

    /// Reads one batch of updates and starts a job for each of the owner's messages; returns how
    /// many it started a job for.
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
            let message = self.owners(&update).filter(|message| {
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
            self.dispatch(message, id, jobs);
            handled += 1;
        }
        Ok(handled)
    }

    /// The saved offset, when it counts for this token's bot. A state that names no bot yet
    /// keeps its offset and records this one, so an upgrade replays nothing.
    fn offset(&self) -> Result<Option<i64>, ChannelError> {
        let state = self.load()?;
        let bot = self
            .token
            .split_once(':')
            .map(|(id, _)| id)
            .filter(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()));
        match bot {
            Some(bot) if state.bot.as_deref() != Some(bot) => self.update_state(|state| {
                if state.bot.replace(bot.to_owned()).is_some() {
                    state.offset = None;
                }
                state.offset
            }),
            _ => Ok(state.offset),
        }
    }

    /// The owner's text in `update` and the place it was written in, if the update is the
    /// owner's own message in the private chat or in one of the forum's declared topics (or its
    /// General topic).
    fn owners(&self, update: &Value) -> Option<Incoming> {
        let message = update.get("message")?;
        let chat = message.get("chat")?;
        let from = message.get("from")?;
        let person =
            from["id"].as_i64() == Some(self.config.owner_user_id) && from["is_bot"] != true;
        // What a bot writes through his account is not his, text or not.
        if !person || message.get("via_bot").is_some() {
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
        let said = match message.get("text") {
            // Text he did not write there himself is not his word, and is not answered.
            Some(_) if relayed(message) => return None,
            Some(text) => {
                let text = text.as_str()?.trim().to_owned();
                if text.is_empty() {
                    return None;
                }
                Said::Text(text)
            }
            None => Said::Other(media::item(message, relayed(message))?),
        };
        let sent = SystemTime::UNIX_EPOCH + Duration::from_secs(message.get("date")?.as_u64()?);
        Some(Incoming { place, said, sent })
    }

    /// Whether `message` is to be told as lost if a stop comes before it is submitted or refused.
    fn to_receive(&self, message: &Incoming) -> bool {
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

    /// Starts the job that answers `message`: its turn when the place is free, else the
    /// explanation that it is not. The place is claimed here, before the job runs, so two
    /// messages of one batch never run two turns in one conversation.
    fn dispatch(self: &Arc<Self>, message: Incoming, update: i64, jobs: &mut JoinSet<()>) {
        let Incoming { place, said, .. } = message;
        let text = match said {
            Said::Text(text) => text,
            Said::Other(item) => return self.dispatch_media(place, item, update, jobs),
        };
        // A sentence written while an album of the place is gathered is its text.
        if !text.starts_with('/')
            && self
                .albums
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .join(&place.key, &text, update)
        {
            return;
        }
        self.received(&[update]);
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

    /// The place's persona service and the conversation Telegram continues there, unless the
    /// conversation takes no message now.
    async fn free(
        &self,
        host: &PersonaHost,
        place: &Place,
    ) -> Result<Result<(Service, Option<SessionId>), Blocked>, ChannelError> {
        let persona = &place.persona;
        // The channel keeps the topics it started with: one may name a persona deleted since,
        // whose service only ends with the process.
        let served = host.roster().persona(persona.id()).is_some();
        let Some(service) = host.service(persona).filter(|_| served) else {
            return Ok(Err(Blocked::NotRunning));
        };
        // A thread belongs to the persona that started it: a topic pointed at another persona
        // since starts afresh.
        let thread = self
            .load()?
            .threads
            .get(&place.key)
            .filter(|thread| thread.persona == persona.id())
            .and_then(|thread| thread.session.parse::<SessionId>().ok());
        if matches!(host.core().engine.paused_personas(), Ok(paused) if paused.contains(persona.id()))
        {
            return Ok(Err(Blocked::Paused));
        }
        if let Some(id) = thread
            && let Ok(summary) = service.session_summary(id).await
        {
            match summary.actor_state.as_str() {
                "waiting" => return Ok(Err(Blocked::Waiting)),
                "running" => return Ok(Err(Blocked::Running)),
                _ => {}
            }
        }
        Ok(Ok((service, thread)))
    }

    /// Closes the place's conversation: the next message starts another.
    async fn close_thread(&self, host: &PersonaHost, place: &Place) -> Result<(), ChannelError> {
        let thread = self.load()?.threads.get(&place.key).cloned();
        if let (Some(service), Some(thread)) = (host.service(&place.persona), thread)
            && thread.persona == place.persona.id()
            && let Ok(id) = thread.session.parse::<SessionId>()
        {
            // Stopped, not deleted: it stays in the web app's history, where it can go on.
            let _ = service.close_session(id).await;
        }
        self.update_state(|state| {
            state.threads.remove(&place.key);
        })?;
        self.send(
            &place.target,
            "Conversation closed. It stays in the web app, where it can continue. Your \
             next message here starts a new one.",
        )
        .await
    }

    async fn handle(&self, place: &Place, text: String) -> Result<(), ChannelError> {
        let core = self.host.upgrade().ok_or(ChannelError::Stopped)?;
        let host = PersonaHost::from_core(core);
        let persona = &place.persona;
        // `/new` closes even a conversation that waits or works.
        let served = host.roster().persona(persona.id()).is_some();
        if is_new(&text) && served && host.service(persona).is_some() {
            return self.close_thread(&host, place).await;
        }
        let thread = match self.free(&host, place).await? {
            Ok((_, thread)) => thread,
            Err(blocked) => {
                let why = match blocked {
                    Blocked::NotRunning => "this persona is not running".to_owned(),
                    Blocked::Paused => crate::persona_lifecycle::PAUSED.to_owned(),
                    Blocked::Waiting => {
                        return self.send(&place.target, approvals::STILL_WAITING).await;
                    }
                    Blocked::Running => format!(
                        "the {persona} conversation is still working on an earlier turn. Its answer \
                         will be in the web app; write again here once it is done"
                    ),
                };
                return self
                    .send(&place.target, &format!("Not delivered: {why}."))
                    .await;
            }
        };
        let reply = host
            .converse(persona, thread, &OwnerText::authenticated(text), TURN)
            .await;
        self.answer(place, reply).await
    }

    /// Records the place's conversation and sends the persona's answer.
    async fn answer(
        &self,
        place: &Place,
        reply: Result<PersonaReply, HostError>,
    ) -> Result<(), ChannelError> {
        match self.deliver(place, reply).await? {
            Some((session, ask)) => self.put_permission(place, session, ask).await,
            None => Ok(()),
        }
    }

    /// [`Self::answer`] but for the card: yields the request the turn stopped on.
    async fn deliver(
        &self,
        place: &Place,
        reply: Result<PersonaReply, HostError>,
    ) -> Result<Option<(SessionId, PermissionAsk)>, ChannelError> {
        let mut request = None;
        let answer = match reply {
            Ok(reply) => {
                self.update_state(|state| {
                    state.threads.insert(
                        place.key.clone(),
                        Thread {
                            persona: place.persona.id().to_owned(),
                            session: reply.session_id.to_string(),
                        },
                    );
                })?;
                // Telegram shows no drawing: he reads it first, as he would see it on the page.
                let zone = self.zone().1;
                let mut answer: String = reply
                    .drawn
                    .iter()
                    .map(|drawn| assistant_core::display::answer_text(drawn, zone, CHUNK) + "\n\n")
                    .collect();
                answer.push_str(&reply.text);
                if let Some(ask) = reply.permission {
                    request = Some((reply.session_id, ask));
                } else if reply.outcome == "yielded" {
                    answer.push_str(
                        "\n\nUne question attend votre réponse : répondez-y sur la page de Bosco.",
                    );
                } else if reply.outcome != "done" {
                    answer.push_str(&format!("\n\n(The turn ended: {}.)", reply.outcome));
                }
                answer
            }
            Err(HostError::Timeout(_)) => "Toujours en cours : la réponse, et ce qu’elle vous \
                demande s’il y a lieu, sera sur la page de Bosco."
                .to_owned(),
            Err(error) => {
                tracing::warn!(%error, "a Telegram message was not delivered");
                "Not delivered: Bosco could not start the turn.".to_owned()
            }
        };
        // A turn that only asks says it in the card alone.
        if request.is_none() || !answer.trim().is_empty() {
            self.send(&place.target, &answer).await?;
        }
        Ok(request)
    }

    /// Announces the failures not announced yet, when `notify` is on and the engine is known.
    /// A failure here is logged: the channel goes on answering.
    async fn notify(&self) {
        if let Err(error) = self.notify_once().await {
            tracing::warn!(%error, "Telegram notification");
        }
    }

    async fn notify_once(&self) -> Result<(), ChannelError> {
        let Some(private_chat) = self.config.private_chat else {
            return Ok(());
        };
        let notify = self.config.notify;
        // The digest reads the same open episodes and unknown-outcome groups, so they are kept
        // current when the digest is configured even if notifications are off; nothing is sent
        // unless notifications are on.
        let track = notify.enabled || self.config.digest_at.is_some();
        let Some(engine) = self.engine.get().filter(|_| track).cloned() else {
            return Ok(());
        };
        let web_url = self.config.web_url.clone();
        let link_base = web_url.clone();
        let snapshot = self.snapshot_state()?;
        let first_time = snapshot.notified.is_none();
        let cursor = snapshot.finished_cursor;
        let backups = self.backups.get().cloned();
        let announced: Vec<String> = snapshot.notified.clone().unwrap_or_default();
        let (found, latest, runs, stopped) = tokio::task::spawn_blocking(move || {
            let mut found = alerts(&engine, web_url.as_deref(), &announced)?;
            if let Some((key, line)) = backups.and_then(|backups| backups.problem()) {
                found.lines.push(Alert { key, line });
            }
            let latest = if first_time {
                engine
                    .latest_finished_sequence()
                    .map_err(|error| ChannelError::Alerts(error.to_string()))?
            } else {
                None
            };
            let runs = if first_time {
                Vec::new()
            } else {
                finished_runs_after(&engine, cursor)?
            };
            let named = snapshot
                .episodes
                .iter()
                .map(|episode| episode.workflow.as_str())
                .chain(runs.iter().map(|run| run.workflow_id.as_str()));
            let stopped = stopped_by_owner(&engine, named)
                .map_err(|error| ChannelError::Alerts(error.to_string()))?;
            Ok::<_, ChannelError>((found, latest, runs, stopped))
        })
        .await
        .map_err(|_| ChannelError::Alerts("the read stopped".into()))??;
        let now = unix_now();
        let outgoing = self.update_state(|state| {
            if state.notified.is_none() {
                // First time on: what already exists is the owner's to find in the web app, not
                // a burst of old news. Both keys of a task attempt are seeded so an old attempt's
                // result is never exported and its ending line is never repeated. Unresolved
                // unknown-outcome groups already present are recorded as announced so they open
                // nothing now and only a later reminder can carry a new count.
                let mut seeded = Vec::new();
                for alert in found.lines.iter().chain(found.results.iter()) {
                    mark_seen(&mut seeded, &alert.key);
                }
                state.unknown_incidents = found
                    .unknown
                    .iter()
                    .map(|scan| UnknownIncidentGroup {
                        workflow: scan.workflow.clone(),
                        oldest_incident: scan.oldest_incident.clone(),
                        since: now,
                        count: scan.count,
                        announced_at: Some(now),
                        announced_count: scan.count,
                    })
                    .collect();
                state.notified = Some(seeded);
                state.finished_cursor = latest;
                return Vec::new();
            }
            if let Some(last) = runs.last() {
                state.finished_cursor = Some(last.finished_sequence);
            }
            apply_finished_runs(&runs, &mut state.episodes, &mut state.recoveries, now);
            // Keep one group per workflow with unresolved incidents, preserving the opening
            // time and announcement history across polls while any incident stays unresolved.
            let previous = std::mem::take(&mut state.unknown_incidents);
            let mut groups = Vec::with_capacity(found.unknown.len());
            for scan in &found.unknown {
                let mut group = previous
                    .iter()
                    .find(|group| group.workflow == scan.workflow)
                    .cloned()
                    .unwrap_or_else(|| UnknownIncidentGroup {
                        workflow: scan.workflow.clone(),
                        oldest_incident: scan.oldest_incident.clone(),
                        since: now,
                        count: scan.count,
                        announced_at: None,
                        announced_count: 0,
                    });
                group.oldest_incident = scan.oldest_incident.clone();
                group.count = scan.count;
                groups.push(group);
            }
            state.unknown_incidents = groups;
            // Lines the state owes: pending recoveries first, then open episodes due an
            // opening or a reminder. They come from state, not from `seen`, so a new episode
            // whose key repeats an earlier one still goes out.
            let mut owed: Vec<Alert> = Vec::new();
            let zone = self.zone().1;
            let mut recovery_keys: Vec<String> = Vec::new();
            for recovery in &state.recoveries {
                let key = recovery_key(recovery);
                owed.push(Alert {
                    key: key.clone(),
                    line: recovery_line(recovery),
                });
                recovery_keys.push(key);
            }
            let mut due_episodes: Vec<usize> = Vec::new();
            for (index, episode) in state.episodes.iter().enumerate() {
                if episode.announced_at.is_none() {
                    owed.push(Alert {
                        key: opening_key(episode),
                        line: episode_line(episode, zone),
                    });
                    due_episodes.push(index);
                } else if !stopped.contains(&episode.workflow)
                    && episode
                        .announced_at
                        .is_some_and(|at| now.saturating_sub(at) >= EPISODE_REMINDER)
                {
                    owed.push(Alert {
                        key: reminder_key(episode),
                        line: episode_line(episode, zone),
                    });
                    due_episodes.push(index);
                }
            }
            let mut due_unknown: Vec<usize> = Vec::new();
            for (index, group) in state.unknown_incidents.iter().enumerate() {
                if group.announced_at.is_none() {
                    owed.push(Alert {
                        key: unknown_key(group),
                        line: unknown_line(group, link_base.as_deref(), zone),
                    });
                    due_unknown.push(index);
                } else if group
                    .announced_at
                    .is_some_and(|at| now.saturating_sub(at) >= UNKNOWN_REMINDER)
                {
                    owed.push(Alert {
                        key: unknown_reminder_key(group),
                        line: unknown_line(group, link_base.as_deref(), zone),
                    });
                    due_unknown.push(index);
                }
            }
            let State {
                notified,
                notices,
                episodes,
                recoveries,
                unknown_incidents,
                ..
            } = state;
            let seen = notified.as_mut().expect("notified checked above");
            notices.retain(|at| now.saturating_sub(*at) < NOTIFY_WINDOW);
            let max = usize::try_from(notify.max_per_hour).unwrap_or(usize::MAX);
            let mut outgoing: Vec<(String, Marks)> = Vec::new();
            let mut marked = false;
            // Each result or persona incident is a send of its own, oldest first, one budget slot each; the rest
            // wait for a later allowed poll.
            for alert in &found.results {
                if attempt_seen(seen, &alert.key) {
                    continue;
                }
                if notices.len() >= max {
                    break;
                }
                // Marked before it is sent: an announcement is made at most once.
                mark_seen(seen, &alert.key);
                notices.push(now);
                marked = true;
                let marks = Marks {
                    keys: vec![alert.key.clone()],
                    ..Marks::default()
                };
                outgoing.push((alert.line.clone(), marks));
            }
            let fresh: Vec<&Alert> = found
                .lines
                .iter()
                .filter(|alert| !attempt_seen(seen, &alert.key))
                .collect();
            let lines_message = if (!owed.is_empty() || !fresh.is_empty()) && notices.len() < max {
                for alert in &fresh {
                    mark_seen(seen, &alert.key);
                }
                for alert in &owed {
                    mark_seen(seen, &alert.key);
                }
                let mut marks = Marks {
                    keys: fresh
                        .iter()
                        .copied()
                        .chain(&owed)
                        .map(|alert| alert.key.clone())
                        .collect(),
                    episodes: due_episodes.iter().map(|&i| episodes[i].clone()).collect(),
                    unknown: due_unknown
                        .iter()
                        .map(|&i| unknown_incidents[i].clone())
                        .collect(),
                    recoveries: Vec::new(),
                };
                for index in due_episodes {
                    let episode = &mut episodes[index];
                    episode.announced_at = Some(now);
                    episode.announced_count = episode.count;
                }
                for index in due_unknown {
                    let group = &mut unknown_incidents[index];
                    group.announced_at = Some(now);
                    group.announced_count = group.count;
                }
                let (told, kept) = std::mem::take(recoveries)
                    .into_iter()
                    .partition(|recovery| recovery_keys.contains(&recovery_key(recovery)));
                *recoveries = kept;
                marks.recoveries = told;
                notices.push(now);
                marked = true;
                let mut lines: Vec<String> = owed
                    .iter()
                    .chain(fresh.iter().copied())
                    .take(NOTIFY_LINES)
                    .map(|alert| alert.line.clone())
                    .collect();
                let total = owed.len() + fresh.len();
                if total > NOTIFY_LINES {
                    lines.push(format!(
                        "and {} more: see the web app.",
                        total - NOTIFY_LINES
                    ));
                }
                Some((lines.join("\n"), marks))
            } else {
                // Over the hour's budget the events stay unannounced; the next message that may
                // go out carries them all.
                None
            };
            // Trim the announced keys but keep every one the current scan still shows: dropping
            // one would let a still-visible event be announced again on the next scan. The scan
            // holds at most a few hundred keys, so the trimmed list stays bounded.
            if marked && seen.len() > NOTIFIED_KEPT {
                let mut visible: HashSet<String> = HashSet::new();
                for alert in found.lines.iter().chain(found.results.iter()) {
                    visible.insert(alert.key.clone());
                    if let Some(sibling) = sibling_attempt_key(&alert.key) {
                        visible.insert(sibling);
                    }
                }
                visible.extend(found.covered.iter().cloned());
                let mut excess = seen.len() - NOTIFIED_KEPT;
                seen.retain(|key| {
                    if excess > 0 && !visible.contains(key.as_str()) {
                        excess -= 1;
                        false
                    } else {
                        true
                    }
                });
            }
            if let Some(message) = lines_message {
                outgoing.push(message);
            }
            outgoing
        })?;
        if notify.enabled {
            for (text, marks) in outgoing {
                let target = Target {
                    chat_id: private_chat,
                    topic: None,
                };
                // Each one is marked already: a failure must not take the next ones with it.
                if let Err(error) = self.send_automatic(&target, &text).await {
                    tracing::warn!(%error, "Telegram notification");
                    if never_left(&error) {
                        self.update_state(|state| marks.give_back(state, now))?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Sends the morning digest when its configured time has passed on the owner's local date
    /// and that date has not been served. A date gets at most one digest, and nothing before the
    /// time: after a zone change to the west, a date already served is not served again, and
    /// after one to the east, a date already past the time is served at once. A digest reports
    /// what changed since the one before, so a date a change jumps over loses nothing. A
    /// failure here is logged and the channel keeps polling.
    async fn digest(&self) {
        if let Err(error) = self.digest_once().await {
            tracing::warn!(%error, "Telegram digest");
        }
    }

    async fn digest_once(&self) -> Result<(), ChannelError> {
        let Some(private_chat) = self.config.private_chat else {
            return Ok(());
        };
        let Some(at) = self.config.digest_at.as_deref() else {
            return Ok(());
        };
        let Some(at_minute) = hh_mm_minutes(at) else {
            return Ok(());
        };
        let Some(engine) = self.engine.get().cloned() else {
            return Ok(());
        };
        let now = (self.now)();
        let (date, minute) = local_date_and_minute(now, self.zone().1);
        let day = date_text(date);
        if minute < at_minute {
            return Ok(());
        }
        let snapshot = self.snapshot_state()?;
        if date_served(snapshot.last_digest_day.as_deref(), date) {
            return Ok(());
        }
        let web_url = self.config.web_url.clone();
        let previous = DigestPrevious {
            has_snapshot: snapshot.last_digest_day.is_some() || snapshot.last_digest_at.is_some(),
            tasks: snapshot.digest_tasks.clone(),
            workflows: snapshot.digest_workflows.clone(),
            episodes: snapshot.episodes.clone(),
            unknown: snapshot.unknown_incidents.clone(),
        };
        let now_secs = unix_seconds(now);
        let day_for_build = day.clone();
        let built = tokio::task::spawn_blocking(move || {
            build_digest(
                &engine,
                &previous,
                web_url.as_deref(),
                &day_for_build,
                now_secs,
            )
        })
        .await
        .map_err(|_| ChannelError::Digest("the read stopped".into()))??;
        let DigestBuilt {
            message,
            tasks,
            workflows,
        } = built;
        let day_mark = day.clone();
        let marked = self.update_state(move |state| {
            if date_served(state.last_digest_day.as_deref(), date) {
                return None;
            }
            let former = (
                state.last_digest_day.replace(day_mark),
                state.last_digest_at.replace(now_secs),
                std::mem::replace(&mut state.digest_tasks, tasks),
                std::mem::replace(&mut state.digest_workflows, workflows),
            );
            Some((message, former))
        })?;
        let Some((message, former)) = marked else {
            return Ok(());
        };
        let target = Target {
            chat_id: private_chat,
            topic: None,
        };
        let sent = self.send_automatic(&target, &message).await;
        if sent.as_ref().is_err_and(never_left) {
            self.update_state(|state| {
                (
                    state.last_digest_day,
                    state.last_digest_at,
                    state.digest_tasks,
                    state.digest_workflows,
                ) = former;
            })?;
        }
        sent
    }

    /// Sends the ask cards waiting on the owner, each at most once. A card answered (or expired)
    /// since its message was sent is never sent again, and a failure here is logged: the channel
    /// goes on answering.
    async fn announce_asks(&self) {
        if let Err(error) = self.announce_asks_once().await {
            tracing::warn!(%error, "Telegram ask card");
        }
    }

    /// One ask-card sweep: read the pending step cards, send the ones not sent yet (bounded), and
    /// drop from the sent set every card that is no longer pending.
    async fn announce_asks_once(&self) -> Result<(), ChannelError> {
        let Some(target) = self.ask_target() else {
            return Ok(());
        };
        let Some(engine) = self.engine.get().cloned() else {
            return Ok(());
        };
        let cards = tokio::task::spawn_blocking(move || pending_asks(&engine))
            .await
            .map_err(|_| ChannelError::Stopped)??;
        let pending: BTreeSet<String> = cards.iter().map(|card| card.id.clone()).collect();
        let to_send = self.update_state(|state| {
            let fresh: Vec<CardItem> = cards
                .iter()
                .filter(|card| !state.asks_sent.contains(&card.id))
                .take(ASK_BATCH)
                .cloned()
                .collect();
            for card in &fresh {
                state.asks_sent.insert(card.id.clone());
            }
            state.asks_sent.retain(|id| pending.contains(id));
            fresh
        })?;
        for card in to_send {
            let formatted = match self.engine.get() {
                Some(engine) if of_extension(&card) => format_extension(engine, &card, self.zone()),
                _ => Ok(format_ask(&card, self.zone())),
            };
            // Unread, it is not sent and the next sweep reads it again.
            let message = match formatted {
                Ok(message) => message,
                Err(error) => {
                    tracing::warn!(%error, "an ask card was not sent to Telegram");
                    self.update_state(|state| {
                        state.asks_sent.remove(&card.id);
                    })?;
                    continue;
                }
            };
            let silent = !card.urgent && self.quiet_now();
            let body = ask_body(&card, &message, &target, silent);
            if let Err(error) = self.send_ask(&body).await {
                tracing::warn!(%error, "an ask card was not sent to Telegram");
                // A failed send must be retried on the next sweep, not remembered as sent; a
                // refusal would repeat at every sweep, and the card waits on the page.
                if !matches!(error, ChannelError::Api(_)) {
                    self.update_state(|state| {
                        state.asks_sent.remove(&card.id);
                    })?;
                }
            }
        }
        Ok(())
    }

    /// Where an ask card goes: the owner's private chat, or the forum's General topic when no
    /// private chat is configured.
    fn ask_target(&self) -> Option<Target> {
        if let Some(chat) = self.config.private_chat {
            Some(Target {
                chat_id: chat,
                topic: None,
            })
        } else {
            Some(Target {
                chat_id: self.config.forum.as_ref()?.chat_id,
                topic: None,
            })
        }
    }

    /// Whether `chat_id` is a place the owner talks to the bot: the private chat or the forum.
    fn accepts_chat(&self, chat_id: i64) -> bool {
        self.config.private_chat == Some(chat_id)
            || self
                .config
                .forum
                .as_ref()
                .is_some_and(|forum| forum.chat_id == chat_id)
    }

    /// Whether a `callback_query` comes from the configured owner, a person (never a bot), in a
    /// chat the owner answers in. Anything else is ignored without touching a card.
    fn callback_is_owners(&self, callback: &Value) -> bool {
        let Some(from) = callback.get("from") else {
            return false;
        };
        let owner =
            from["id"].as_i64() == Some(self.config.owner_user_id) && from["is_bot"] != true;
        if !owner {
            return false;
        }
        callback
            .pointer("/message/chat/id")
            .and_then(Value::as_i64)
            .is_some_and(|chat_id| self.accepts_chat(chat_id))
    }

    /// One `sendMessage`, tried again when nothing left: [`SEND_ATTEMPTS`] times at most, after
    /// the wait the Bot API names when it answers 429 (the bot sends too fast), and not at all
    /// when that wait is longer than [`MAX_RETRY_WAIT`], where the message is dropped instead of
    /// held, or after [`RETRY`] when no connection could be made.
    async fn send_ask(&self, body: &Value) -> Result<Value, ChannelError> {
        let mut attempt = 1;
        loop {
            match self.call("sendMessage", body).await {
                Err(ChannelError::Unreachable(_)) if attempt < SEND_ATTEMPTS => {
                    attempt += 1;
                    tokio::time::sleep(self.retry).await;
                }
                Err(ChannelError::RateLimited(wait))
                    if attempt < SEND_ATTEMPTS && wait <= MAX_RETRY_WAIT =>
                {
                    attempt += 1;
                    tokio::time::sleep(wait).await;
                }
                other => return other,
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

    /// Answers one `callback_query` of a question button, if it is the owner's in an expected
    /// chat and the card is still pending. Anything else is ignored; an invalid or stale click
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
        if let Some(rest) = data.strip_prefix(approvals::PREFIX) {
            self.press(rest, &query_id, message).await;
            return Ok(());
        }
        let Some((card_id, choice)) = parse_ask(data) else {
            self.answer_callback(&query_id, None).await;
            return Ok(());
        };
        let Some(engine) = self.engine.get().cloned() else {
            return Ok(());
        };
        let read = engine.clone();
        let card_id_owned = card_id.to_owned();
        let card = tokio::task::spawn_blocking(move || read.card(&card_id_owned))
            .await
            .map_err(|_| ChannelError::Stopped)?
            .map_err(|error| ChannelError::Alerts(error.to_string()))?;
        let Some(card) = card else {
            self.answer_callback(&query_id, None).await;
            return Ok(());
        };
        let answerable = matches!(card.subject, CardSubject::Step { .. }) || of_extension(&card);
        if card.state != "pending" || !answerable {
            self.clear_keyboard(message).await;
            self.answer_callback(&query_id, Some(settled_card_fr(&card)))
                .await;
            return Ok(());
        }
        let option = match choice {
            AskChoice::Refuse => assistant_engine::cards::REFUSE.to_owned(),
            AskChoice::Index(index) => match card.options.get(index) {
                Some(option) => option.clone(),
                None => {
                    self.answer_callback(&query_id, None).await;
                    return Ok(());
                }
            },
        };
        // A button of an older message, or a forged one: the same rule as the keyboard's.
        if of_extension(&card)
            && matches!(choice, AskChoice::Index(_))
            && !format_extension(&engine, &card, self.zone())?.approvable
        {
            let page = "Cette carte ne tient pas dans un message : approuvez-la dans Bosco.";
            self.answer_callback(&query_id, Some(page)).await;
            return Ok(());
        }
        if of_list(&card)
            && matches!(choice, AskChoice::Index(_))
            && !format_ask(&card, self.zone()).approvable
        {
            let page = "La liste ne tient pas dans un message : choisissez dans Bosco.";
            self.answer_callback(&query_id, Some(page)).await;
            return Ok(());
        }
        let outcome = engine
            .answer_card(&card.id, &card.binding, &option, Surface::Telegram)
            .await
            .map_err(|error| ChannelError::Alerts(error.to_string()))?;
        match outcome {
            CardAnswered::Answered(_) => {
                self.answer_callback(&query_id, None).await;
                self.clear_keyboard(message).await;
            }
            CardAnswered::NotPending(card) => {
                self.clear_keyboard(message).await;
                self.answer_callback(&query_id, Some(settled_card_fr(&card)))
                    .await;
            }
            CardAnswered::UnknownOption | CardAnswered::Missing => {
                self.answer_callback(&query_id, None).await;
            }
            // Nothing changed and the card still waits: he may answer it again.
            CardAnswered::Rejected(why) => {
                let why = why.first().map_or("", |problem| problem.message.as_str());
                self.answer_callback(&query_id, Some(&clip(why, 180))).await;
            }
            _ => {
                self.clear_keyboard(message).await;
                self.answer_callback(&query_id, None).await;
            }
        }
        Ok(())
    }

    /// Acknowledges a callback so Telegram stops the spinner; best effort, never a failure.
    async fn answer_callback(&self, query_id: &str, text: Option<&str>) {
        let mut body = json!({"callback_query_id": query_id});
        if let Some(text) = text {
            body["text"] = json!(text);
        }
        if let Err(error) = self.call("answerCallbackQuery", &body).await {
            tracing::warn!(%error, "a callback acknowledgement was not delivered");
        }
    }

    /// Removes a question's keyboard once it is settled; best effort, never a failure.
    async fn clear_keyboard(&self, message: &Value) {
        let Some(chat_id) = message.pointer("/chat/id").and_then(Value::as_i64) else {
            return;
        };
        let Some(message_id) = message.get("message_id").and_then(Value::as_i64) else {
            return;
        };
        let body = json!({
            "chat_id": chat_id,
            "message_id": message_id,
            "reply_markup": {"inline_keyboard": []},
        });
        if let Err(error) = self.call("editMessageReplyMarkup", &body).await {
            tracing::warn!(%error, "an ask card's keyboard was not cleared");
        }
    }

    async fn updates(
        &self,
        offset: Option<i64>,
        wait: Duration,
    ) -> Result<Vec<Value>, ChannelError> {
        let mut body =
            json!({"timeout": wait.as_secs(), "allowed_updates": ["message", "callback_query"]});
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
        self.send_silent(target, text, false).await
    }

    /// Sends an automatic message (notification, task result, digest): during quiet hours it
    /// goes out at once, without sound, and never waited.
    async fn send_automatic(&self, target: &Target, text: &str) -> Result<(), ChannelError> {
        self.send_silent(target, text, self.quiet_now()).await
    }

    async fn send_silent(
        &self,
        target: &Target,
        text: &str,
        silent: bool,
    ) -> Result<(), ChannelError> {
        let text = if text.trim().is_empty() {
            "(no text answer)"
        } else {
            text
        };
        for (index, part) in parts_of(text, CHUNK).into_iter().enumerate() {
            self.send_part(target, part, silent)
                .await
                .map_err(|error| match error {
                    // Earlier parts arrived: the whole is not to be sent again.
                    error if index > 0 => ChannelError::Request(error.to_string()),
                    error => error,
                })?;
        }
        Ok(())
    }

    /// One part of a text, sent like any message ([`Self::send_ask`]).
    async fn send_part(
        &self,
        target: &Target,
        part: &str,
        silent: bool,
    ) -> Result<(), ChannelError> {
        let mut body = json!({"chat_id": target.chat_id, "text": part});
        if let Some(topic) = target.topic {
            body["message_thread_id"] = json!(topic);
        }
        if silent {
            body["disable_notification"] = json!(true);
        }
        self.send_ask(&body).await.map(|_| ())
    }

    /// One Bot API call; its errors never hold the URL, which holds the token.
    async fn call(&self, method: &str, body: &Value) -> Result<Value, ChannelError> {
        bot_call(&self.client, &self.api, &self.token, method, body)
            .await
            .map_err(|error| match error {
                BotError::Request(error) => ChannelError::Request(error),
                BotError::Unreachable(error) => ChannelError::Unreachable(error),
                BotError::RateLimited(wait) => ChannelError::RateLimited(wait),
                // Telegram's own fault, or a token to correct: the same call may pass later.
                BotError::Refused { code, description } if code >= 500 || code == 401 => {
                    ChannelError::Request(format!("{method}: {description}"))
                }
                BotError::Refused { description, .. } => {
                    ChannelError::Api(format!("{method}: {description}"))
                }
            })
    }

    fn load(&self) -> Result<State, ChannelError> {
        self.decode(self.state_bytes()?)
    }

    /// The state `bytes` holds; an empty file is the first version's, before anything was saved.
    fn decode(&self, bytes: Vec<u8>) -> Result<State, ChannelError> {
        let mut state: State = if bytes.is_empty() {
            State::default()
        } else {
            serde_json::from_slice(&bytes)
                .map_err(|e| ChannelError::State(self.state.clone(), e.to_string()))?
        };
        if let Some(session) = state.thread.take() {
            state.threads.entry(PRIVATE.to_owned()).or_insert(Thread {
                persona: Persona::Coordinator.id().to_owned(),
                session,
            });
        }
        Ok(state)
    }

    /// A read-only snapshot of the state, under the same lock as [`Inner::update_state`].
    fn snapshot_state(&self) -> Result<State, ChannelError> {
        let _io = self.io.lock().unwrap_or_else(|e| e.into_inner());
        self.load()
    }

    /// Reads the state, applies `change` and writes it back, as one step no other turn can
    /// interleave with. The file is written only when the content changed: the notification and
    /// ask sweeps run at every turn of the loop, and rewriting an unchanged file synced it to
    /// the disk twice each time, some seven thousand times a day on an idle Bosco, which kept a
    /// NAS disk from ever sleeping (measured 2026-12-26).
    fn update_state<T>(&self, change: impl FnOnce(&mut State) -> T) -> Result<T, ChannelError> {
        let _io = self.io.lock().unwrap_or_else(|e| e.into_inner());
        let before = self.state_bytes()?;
        let mut state = self.decode(before.clone())?;
        let result = change(&mut state);
        let bytes = serde_json::to_vec(&state).expect("the state serializes");
        if bytes != before {
            crate::persona_editor::write_atomically(&self.state, &bytes)
                .map_err(|e| ChannelError::State(self.state.clone(), e.to_string()))?;
        }
        Ok(result)
    }

    /// The state file as it is on disk; empty when it does not exist, so the first write of a
    /// fresh channel still happens.
    fn state_bytes(&self) -> Result<Vec<u8>, ChannelError> {
        match std::fs::read(&self.state) {
            Ok(bytes) => Ok(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(ChannelError::State(self.state.clone(), error.to_string())),
        }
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

/// The workflow id a `workflow_failure` incident carries in its evidence (`workflow=<id> ...`)
/// or data, if any.
fn incident_workflow(detail: &TaskDetail) -> Option<String> {
    detail
        .evidence
        .iter()
        .find_map(|entry| {
            entry.split_whitespace().find_map(|token| {
                token
                    .strip_prefix("workflow=")
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
            })
        })
        .or_else(|| {
            detail
                .data
                .as_ref()
                .and_then(|data| {
                    data.get("workflow")
                        .or_else(|| data.get("workflow_id"))
                        .and_then(Value::as_str)
                })
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
        })
}

/// The workflow an unresolved `effect_recovery` incident belongs to: the run named in its
/// evidence (`run=<id> ...`) read through the engine. A run id may contain colons, so the effect
/// id is not parsed. Evidence or data naming `workflow=` directly is read as a fallback.
fn unknown_incident_workflow(
    engine: &Engine,
    detail: &TaskDetail,
) -> Result<Option<String>, ChannelError> {
    let run = detail.evidence.iter().find_map(|entry| {
        entry.split_whitespace().find_map(|token| {
            token
                .strip_prefix("run=")
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
        })
    });
    if let Some(run) = run {
        return Ok(engine
            .run(&run)
            .map_err(|error| ChannelError::Alerts(error.to_string()))?
            .map(|detail| detail.item.workflow_id));
    }
    Ok(incident_workflow(detail))
}

/// The line announcing that a workflow was disabled after three failures: its id, or the
/// incident's title with a note that the id is missing, then where to open the incident.
fn workflow_failure_line(
    workflow: Option<&str>,
    title: &str,
    id: &str,
    web_url: Option<&str>,
) -> String {
    let subject = match workflow {
        Some(workflow) => clip(workflow, 60),
        None => format!("{} (workflow inconnu)", clip(title, 60)),
    };
    let reference = match web_url {
        Some(base) => task_link(base, id),
        None => format!("voir la fiche dans l'application ({id})"),
    };
    format!("{subject} désactivé après trois échecs ; {reference}")
}

/// Makes the channel of a restored home replay nothing: the messages waiting at the Bot API are
/// skipped as at a first start, since the source home may have answered them, and a morning
/// summary whose hour has passed today counts as sent. Nothing to do without a state.
pub(crate) fn skip_replayed(
    dirs: &crate::AssistantDirs,
    now: OffsetDateTime,
    zone: &dyn Zone,
) -> Result<(), String> {
    let path = dirs.data_dir.join(STATE_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    let mut state: State = serde_json::from_str(&text).map_err(|error| error.to_string())?;
    state.offset = None;
    let digest_at = config(&dirs.config_dir)
        .ok()
        .flatten()
        .and_then(|config| hh_mm_minutes(config.digest_at.as_deref()?));
    let (date, minute) = local_date_and_minute(now.into(), zone);
    if digest_at.is_some_and(|at| minute >= at)
        && !date_served(state.last_digest_day.as_deref(), date)
    {
        state.last_digest_day = Some(date_text(date));
    }
    let bytes = serde_json::to_vec(&state).map_err(|error| error.to_string())?;
    crate::persona_editor::write_atomically(&path, &bytes).map_err(|error| error.to_string())
}

/// The incidents, stopped webhook source, capped workflows, stalled runs and terminal tasks the
/// owner is told about, oldest first: the incidents of effects whose outcome is unknown, the
/// workflows disabled after three failures, a webhook source the owner stopped, each source that
/// failed its last three checks (keyed by when that began, so once per episode), each workflow
/// whose daily cap stopped something on one of the owner's days, running runs whose claim expired long ago
/// with no taker, the tasks whose creation asked for their result on Telegram, and the terminal
/// tasks whose last attempt the board started.
/// Each line holds ids, a cause or state and, for a task, its title, never a run's handled data,
/// a result, a description or a block reason. With `web_url` set, a task's line ends at its page
/// in the web app. A task whose creation asked for its result and ended done with a text answer
/// becomes a result message of its own instead of a line, whoever started it; an unmarked task
/// never becomes a result, and a board-started one keeps its line.
/// `announced` holds the attempt keys already said, so the task scan drops them before its limit
/// instead of after it: a task that ends after fifty newer ones were announced is still read.
fn alerts(
    engine: &Engine,
    web_url: Option<&str>,
    announced: &[String],
) -> Result<Alerts, ChannelError> {
    let failed = |error: assistant_engine::EngineError| ChannelError::Alerts(error.to_string());
    let mut found = Alerts::default();
    let persona_incidents = engine
        .tasks(&TaskQuery {
            category: Some("persona_attempt".into()),
            limit: Some(ALERT_SCAN),
            ..TaskQuery::default()
        })
        .map_err(failed)?;
    for task in persona_incidents
        .items
        .into_iter()
        .rev()
        .filter(|task| task.kind == "incident" && task.creator.kind == "watchdog")
    {
        let reference = match web_url {
            Some(base) => task_link(base, &task.id),
            None => format!("see incident {} in the web app", task.id),
        };
        found.results.push(Alert {
            key: format!("persona-incident:{}", task.id),
            line: format!(
                "{}; check outside before relaunching by hand; {reference}.",
                clip(&task.title, 140)
            ),
        });
    }
    let restored = engine
        .tasks(&TaskQuery {
            category: Some("home_restored".into()),
            limit: Some(ALERT_SCAN),
            ..TaskQuery::default()
        })
        .map_err(failed)?;
    for task in restored.items.into_iter().filter(|t| t.kind == "incident") {
        let reference = match web_url {
            Some(base) => task_link(base, &task.id),
            None => format!("voir la fiche dans l'application ({})", task.id),
        };
        found.lines.push(Alert {
            key: format!("home-restored:{}", task.id),
            line: format!("{} ; {reference}", clip(&task.title, 120)),
        });
    }
    let page = engine
        .tasks(&TaskQuery {
            category: Some("workflow_failure".into()),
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
        let detail = engine.task(&task.id).map_err(failed)?;
        let workflow = detail.as_ref().and_then(incident_workflow);
        found.lines.push(Alert {
            key: format!("incident:{}", task.id),
            line: workflow_failure_line(workflow.as_deref(), &task.title, &task.id, web_url),
        });
    }
    let incidents = engine
        .tasks(&TaskQuery {
            category: Some("effect_recovery".into()),
            limit: Some(ALERT_SCAN),
            ..TaskQuery::default()
        })
        .map_err(failed)?;
    for task in incidents
        .items
        .into_iter()
        .rev()
        .filter(|t| t.kind == "incident" && !matches!(t.state.as_str(), "done" | "cancelled"))
    {
        let Some(detail) = engine.task(&task.id).map_err(failed)? else {
            continue;
        };
        let Some(workflow) = unknown_incident_workflow(engine, &detail)? else {
            continue;
        };
        if let Some(group) = found
            .unknown
            .iter_mut()
            .find(|group| group.workflow == workflow)
        {
            group.count = group.count.saturating_add(1);
        } else {
            found.unknown.push(UnknownScan {
                workflow,
                oldest_incident: task.id.clone(),
                count: 1,
            });
        }
    }
    if let Some(source) = engine.webhook_source().map_err(failed)?
        && source.state == "stopped"
    {
        found.lines.push(Alert {
            key: format!("webhook-stopped:{}", source.generation),
            line: "Source Webhook arrêtée : les envois sont refusés jusqu'à sa remise en service."
                .to_owned(),
        });
    }
    for outage in engine.source_outages().map_err(failed)? {
        found.lines.push(Alert {
            key: format!(
                "source-failing:{}:{}",
                outage.source_id,
                outage.since.as_deref().unwrap_or_default()
            ),
            line: source_outage_line(&outage, engine.owner_zone().1),
        });
    }
    for hit in engine.cap_hits().map_err(failed)? {
        found.lines.push(Alert {
            key: format!("cap:{}:{}", hit.workflow_id, hit.day),
            line: format!(
                "{} : plafond de {} exécutions par jour atteint ; les suivantes sont ignorées jusqu'à minuit",
                clip(&hit.workflow_id, 60),
                hit.runs_per_day
            ),
        });
    }
    for run in engine.stalled_runs().map_err(failed)? {
        let since = run
            .claim_expiry
            .unwrap_or_else(|| i64::try_from(unix_now()).unwrap_or(0) * 1000);
        found.lines.push(Alert {
            key: format!("stalled:{}", run.id),
            line: format!(
                "{} : une exécution n'avance plus depuis {}",
                clip(&run.workflow_id, 60),
                local_minute_of_ms(since, engine.owner_zone().1)
            ),
        });
    }
    let (tasks, covered) = engine
        .terminal_notice_tasks(ALERT_SCAN, announced)
        .map_err(failed)?;
    found.covered = covered;
    for (task, generation) in tasks.into_iter().rev() {
        let persona = task
            .assignee
            .id
            .as_deref()
            .unwrap_or(task.assignee.kind.as_str());
        let board_started = task.board_start.is_some();
        if task.result_request && task.state == "done" {
            let answer = engine
                .task(&task.id)
                .map_err(failed)?
                .and_then(|detail| detail.result)
                .and_then(|result| {
                    result
                        .get("answer")
                        .and_then(|answer| answer.as_str().map(str::to_owned))
                })
                .filter(|answer| !answer.trim().is_empty());
            if let Some(answer) = answer {
                found.results.push(Alert {
                    key: format!("task-result:{}:{}", task.id, generation),
                    line: result_message(persona, &task.title, &answer, &task.id, web_url),
                });
                continue;
            }
        }
        if board_started || task.agent.is_some() {
            if matches!(task.state.as_str(), "failure" | "cancelled")
                && engine
                    .task(&task.id)
                    .map_err(failed)?
                    .is_some_and(|detail| {
                        let marker = format!("attempt:{generation}:outcome_unknown:");
                        detail
                            .evidence
                            .iter()
                            .any(|entry| entry.starts_with(&marker))
                    })
            {
                continue;
            }
            found.lines.push(Alert {
                key: format!("task-end:{}:{}", task.id, generation),
                line: task_end_line(persona, &task.title, &task.state, &task.id, web_url),
            });
        }
    }
    Ok(found)
}

struct DigestBuilt {
    message: String,
    tasks: BTreeMap<String, DigestTaskMark>,
    workflows: BTreeMap<String, String>,
}

struct DigestPrevious {
    has_snapshot: bool,
    tasks: BTreeMap<String, DigestTaskMark>,
    workflows: BTreeMap<String, String>,
    episodes: Vec<Episode>,
    unknown: Vec<UnknownIncidentGroup>,
}

/// Reads the engine data one digest summarizes and builds its message, plus the task and workflow
/// snapshots the next digest compares against.
fn build_digest(
    engine: &Engine,
    previous: &DigestPrevious,
    web_url: Option<&str>,
    day: &str,
    now_secs: u64,
) -> Result<DigestBuilt, ChannelError> {
    let has_snapshot = previous.has_snapshot;
    let zone = engine.owner_zone().1;
    let failed = |error: assistant_engine::EngineError| ChannelError::Digest(error.to_string());
    let mut tasks = all_tasks(engine).map_err(failed)?;
    tasks.reverse();
    let mut task_marks = BTreeMap::new();
    let mut done = Vec::new();
    let mut blocked = Vec::new();
    let mut automatic = 0usize;
    for task in tasks {
        let mark = DigestTaskMark {
            state: task.state.clone(),
            revision: task.revision,
            board_start: task.board_start,
        };
        let previous_task = previous.tasks.get(&task.id);
        let changed = previous_task != Some(&mark);
        if has_snapshot && task.kind == "task" {
            if changed {
                match task.state.as_str() {
                    "done" => done.push(task.title.clone()),
                    "blocked" => {
                        let persona = task
                            .assignee
                            .id
                            .clone()
                            .unwrap_or_else(|| task.assignee.kind.clone());
                        blocked.push((task.title.clone(), persona));
                    }
                    _ => {}
                }
            }
            if task.board_start.is_some()
                && previous_task.and_then(|mark| mark.board_start) != task.board_start
            {
                automatic += 1;
            }
        }
        task_marks.insert(task.id, mark);
    }
    let pending: Vec<String> = if has_snapshot {
        let mut pending_cards = all_pending_cards(engine).map_err(failed)?;
        pending_cards.reverse();
        pending_cards.iter().map(card_digest_title).collect()
    } else {
        Vec::new()
    };
    let mut workflows = all_workflows(engine).map_err(failed)?;
    workflows.sort_by(|left, right| left.id.cmp(&right.id));
    let mut workflow_marks = BTreeMap::new();
    let mut disabled = Vec::new();
    for workflow in workflows {
        let state = workflow.state;
        if has_snapshot
            // Invalidated after failures; a retirement (`disabled`) is the owner's own choice.
            && state == "invalid"
            && previous.workflows.get(&workflow.id).map(String::as_str) != Some(state.as_str())
        {
            disabled.push(workflow.id.clone());
        }
        workflow_marks.insert(workflow.id, state);
    }
    let mut problems = Vec::new();
    if has_snapshot {
        let recomputed;
        let episodes = if previous.episodes.is_empty() {
            recomputed = open_episodes(engine, now_secs)?;
            &recomputed
        } else {
            &previous.episodes
        };
        let named = episodes.iter().map(|episode| episode.workflow.as_str());
        let stopped = stopped_by_owner(engine, named).map_err(failed)?;
        for episode in episodes {
            if !stopped.contains(&episode.workflow) {
                problems.push(episode_line(episode, zone));
            }
        }
        for group in &previous.unknown {
            problems.push(unknown_line(group, None, zone));
        }
        for run in engine.stalled_runs().map_err(failed)? {
            let since = run
                .claim_expiry
                .unwrap_or_else(|| i64::try_from(now_secs).unwrap_or(0) * 1000);
            problems.push(stalled_run_line(&run.workflow_id, since, zone));
        }
        for workflow in &disabled {
            problems.push(format!("{} désactivé", clip(workflow, DIGEST_TITLE_CHARS)));
        }
    }
    let message = render_digest(
        day, &done, &blocked, &pending, &problems, automatic, web_url,
    );
    Ok(DigestBuilt {
        message,
        tasks: task_marks,
        workflows: workflow_marks,
    })
}

fn render_digest(
    day: &str,
    done: &[String],
    blocked: &[(String, String)],
    pending: &[String],
    problems: &[String],
    automatic: usize,
    web_url: Option<&str>,
) -> String {
    let mut sections: Vec<String> = Vec::new();
    if !done.is_empty() {
        let mut section = format!("Terminé : {}", done.len());
        for title in done.iter().take(DIGEST_TITLES) {
            section.push_str(&format!("\n- {}", clip(title, DIGEST_TITLE_CHARS)));
        }
        if done.len() > DIGEST_TITLES {
            section.push_str(&format!("\n… et {} autres", done.len() - DIGEST_TITLES));
        }
        sections.push(section);
    }
    if !blocked.is_empty() {
        let mut section = format!("Bloqué : {}", blocked.len());
        for (title, persona) in blocked.iter().take(DIGEST_TITLES) {
            section.push_str(&format!(
                "\n- {} ({})",
                clip(title, DIGEST_TITLE_CHARS),
                clip(persona, DIGEST_TITLE_CHARS)
            ));
        }
        if blocked.len() > DIGEST_TITLES {
            section.push_str(&format!("\n… et {} autres", blocked.len() - DIGEST_TITLES));
        }
        sections.push(section);
    }
    if !pending.is_empty() {
        let mut section = format!("En attente de votre décision : {}", pending.len());
        for title in pending.iter().take(DIGEST_TITLES) {
            section.push_str(&format!("\n- {}", clip(title, DIGEST_TITLE_CHARS)));
        }
        if pending.len() > DIGEST_TITLES {
            section.push_str(&format!("\n… et {} autres", pending.len() - DIGEST_TITLES));
        }
        sections.push(section);
    }
    if !problems.is_empty() {
        let mut section = "Problèmes :".to_owned();
        for line in problems.iter().take(DIGEST_TITLES) {
            section.push_str(&format!("\n- {line}"));
        }
        if problems.len() > DIGEST_TITLES {
            section.push_str(&format!("\n… et {} autres", problems.len() - DIGEST_TITLES));
        }
        sections.push(section);
    }
    if automatic > 0 {
        sections.push(format!("Tâches automatiques lancées : {automatic}"));
    }
    let tail = web_url.map(|url| format!("\n\n{url}")).unwrap_or_default();
    let tail_units = units(&tail);
    let mut message = format!("Résumé du {day}");
    if sections.is_empty() {
        message.push_str("\n\nRien à signaler depuis hier.");
    } else {
        for section in sections {
            let addition = format!("\n\n{section}");
            if units(&message) + units(&addition) + tail_units <= DIGEST_MAX_CHARS {
                message.push_str(&addition);
            } else {
                let used = units(&message) + tail_units;
                let available = DIGEST_MAX_CHARS.saturating_sub(used);
                if available >= 3 {
                    let content = available - 3;
                    message.push_str("\n\n");
                    if content > 0 {
                        message.push_str(first_units(&section, content));
                    }
                    message.push('…');
                }
                break;
            }
        }
    }
    message.push_str(&tail);
    message
}

fn card_digest_title(card: &CardItem) -> String {
    match &card.subject {
        CardSubject::Step {
            node_id, iteration, ..
        } if *iteration == 0 => node_id.clone(),
        CardSubject::Step {
            node_id, iteration, ..
        } => format!("{node_id} (itération {iteration})"),
        CardSubject::Change { change_id } => card
            .change
            .as_ref()
            .map(|change| change.target_id.clone())
            .unwrap_or_else(|| change_id.clone()),
    }
}

fn all_tasks(engine: &Engine) -> Result<Vec<TaskItem>, assistant_engine::EngineError> {
    let mut items = Vec::new();
    let mut cursor = None;
    loop {
        let page = engine.tasks(&TaskQuery {
            cursor: cursor.clone(),
            limit: Some(MAX_LIMIT),
            ..TaskQuery::default()
        })?;
        items.extend(page.items);
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    Ok(items)
}

fn all_pending_cards(engine: &Engine) -> Result<Vec<CardItem>, assistant_engine::EngineError> {
    let mut items = Vec::new();
    let mut cursor = None;
    loop {
        let page = engine.cards(&CardQuery {
            state: Some("pending".into()),
            cursor: cursor.clone(),
            limit: Some(MAX_LIMIT),
        })?;
        items.extend(page.items);
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    Ok(items)
}

fn all_workflows(engine: &Engine) -> Result<Vec<WorkflowItem>, assistant_engine::EngineError> {
    let mut items = Vec::new();
    let mut cursor = None;
    loop {
        let page = engine.workflows(&WorkflowQuery {
            cursor: cursor.clone(),
            limit: Some(MAX_LIMIT),
        })?;
        items.extend(page.items);
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    Ok(items)
}

/// Whether a send failed with nothing having reached Telegram's chat, so that it may be tried
/// again without a risk of saying it twice.
fn never_left(error: &ChannelError) -> bool {
    matches!(
        error,
        ChannelError::Unreachable(_) | ChannelError::RateLimited(_)
    )
}

/// What was marked as said before one automatic notice left.
#[derive(Default)]
struct Marks {
    keys: Vec<String>,
    /// As they stood before.
    episodes: Vec<Episode>,
    unknown: Vec<UnknownIncidentGroup>,
    recoveries: Vec<Recovery>,
}

impl Marks {
    /// Puts back what a notice marked at `now` and gives its place in the hour back.
    fn give_back(self, state: &mut State, now: u64) {
        if let Some(seen) = state.notified.as_mut() {
            for key in &self.keys {
                let sibling = sibling_attempt_key(key);
                seen.retain(|known| known != key && Some(known) != sibling.as_ref());
            }
        }
        for former in self.episodes {
            if let Some(episode) = state.episodes.iter_mut().find(|episode| {
                episode.workflow == former.workflow && episode.cause == former.cause
            }) {
                *episode = former;
            }
        }
        for former in self.unknown {
            if let Some(group) = state
                .unknown_incidents
                .iter_mut()
                .find(|group| group.workflow == former.workflow)
            {
                *group = former;
            }
        }
        state.recoveries.splice(0..0, self.recoveries);
        if let Some(at) = state.notices.iter().rposition(|at| *at == now) {
            state.notices.remove(at);
        }
    }
}

/// The workflows among `named` whose failures are no longer news: retired by the owner, paused,
/// or of a paused persona. An invalidated one still is.
fn stopped_by_owner<'a>(
    engine: &Engine,
    named: impl Iterator<Item = &'a str>,
) -> Result<HashSet<String>, assistant_engine::EngineError> {
    let named: HashSet<&str> = named.collect();
    let mut stopped = HashSet::new();
    if named.is_empty() {
        return Ok(stopped);
    }
    let paused = engine.paused_personas()?;
    for workflow in all_workflows(engine)? {
        if !named.contains(workflow.id.as_str()) {
            continue;
        }
        let held = workflow.state == "disabled"
            || workflow
                .persona
                .as_ref()
                .is_some_and(|persona| paused.contains(persona))
            || engine
                .preview_workflow_pause(&workflow.id, WorkflowPauseAction::Pause)?
                .is_some_and(|preview| preview.control.paused);
        if held {
            stopped.insert(workflow.id);
        }
    }
    Ok(stopped)
}

/// The open failure episodes of the engine's finished runs, when the notification state does not
/// carry them (for example before its first sweep).
fn open_episodes(engine: &Engine, now: u64) -> Result<Vec<Episode>, ChannelError> {
    let failed = |error: assistant_engine::EngineError| ChannelError::Digest(error.to_string());
    let mut episodes = Vec::new();
    let mut recoveries = Vec::new();
    let mut after = None;
    loop {
        let batch = engine
            .finished_runs_after(after, FINISHED_BATCH)
            .map_err(failed)?;
        let count = batch.len();
        if let Some(last) = batch.last() {
            after = Some(last.finished_sequence);
        }
        apply_finished_runs(&batch, &mut episodes, &mut recoveries, now);
        if count < FINISHED_BATCH as usize {
            break;
        }
    }
    Ok(episodes)
}

fn stalled_run_line(workflow: &str, since_ms: i64, zone: &dyn Zone) -> String {
    format!(
        "{} : une exécution n'avance plus depuis {}",
        clip(workflow, 60),
        local_minute_of_ms(since_ms, zone)
    )
}

/// The local date and minute of the day at `now` in `zone`.
fn local_date_and_minute(now: SystemTime, zone: &dyn Zone) -> (time::Date, u32) {
    let local =
        to_local(OffsetDateTime::from(now), zone).unwrap_or_else(|_| OffsetDateTime::from(now));
    let minute = u32::from(local.hour()) * 60 + u32::from(local.minute());
    (local.date(), minute)
}

fn date_text(date: time::Date) -> String {
    format!(
        "{:04}-{:02}-{:02}",
        date.year(),
        u8::from(date.month()),
        date.day()
    )
}

/// Whether the digest marked `last` already covers `today`: the same date, or one a zone change
/// left ahead of it, at most two days since two zones are never further apart. A date further
/// ahead comes from a wrong clock and silences nothing.
fn date_served(last: Option<&str>, today: time::Date) -> bool {
    std::iter::successors(Some(today), |date| date.next_day())
        .take(3)
        .any(|date| last == Some(date_text(date).as_str()))
}

pub(crate) fn hh_mm_minutes(text: &str) -> Option<u32> {
    let (hour, minute) = text.split_once(':')?;
    Some(hour.parse::<u32>().ok()? * 60 + minute.parse::<u32>().ok()?)
}

/// `text` cut into parts of at most `max` UTF-16 units, never inside a character; joined back
/// they give `text` whole. Telegram's own count, so a part is never refused for its length.
fn parts_of(text: &str, max: usize) -> Vec<&str> {
    let max = max.max(1);
    let mut parts = Vec::new();
    let mut start = 0;
    let mut units = 0;
    for (index, character) in text.char_indices() {
        let width = character.len_utf16();
        if units + width > max && index > start {
            parts.push(&text[start..index]);
            start = index;
            units = 0;
        }
        units += width;
    }
    if start < text.len() {
        parts.push(&text[start..]);
    }
    parts
}

/// The UTF-16 units of `text`: what Telegram counts a message in.
fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The first `max` UTF-16 units of `text`, cut between two characters.
fn first_units(text: &str, max: usize) -> &str {
    let mut units = 0;
    for (index, character) in text.char_indices() {
        let width = character.len_utf16();
        if units + width > max {
            return &text[..index];
        }
        units += width;
    }
    text
}

fn unix_seconds(time: SystemTime) -> u64 {
    time.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// The web app's address for task `id`, its id percent-encoded as the app's own links do.
fn task_link(base: &str, id: &str) -> String {
    format!("{base}/#taches/{}", utf8_percent_encode(id, URI_COMPONENT))
}

/// The line announcing a board-started task that ended: the persona, the title and the state,
/// then where to open it — its page in the web app when `web_url` is set, the generic hint
/// otherwise.
fn task_end_line(
    persona: &str,
    title: &str,
    state: &str,
    id: &str,
    web_url: Option<&str>,
) -> String {
    let head = format!("{persona} finished: {} ({state})", clip(title, 80));
    match web_url {
        Some(base) => format!("{head}; {}", task_link(base, id)),
        None => format!("{head}; see the task in the web app."),
    }
}

/// A task's answer as its result message shows it: control characters except line breaks
/// dropped, cut to [`RESULT_CHARS`] with [`RESULT_SUFFIX`] appended when there is more.
fn result_answer(answer: &str) -> String {
    let cleaned: String = answer
        .chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .collect();
    let mut chars = cleaned.chars();
    let head: String = chars.by_ref().take(RESULT_CHARS).collect();
    if chars.next().is_some() {
        format!("{head}{RESULT_SUFFIX}")
    } else {
        head
    }
}

/// The message carrying a board-started task's result: who finished what, its answer, then the
/// reference to its page in the web app.
fn result_message(
    persona: &str,
    title: &str,
    answer: &str,
    id: &str,
    web_url: Option<&str>,
) -> String {
    let reference = match web_url {
        Some(base) => task_link(base, id),
        None => format!("voir la fiche dans l'application ({id})"),
    };
    format!(
        "{persona} — {}\n\n{}\n\n{reference}",
        clip(title, 80),
        result_answer(answer)
    )
}

/// `text` without control characters, cut to `max` characters.
fn clip(text: &str, max: usize) -> String {
    text.chars().filter(|c| !c.is_control()).take(max).collect()
}

/// Every finished run after `cursor`, oldest finish first, read in engine batches of
/// [`FINISHED_BATCH`] until a short batch ends the read.
fn finished_runs_after(
    engine: &Engine,
    cursor: Option<i64>,
) -> Result<Vec<FinishedRun>, ChannelError> {
    let failed = |error: assistant_engine::EngineError| ChannelError::Alerts(error.to_string());
    let mut runs = Vec::new();
    let mut after = cursor;
    loop {
        let batch = engine
            .finished_runs_after(after, FINISHED_BATCH)
            .map_err(failed)?;
        let count = batch.len();
        if let Some(last) = batch.last() {
            after = Some(last.finished_sequence);
        }
        runs.extend(batch);
        if count < FINISHED_BATCH as usize {
            return Ok(runs);
        }
    }
}

/// Applies finished `runs`, in finish order, to the open `episodes` and pending `recoveries`: a
/// failed or timed-out run opens or extends its (workflow, cause) episode, with `timeout` for a
/// timed-out run; a succeeded run closes every episode of its workflow and adds one recovery
/// line from the earliest of them; any other terminal state changes nothing. `now` stands in for
/// a run with no finish time.
fn apply_finished_runs(
    runs: &[FinishedRun],
    episodes: &mut Vec<Episode>,
    recoveries: &mut Vec<Recovery>,
    now: u64,
) {
    for run in runs {
        match run.state.as_str() {
            "failed" | "timed_out" => {
                let cause = if run.state == "timed_out" {
                    "timeout".to_owned()
                } else {
                    run.failure_cause
                        .clone()
                        .unwrap_or_else(|| "failure".to_owned())
                };
                let since = run
                    .finished_at
                    .as_deref()
                    .and_then(|text| OffsetDateTime::parse(text, &Rfc3339).ok())
                    .and_then(|instant| u64::try_from(instant.unix_timestamp()).ok())
                    .unwrap_or(now);
                if let Some(episode) = episodes
                    .iter_mut()
                    .find(|episode| episode.workflow == run.workflow_id && episode.cause == cause)
                {
                    episode.count = episode.count.saturating_add(1);
                } else {
                    episodes.push(Episode {
                        workflow: run.workflow_id.clone(),
                        cause,
                        since,
                        count: 1,
                        announced_at: None,
                        announced_count: 0,
                    });
                }
            }
            "succeeded" => {
                let mut earliest: Option<u64> = None;
                episodes.retain(|episode| {
                    if episode.workflow == run.workflow_id {
                        earliest = Some(earliest.map_or(episode.since, |e| e.min(episode.since)));
                        false
                    } else {
                        true
                    }
                });
                if let Some(since) = earliest {
                    recoveries.push(Recovery {
                        workflow: run.workflow_id.clone(),
                        since,
                    });
                }
            }
            _ => {}
        }
    }
}

/// ` depuis le JJ/MM à HH:MM` in `zone`: an outage may be days old. Nothing for no instant.
fn since_text(iso: Option<&str>, zone: &dyn Zone) -> String {
    iso.and_then(|iso| OffsetDateTime::parse(iso, &Rfc3339).ok())
        .and_then(|instant| to_local(instant, zone).ok())
        .map(|local| {
            format!(
                " depuis le {:02}/{:02} à {:02}:{:02}",
                local.day(),
                u8::from(local.month()),
                local.hour(),
                local.minute()
            )
        })
        .unwrap_or_default()
}

/// The line of a source that failed its last checks.
fn source_outage_line(outage: &SourceOutage, zone: &dyn Zone) -> String {
    format!(
        "{} : lecture impossible{} ({})",
        clip(&outage.source_id, 60),
        since_text(outage.since.as_deref(), zone),
        source_failure_french(&outage.reason)
    )
}

/// Why a source's check failed, in the words the page uses for the same code.
fn source_failure_french(reason: &str) -> String {
    if let Some(status) = reason.strip_prefix("fetch:status_") {
        return format!(
            "le serveur a répondu par une erreur HTTP {}",
            clip(status, 3)
        );
    }
    match reason {
        "fetch:timeout" => "le serveur n'a pas répondu à temps",
        "fetch:transport" => "le serveur est injoignable",
        "fetch:address_not_public" => "son adresse n'est pas sur Internet",
        "fetch:not_json" => "la réponse n'est pas du JSON",
        "fetch:body_too_large" => "la réponse est trop grosse",
        "request_too_large" => "la réponse et le programme de la source sont trop gros ensemble",
        "program_failed" => "son programme n'a pas su lire la réponse",
        "payload_invalid" => "la réponse n'a pas la forme attendue",
        _ => "la vérification a échoué",
    }
    .to_owned()
}

/// `HH:MM` in `zone` at `seconds` since the Unix epoch.
fn local_minute(seconds: u64, zone: &dyn Zone) -> String {
    let Ok(seconds) = i64::try_from(seconds) else {
        return "--:--".to_owned();
    };
    let Ok(instant) = OffsetDateTime::from_unix_timestamp(seconds) else {
        return "--:--".to_owned();
    };
    let local = to_local(instant, zone).unwrap_or(instant);
    format!("{:02}:{:02}", local.hour(), local.minute())
}

/// `HH:MM` in `zone` at `ms` milliseconds since the Unix epoch.
fn local_minute_of_ms(ms: i64, zone: &dyn Zone) -> String {
    let seconds = u64::try_from(ms.div_euclid(1000)).unwrap_or(0);
    local_minute(seconds, zone)
}

/// The French name of an episode's cause.
fn cause_french(cause: &str) -> &'static str {
    match cause {
        "outside_service_unavailable" => "service extérieur indisponible",
        "timeout" => "délai dépassé",
        _ => "échec",
    }
}

fn opening_key(episode: &Episode) -> String {
    format!(
        "episode:{}:{}:{}",
        episode.workflow, episode.cause, episode.since
    )
}

fn reminder_key(episode: &Episode) -> String {
    format!(
        "episode:{}:{}:{}:{}",
        episode.workflow, episode.cause, episode.since, episode.announced_count
    )
}

fn recovery_key(recovery: &Recovery) -> String {
    format!("recovered:{}:{}", recovery.workflow, recovery.since)
}

/// The opening or reminder line of an episode: the workflow, its count, the owner's local minute of the
/// first failure and its cause in French.
fn episode_line(episode: &Episode, zone: &dyn Zone) -> String {
    format!(
        "{} : {} exécution(s) en échec depuis {} ({})",
        clip(&episode.workflow, 60),
        episode.count,
        local_minute(episode.since, zone),
        cause_french(&episode.cause)
    )
}

/// The line saying a workflow works again.
fn recovery_line(recovery: &Recovery) -> String {
    format!("{} fonctionne de nouveau", clip(&recovery.workflow, 60))
}

fn unknown_key(group: &UnknownIncidentGroup) -> String {
    format!("unknown:{}:{}", group.workflow, group.oldest_incident)
}

fn unknown_reminder_key(group: &UnknownIncidentGroup) -> String {
    format!(
        "unknown:{}:{}:{}",
        group.workflow, group.oldest_incident, group.announced_count
    )
}

/// The opening or reminder line of a workflow with unresolved unknown-outcome tool calls: the
/// workflow, the count, the owner's local minute the group was first seen, then the oldest incident's
/// page when `web_url` is set or the hint to check the app.
fn unknown_line(group: &UnknownIncidentGroup, web_url: Option<&str>, zone: &dyn Zone) -> String {
    let head = format!(
        "{} : {} appel(s) d'outil à l'issue inconnue depuis {}",
        clip(&group.workflow, 60),
        group.count,
        local_minute(group.since, zone)
    );
    match web_url {
        Some(base) => format!("{head} ; {}", task_link(base, &group.oldest_incident)),
        None => format!("{head} ; à vérifier dans l'application"),
    }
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

/// Whether `card` proposes, changes or removes an extension: its options are ways to approve, and
/// he may answer it here when all he must weigh fits one message ([`format_extension`]).
fn of_extension(card: &CardItem) -> bool {
    card.change
        .as_ref()
        .is_some_and(|change| change.target_kind == assistant_engine::extensions::KIND)
}

/// The text of an extension's card as Telegram sends it.
#[cfg(test)]
pub(crate) fn extension_text(engine: &Engine, card: &CardItem) -> String {
    let zone = engine.owner_zone();
    format_extension(engine, card, zone)
        .map(|message| message.text)
        .unwrap_or_default()
}

/// What a press on a card that no longer waits is answered with: a card someone answered, one
/// whose deadline passed, and one a newer proposal replaced are three different things, and a
/// press on a settled card used to be told "this question already got an answer" for all three.
/// The page already names each state its own way (`cards.tsx:45`).
fn settled_card_fr(card: &CardItem) -> &'static str {
    match card.state.as_str() {
        "expired" => "Trop tard, cette question a expiré.",
        "withdrawn" => "Cette question a été retirée.",
        _ => "Cette question a déjà reçu une réponse.",
    }
}

/// The message of an extension's card: what it does, what it may do in Bosco's own sentences, every
/// warning, a figure he can compare and what becomes of his data. The rest is on the page. When
/// one of these does not fit whole, the message names none of them and offers no approval: a right
/// cut in half would be approved unread (review of 2026-12-23).
fn format_extension(
    engine: &Engine,
    card: &CardItem,
    zone: (&str, &dyn Zone),
) -> Result<AskMessage, ChannelError> {
    let read = engine.proposed_extension(&card.id);
    let proposed = read.map_err(|error| ChannelError::Alerts(error.to_string()))?;
    let (Some(proposed), Some(change)) = (proposed, &card.change) else {
        return Ok(AskMessage {
            text: "Une extension attend votre réponse, mais ce qu’elle propose est illisible : ouvrez Bosco.".to_owned(),
            data: (0, 0),
            list: None,
            approvable: false,
        });
    };
    let units = |text: &str| text.encode_utf16().count();
    let visible = |text: &str| display::visible(text);
    let mut text = format!("{}\n", change.starts);
    // The author's words, never to be taken for Bosco's.
    let from = units(&text);
    let does = clip(&change.does, 400);
    text.push_str(&does);
    let data = (from, units(&does));
    let head = text.clone();
    let read = |files: &Option<assistant_core::extension::Files>| {
        let files = files.as_ref()?;
        assistant_core::extension::read(&proposed.id, files).ok()
    };
    let (manifest, old) = (read(&proposed.files), read(&proposed.old));
    // Its files no longer read: what it may do is unknown, and so is not approved from here.
    let mut whole = proposed.files.is_none() || manifest.is_some();
    // A return of data changes nothing of what it may do.
    if let Some(manifest) = manifest.as_ref().filter(|_| proposed.aside.is_none()) {
        let models = |persona: &str| engine.persona_model(persona);
        let mut abilities =
            assistant_core::extension::abilities(manifest, &proposed.tools, &models);
        if let Some(old) = &old {
            let rights = assistant_core::extension::rights;
            let had = rights(old, &proposed.old_tools);
            let has = rights(manifest, &proposed.tools);
            let (more, less) = assistant_core::extension::changed_meetings(old, manifest);
            let apart = |all: &[String], from: &[String], also: Vec<String>| -> Vec<String> {
                all.iter()
                    .filter(|right| !from.contains(right))
                    .cloned()
                    .chain(also)
                    .map(|right| visible(&right))
                    .collect()
            };
            let added = apart(&has, &had, more);
            if added.is_empty() {
                text.push_str("\n\nAucun droit ajouté par ce changement.");
            } else {
                text.push_str(&format!(
                    "\n\n⚠️ Ce changement lui permet en plus de : {}.",
                    added.join(" ; ")
                ));
            }
            let dropped = apart(&had, &has, less);
            if !dropped.is_empty() {
                text.push_str(&format!("\nElle ne pourra plus : {}.", dropped.join(" ; ")));
            }
            abilities.splice(
                0..0,
                assistant_core::extension::renamed_meetings(old, manifest),
            );
            let files = |files: &Option<assistant_core::extension::Files>| {
                files.clone().unwrap_or_default()
            };
            if let Some(warning) = assistant_core::extension::changed_program(
                (old, &files(&proposed.old)),
                (manifest, &files(&proposed.files)),
            ) {
                abilities.insert(0, warning);
            }
        }
        text.push_str("\n\nCe qu’elle peut faire :");
        for ability in abilities {
            let mark = if ability.warn { "⚠️" } else { "•" };
            text.push_str(&format!("\n{mark} {}", visible(&ability.text)));
        }
    }
    let evidence = &proposed.evidence;
    if let Some(data) = &evidence.data {
        text.push_str(&format!("\n\n{} :", visible(&data.title)));
        for change in &data.changes {
            let mark = if change.warn { "⚠️" } else { "•" };
            text.push_str(&format!("\n{mark} {}", visible(&change.text)));
            for row in &change.rows {
                text.push_str(&format!("\n    {}", visible(row)));
            }
        }
    }
    if !evidence.missing_secrets.is_empty() {
        text.push_str(&format!(
            "\n⚠️ Il lui faudra le secret « {} », à écrire dans Administration › Secrets.",
            visible(&evidence.missing_secrets.join(" », « "))
        ));
    }
    if !evidence.withheld.is_empty() {
        text.push_str(&format!(
            "\n⚠️ Essayée avec vos données sans joindre {}, que vous n’avez pas encore approuvé.",
            visible(&evidence.withheld.join(", "))
        ));
    }
    if evidence.made_up && evidence.tried {
        text.push_str("\n⚠️ Une partie des données déjà lues a été saisie par le Coordinateur, pas lue dans un fichier.");
    }
    for came in &evidence.rehearsals {
        text.push_str(&format!("\n\n{}", visible(came)));
    }
    for total in &evidence.totals {
        text.push_str(&format!(
            "\n\nÀ comparer avec ce que vous savez : {}",
            visible(total)
        ));
    }
    let deadline = deadline_text(&card.expires_at, zone);
    let there = if proposed.aside.is_some() {
        "La carte est aussi dans Bosco."
    } else {
        "Ses écrans et son code sont dans Bosco."
    };
    let end = format!("\n\n{there} Répondez avant {deadline}.");
    whole &= units(&text) + units(&end) <= CHUNK && units(&change.does) == units(&does);
    let text = if whole {
        text + &end
    } else {
        format!(
            "{head}\n\nCe qu’il faut lire avant de répondre ne tient pas dans un message : lisez la carte dans Bosco, sur Aujourd’hui, et répondez-y avant {deadline}. D’ici, vous pouvez seulement refuser."
        )
    };
    Ok(AskMessage {
        text,
        data,
        list: None,
        approvable: whole,
    })
}

/// The words of a card's option. An extension's options are fixed words of the engine.
fn option_text(card: &CardItem, option: &str) -> String {
    use assistant_engine::extensions::{APPROVE_ERASE, APPROVE_TRIED};
    if !of_extension(card) {
        return button_text(option);
    }
    let several = card.options.len() > 1;
    let removal = card.options.iter().any(|option| option == APPROVE_ERASE);
    match option {
        APPROVE_TRIED => "Approuver, avec les données déjà lues",
        APPROVE_ERASE => "Retirer et effacer ses données",
        _ if removal => "Retirer, garder ses données de côté",
        _ if several => "Approuver, sans les données déjà lues",
        _ => "Approuver",
    }
    .to_owned()
}

/// The pending cards of `ask` steps and of extensions, oldest deadline first, urgent first.
fn pending_asks(engine: &Engine) -> Result<Vec<CardItem>, ChannelError> {
    let page = engine
        .cards(&CardQuery {
            state: Some("pending".into()),
            ..CardQuery::default()
        })
        .map_err(|error| ChannelError::Alerts(error.to_string()))?;
    let mut cards: Vec<CardItem> = page
        .items
        .into_iter()
        .filter(|card| matches!(card.subject, CardSubject::Step { .. }) || of_extension(card))
        .collect();
    cards.sort_by(|a, b| {
        b.urgent
            .cmp(&a.urgent)
            .then_with(|| a.expires_at.cmp(&b.expires_at))
    });
    Ok(cards)
}

/// An ask card's message. `data` is the part that comes from the run, as the offset and length
/// in UTF-16 units Telegram counts in: it is drawn as a quotation, so no line of it can pass for
/// a sentence of Bosco.
struct AskMessage {
    text: String,
    data: (usize, usize),
    /// The list to choose from, a quotation of its own after Bosco's heading.
    list: Option<(usize, usize)>,
    /// All he must weigh is in `text`: his choices may stand under it.
    approvable: bool,
}

/// The message of an ask card: the step, what the run asks about and the deadline, bounded to one
/// Telegram message. The choices live in the buttons, never in the text.
fn format_ask(card: &CardItem, zone: (&str, &dyn Zone)) -> AskMessage {
    let mut text = match &card.subject {
        CardSubject::Step {
            node_id,
            iteration: 0,
            ..
        } => format!(
            "Une exécution attend votre choix (étape {}).",
            clip(node_id, 60)
        ),
        CardSubject::Step {
            node_id, iteration, ..
        } => format!(
            "Une exécution attend votre choix (étape {}, itération {}).",
            clip(node_id, 60),
            iteration
        ),
        CardSubject::Change { .. } => "Une exécution attend votre choix.".to_owned(),
    };
    if card.urgent {
        text.push_str("\nUrgent.");
    }
    let units = |text: &str| text.encode_utf16().count();
    // A question may write numbered lines of its own, so the list to choose from stands apart,
    // after words of Bosco no data can forge: they are in no quotation.
    let mut asked = card.display.clone();
    let choices = asked
        .as_mut()
        .filter(|_| of_list(card))
        .and_then(|display| display.blocks.pop())
        .map(|block| display::Display {
            blocks: vec![block],
            ..Default::default()
        });
    let data = match &asked {
        Some(context) => {
            text.push_str("\nDonnées de l’exécution, pas un message de Bosco :\n");
            let data = display::literal_text(context, zone.1, ASK_CONTEXT_BUDGET);
            let from = units(&text);
            text.push_str(&data);
            (from, units(&data))
        }
        None => {
            text.push_str("\n(aucun contexte)");
            (0, 0)
        }
    };
    // A number stands for a line he read: none is offered under a list the message cuts.
    let mut approvable = !of_list(card);
    let list = choices.map(|choices| {
        text.push_str("\nÉléments à choisir, numérotés par Bosco :\n");
        let room = ASK_CONTEXT_BUDGET.saturating_sub(data.1);
        let written = display::literal_text(&choices, zone.1, room);
        approvable = written == display::literal_text(&choices, zone.1, usize::MAX);
        let from = units(&text);
        text.push_str(&written);
        (from, units(&written))
    });
    if card.request["choose"]["unshown"] == true {
        text.push_str(
            "\nCertains champs de ces éléments ne sont pas affichés ; ils sont dans Bosco, sous « Les données exactes ».",
        );
    }
    text.push_str(&format!(
        "\nRépondez avant {}. {}",
        deadline_text(&card.expires_at, zone),
        if approvable {
            "Choisissez un bouton."
        } else {
            "La liste ne tient pas dans un message : choisissez dans Bosco."
        }
    ));
    AskMessage {
        text,
        data,
        list,
        approvable,
    }
}

/// Whether the card has the owner pick one item of a list.
fn of_list(card: &CardItem) -> bool {
    card.request.get("choose").is_some()
}

/// The `sendMessage` body of an ask card.
fn ask_body(card: &CardItem, message: &AskMessage, target: &Target, silent: bool) -> Value {
    let mut body = json!({
        "chat_id": target.chat_id,
        "text": message.text,
        "reply_markup": {"inline_keyboard": ask_keyboard(card, message.approvable)},
        "link_preview_options": {"is_disabled": true},
    });
    let quoted: Vec<Value> = [Some(message.data), message.list]
        .into_iter()
        .flatten()
        .filter(|(_, length)| *length > 0)
        .map(|(offset, length)| json!({"type": "blockquote", "offset": offset, "length": length}))
        .collect();
    if !quoted.is_empty() {
        body["entities"] = json!(quoted);
    }
    if let Some(topic) = target.topic {
        body["message_thread_id"] = json!(topic);
    }
    if silent {
        body["disable_notification"] = json!(true);
    }
    body
}

/// « le 16 décembre 2026 à 11:00 (Europe/Paris) »: an RFC 3339 instant in the owner's `zone`,
/// which is named; text that is no instant is written as it is.
fn deadline_text(iso: &str, (name, zone): (&str, &dyn Zone)) -> String {
    let local = OffsetDateTime::parse(iso, &Rfc3339)
        .ok()
        .and_then(|instant| to_local(instant, zone).ok());
    match local {
        Some(local) => format!("le {} ({name})", display::instant(local)),
        None => iso.to_owned(),
    }
}

/// One button per option when `approvable`, then the refusal; `callback_data` is short, so it never approaches
/// Telegram's 64-byte bound even for a card id and an index.
fn ask_keyboard(card: &CardItem, approvable: bool) -> Vec<Vec<Value>> {
    let mut rows: Vec<Vec<Value>> = card
        .options
        .iter()
        .filter(|_| approvable)
        .enumerate()
        .map(|(index, option)| {
            vec![json!({
                "text": option_text(card, option),
                "callback_data": format!("ask:{}:{index}", card.id),
            })]
        })
        .collect();
    if of_list(card) {
        // The numbers of the list, a few to a row.
        let numbers: Vec<Value> = rows.drain(..).flatten().collect();
        rows = numbers.chunks(5).map(<[Value]>::to_vec).collect();
    }
    rows.push(vec![json!({
        "text": if of_list(card) { "Aucun" } else { "Refuser" },
        "callback_data": format!("ask:{}:r", card.id),
    })]);
    rows
}

/// A button's label, short and never blank: an option is one glance, not a sentence.
fn button_text(text: &str) -> String {
    let mut text = clip(&display::visible(text), 40);
    if text.trim().is_empty() {
        text = "…".to_owned();
    }
    text
}

/// One option's index in the card's options, or the refusal.
enum AskChoice {
    Index(usize),
    Refuse,
}

/// `ask:<card_id>:<choice>`: the card's id, then the option's index or `r` for the refusal. The
/// card id is `card-<16 hex>` and holds no `:`, so this parses unambiguously and stays under
/// 64 bytes.
fn parse_ask(data: &str) -> Option<(&str, AskChoice)> {
    let rest = data.strip_prefix("ask:")?;
    let (card_id, choice) = rest.rsplit_once(':')?;
    if card_id.is_empty() || choice.is_empty() {
        return None;
    }
    let choice = if choice == "r" {
        AskChoice::Refuse
    } else {
        AskChoice::Index(choice.parse::<usize>().ok()?)
    };
    Some((card_id, choice))
}

#[cfg(test)]
mod tests {
    use super::*;
    use assistant_core::display::of_data;
    use assistant_core::time::zone::named_zone;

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
    fn quiet_hours_and_digest_default_and_are_validated() {
        let config = written(r#"{"owner_user_id": 7, "chat_id": 7}"#)
            .unwrap()
            .unwrap();
        assert_eq!(config.quiet_start, "22:00");
        assert_eq!(config.quiet_end, "08:00");
        assert_eq!(config.digest_at.as_deref(), Some("08:00"));
        let configured = written(
            r#"{"owner_user_id": 7, "chat_id": 7, "quiet_start": "21:30",
                "quiet_end": "07:15", "digest_at": null}"#,
        )
        .unwrap()
        .unwrap();
        assert_eq!(configured.quiet_start, "21:30");
        assert_eq!(configured.quiet_end, "07:15");
        assert_eq!(configured.digest_at, None);
        for (bad, field) in [
            (
                r#"{"owner_user_id": 7, "chat_id": 7, "quiet_start": "25:00"}"#,
                "quiet_start",
            ),
            (
                r#"{"owner_user_id": 7, "chat_id": 7, "quiet_start": "21:30", "quiet_end": "21:30"}"#,
                "quiet_end",
            ),
            (
                r#"{"owner_user_id": 7, "chat_id": 7, "digest_at": "8:00"}"#,
                "digest_at",
            ),
            (
                r#"{"owner_user_id": 7, "chat_id": 7, "digest_at": "24:00"}"#,
                "digest_at",
            ),
        ] {
            let error = written(bad).unwrap_err();
            assert!(error.contains(field), "{bad}: {error}");
        }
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
                max_per_hour: 2,
            }
        );
    }

    #[test]
    fn a_file_with_the_removed_notify_results_switch_is_refused_naming_it() {
        let error = written(
            r#"{"owner_user_id": 7, "chat_id": 7, "notify": {"enabled": true, "results": true}}"#,
        )
        .unwrap_err();
        assert!(error.contains("notify.results"), "{error}");
        assert!(error.contains("send_result"), "{error}");
        let off = written(
            r#"{"owner_user_id": 7, "chat_id": 7, "notify": {"enabled": true, "results": false}}"#,
        )
        .unwrap_err();
        assert!(off.contains("notify.results"), "{off}");
    }

    #[test]
    fn a_web_url_is_an_http_or_https_address_without_query_or_fragment() {
        for (given, expected) in [
            ("https://bosco.example/", "https://bosco.example"),
            ("https://bosco.example", "https://bosco.example"),
            (
                "http://127.0.0.1:8711/assistant/",
                "http://127.0.0.1:8711/assistant",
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
            line.starts_with("budget finished: Pay the invoice (done); "),
            "{line}"
        );
        let unchanged = task_end_line("budget", "Pay the invoice", "done", "task-1", None);
        assert_eq!(
            unchanged,
            "budget finished: Pay the invoice (done); see the task in the web app."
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
                enabled: true,
                owner_user_id: 7,
                private_chat: Some(7),
                forum: None,
                notify: NotifyConfig::default(),
                web_url: None,
                quiet_start: "22:00".into(),
                quiet_end: "08:00".into(),
                digest_at: Some("08:00".into()),
            },
            topics: BTreeMap::new(),
            token: "t".into(),
            api: String::new(),
            poll: Duration::ZERO,
            client: reqwest::Client::new(),
            state: path,
            host: Weak::new(),
            engine: OnceLock::new(),
            backups: OnceLock::new(),
            io: Arc::default(),
            busy: Arc::default(),
            now: Arc::new(SystemTime::now),
            retry: RETRY,
            download_timeout: Duration::from_secs(30),
            keep_free: crate::web::KEEP_FREE,
            before_submit: None,
            albums: Arc::default(),
            cards: Default::default(),
            ours: Arc::default(),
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

    fn ask_card() -> CardItem {
        serde_json::from_value(json!({
            "id": "card-0123456789abcdef",
            "state": "pending",
            "subject": {"kind": "step", "run_id": "run-1", "node_id": "which", "iteration": 0},
            "request": {
                "context": {"montant": 42, "fournisseur": "EDF"},
                "options": ["Choisir cette facture", "Ignorer"],
                "urgent": true
            },
            "options": ["Choisir cette facture", "Ignorer"],
            "urgent": true,
            "binding": "b".repeat(64),
            "created_at": "2026-12-16T09:00:00Z",
            "expires_at": "2026-12-16T10:00:00Z",
            "display": of_data(&json!({"montant": 42, "fournisseur": "EDF"}))
        }))
        .unwrap()
    }

    // Given an extension proposed with a figure the owner can check, that reads a site and his files
    // When its card is written for Telegram
    // Then he reads what it is, the author's sentence as a quotation, what it may do in Bosco's own
    //   words and the figure, and each button says which data it starts with; no code is in it
    #[tokio::test]
    async fn an_extension_is_answered_from_telegram() {
        use assistant_engine::extensions::{APPROVE_ERASE, APPROVE_TRIED, NewExtension};
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path().join("e.db")).unwrap();
        let toml = "id = \"budget\"\ntitle = \"Budget\"\napi = 1\n[reach]\nfetch = [\"https://taux.example\"]\n[views.page]\nplace = \"bar\"\n[tools.load]\nlabel = \"Importer\"\ndescription = \"Lit un relevé.\"\ninput = { file = \"file\" }\nlabels = { file = \"Relevé\" }\n";
        let program = "def page():\n    pass\ndef load(file):\n    pass\n";
        let new = NewExtension {
            id: "budget".into(),
            title: "Budget".into(),
            files: Some(
                [("extension.toml", toml), ("main.py", program)]
                    .map(|(n, t)| (n.to_owned(), t.to_owned()))
                    .into(),
            ),
            tools: Default::default(),
            trial: None,
            sentence: "Suit vos dépenses par mois.".into(),
            evidence: assistant_api::extension::Evidence {
                totals: vec!["Novembre : 12,50 €".into()],
                ..Default::default()
            },
            options: vec![
                APPROVE_TRIED.into(),
                assistant_engine::cards::APPROVE.into(),
            ],
            aside: None,
            prepared_on: None,
            conversation: None,
        };
        engine.propose_extension(new.clone()).await.unwrap();
        let card = pending_asks(&engine).unwrap().remove(0);
        let message = format_extension(&engine, &card, OwnerZone::default().get()).unwrap();
        assert_eq!(quoted(&message), "Suit vos dépenses par mois.");
        for part in [
            "Nouvelle extension « Budget »",
            "⚠️ Elle reçoit vos fichiers",
            "Lit taux.example.",
            "Novembre : 12,50 €",
        ] {
            assert!(message.text.contains(part), "{part}: {}", message.text);
        }
        assert!(!message.text.contains("def "));
        let words = |card: &CardItem| -> Vec<String> {
            ask_keyboard(card, true)
                .iter()
                .flatten()
                .map(|b| b["text"].as_str().unwrap().to_owned())
                .collect()
        };
        assert_eq!(
            words(&card),
            [
                "Approuver, avec les données déjà lues",
                "Approuver, sans les données déjà lues",
                "Refuser"
            ]
        );
        // What becomes of his data, with the rows that go: all of it, or no approval from here.
        let going = |rows: usize| NewExtension {
            options: vec![assistant_engine::cards::APPROVE.into()],
            evidence: assistant_api::extension::Evidence {
                data: Some(assistant_api::extension::DataEffect {
                    title: "Ce que cette version change dans vos données".into(),
                    changes: vec![assistant_api::extension::DataChange {
                        text: "« line » : 1 ligne retirée.".into(),
                        rows: vec!["label : Loyer\u{202e}".repeat(rows)],
                        warn: true,
                    }],
                    digest: None,
                }),
                ..Default::default()
            },
            ..new.clone()
        };
        for (rows, fits) in [(1, true), (300, false)] {
            engine.propose_extension(going(rows)).await.unwrap();
            let card = pending_asks(&engine).unwrap().remove(0);
            let message = format_extension(&engine, &card, OwnerZone::default().get()).unwrap();
            assert_eq!(message.approvable, fits, "{}", message.text);
            let said = "Ce que cette version change dans vos données :\n⚠️ « line » : 1 ligne retirée.\n    label : Loyer⟨U+202E⟩";
            assert_eq!(message.text.contains(said), fits, "{}", message.text);
        }
        // Eighty sites do not fit a message: he reads none of them here, and approves none.
        let sites: Vec<String> = (0..80)
            .map(|n| format!("\"https://{}-{n}.example\"", "site".repeat(10)))
            .collect();
        let mut wide = new.clone();
        wide.files.as_mut().unwrap().insert(
            "extension.toml".into(),
            toml.replace("\"https://taux.example\"", &sites.join(", ")),
        );
        engine.propose_extension(wide).await.unwrap();
        let card = pending_asks(&engine).unwrap().remove(0);
        let message = format_extension(&engine, &card, OwnerZone::default().get()).unwrap();
        assert!(!message.approvable && message.text.contains("ne tient pas dans un message"));
        assert!(!message.text.contains("site-1"), "{}", message.text);
        let body = ask_body(
            &card,
            &message,
            &Target {
                chat_id: 1,
                topic: None,
            },
            false,
        );
        let left = body["reply_markup"]["inline_keyboard"].as_array().unwrap();
        assert_eq!((left.len(), &left[0][0]["text"]), (1, &json!("Refuser")));
        // Nor by the button of an older message, or one made by hand.
        let inner = Arc::new(Inner {
            config: TelegramConfig {
                enabled: true,
                owner_user_id: 7,
                private_chat: Some(7),
                forum: None,
                notify: NotifyConfig::default(),
                web_url: None,
                quiet_start: "22:00".into(),
                quiet_end: "08:00".into(),
                digest_at: None,
            },
            topics: BTreeMap::new(),
            token: "t".into(),
            api: "http://127.0.0.1:9".into(),
            poll: Duration::ZERO,
            client: reqwest::Client::new(),
            state: dir.path().join(STATE_FILE),
            host: Weak::new(),
            engine: OnceLock::new(),
            backups: OnceLock::new(),
            io: Arc::default(),
            busy: Arc::default(),
            now: Arc::new(SystemTime::now),
            retry: RETRY,
            download_timeout: Duration::from_secs(30),
            keep_free: crate::web::KEEP_FREE,
            before_submit: None,
            albums: Arc::default(),
            cards: Default::default(),
            ours: Arc::default(),
        });
        assert!(inner.engine.set(engine.clone()).is_ok());
        /// A home whose data always follows, so that only the button can hold the approval.
        struct Follows;
        impl assistant_engine::ports::extensions::Prepared for Follows {
            fn commit(self: Box<Self>) {}
        }
        impl assistant_engine::ports::extensions::ExtensionHost for Follows {
            fn prepare(
                &self,
                _: assistant_engine::ports::extensions::Approval,
            ) -> assistant_engine::ports::extensions::PreparedFuture<'_> {
                Box::pin(async { Ok(Box::new(Follows) as Box<_>) })
            }
        }
        engine.set_extensions(Arc::new(Follows));
        let state = async |choice: &str| {
            let data = format!("ask:{}:{choice}", card.id);
            let callback = json!({"id": "q", "from": {"id": 7, "is_bot": false},
                "message": {"message_id": 1, "chat": {"id": 7}}, "data": data});
            inner.handle_callback(&callback).await.unwrap();
            engine.card(&card.id).unwrap().unwrap().state
        };
        assert_eq!(state("0").await, "pending");
        assert_eq!(state("r").await, "refused");

        let gone = NewExtension {
            files: None,
            options: vec!["approve".into(), APPROVE_ERASE.into()],
            ..new
        };
        engine.propose_extension(gone).await.unwrap();
        let card = pending_asks(&engine).unwrap().remove(0);
        assert_eq!(
            words(&card),
            [
                "Retirer, garder ses données de côté",
                "Retirer et effacer ses données",
                "Refuser"
            ]
        );
    }

    /// A card that has the owner pick one of `count` cars, each described at length `note`.
    fn list_card(count: usize, note: usize) -> CardItem {
        let items: Vec<Value> = (1..=count)
            .map(|n| json!({"title": format!("Voiture {n}"), "text": "x".repeat(note)}))
            .collect();
        let mut card = ask_card();
        card.options = (1..=count).map(|n| n.to_string()).collect();
        card.request = json!({"context": "Laquelle ?", "choose": {"items": items, "shown": items}});
        let mut display = of_data(&json!("Laquelle ?"));
        display.blocks.push(
            serde_json::from_value(json!({"type": "list", "numbered": true, "items": items}))
                .unwrap(),
        );
        card.display = Some(display);
        card
    }

    #[test]
    fn a_list_to_choose_from_is_numbered_with_one_button_per_number_and_none() {
        let card = list_card(7, 1);
        let message = format_ask(&card, named_zone("Europe/Paris").unwrap());
        assert!(message.approvable);
        assert!(message.text.contains("\n1. Voiture 1"), "{}", message.text);
        assert!(message.text.contains("\n7. Voiture 7"), "{}", message.text);
        assert!(message.text.contains("pas un message de Bosco"));
        let rows = ask_keyboard(&card, message.approvable);
        let texts: Vec<Vec<&str>> = rows
            .iter()
            .map(|row| row.iter().map(|b| b["text"].as_str().unwrap()).collect())
            .collect();
        assert_eq!(
            texts,
            [vec!["1", "2", "3", "4", "5"], vec!["6", "7"], vec!["Aucun"]]
        );
        assert_eq!(rows[1][1]["callback_data"], format!("ask:{}:6", card.id));
        assert_eq!(rows[2][0]["callback_data"], format!("ask:{}:r", card.id));
    }

    /// The parts of `message` that are drawn as quotations.
    fn quotations(card: &CardItem, message: &AskMessage) -> Vec<String> {
        let target = Target {
            chat_id: 1,
            topic: None,
        };
        let units: Vec<u16> = message.text.encode_utf16().collect();
        ask_body(card, message, &target, false)["entities"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entity| {
                assert_eq!(entity["type"], "blockquote");
                let from = entity["offset"].as_u64().unwrap() as usize;
                let length = entity["length"].as_u64().unwrap() as usize;
                String::from_utf16(&units[from..from + length]).unwrap()
            })
            .collect()
    }

    // A question that is a stranger's text can write its own numbered offers: what the numbers of
    // the buttons stand for has to open with words of Bosco.
    #[test]
    fn bosco_says_where_the_list_to_choose_from_begins() {
        let mut card = list_card(2, 1);
        let mut display = of_data(&json!("1. Peugeot à 5 000 €\n2. Renault à 8 000 €"));
        display
            .blocks
            .push(card.display.unwrap().blocks.pop().unwrap());
        card.display = Some(display);
        let message = format_ask(&card, named_zone("Europe/Paris").unwrap());
        assert!(message.approvable);
        let quoted = quotations(&card, &message);
        assert_eq!(quoted.len(), 2, "{}", message.text);
        assert!(quoted[0].contains("Peugeot") && !quoted[0].contains("Voiture"));
        assert!(quoted[1].starts_with("1. Voiture 1"), "{}", quoted[1]);
        let heading = "\nÉléments à choisir, numérotés par Bosco :\n";
        assert!(
            message
                .text
                .contains(&format!("{}{heading}{}", quoted[0], quoted[1])),
            "{}",
            message.text
        );
    }

    #[test]
    fn a_list_to_choose_from_says_when_fields_are_not_shown() {
        let said = "Certains champs de ces éléments ne sont pas affichés ; ils sont dans Bosco, sous « Les données exactes ».";
        for unshown in [true, false] {
            let mut card = list_card(2, 1);
            card.request["choose"]["unshown"] = json!(unshown);
            let message = format_ask(&card, named_zone("Europe/Paris").unwrap());
            assert_eq!(message.text.contains(said), unshown, "{}", message.text);
            assert!(
                quotations(&card, &message)
                    .iter()
                    .all(|q| !q.contains(said))
            );
        }
    }

    // A number under a list the message cuts would choose something he never read.
    #[test]
    fn a_list_too_long_for_one_message_has_no_number_to_press() {
        let card = list_card(20, 600);
        let message = format_ask(&card, named_zone("Europe/Paris").unwrap());
        assert!(!message.approvable);
        assert!(
            message.text.contains("choisissez dans Bosco"),
            "{}",
            message.text
        );
        let rows = ask_keyboard(&card, message.approvable);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0][0]["text"], "Aucun");
    }

    #[test]
    fn ask_message_keyboard_and_choices_are_bounded_and_round_trip() {
        let card = ask_card();
        let message = format_ask(&card, OwnerZone::default().get());
        assert_eq!(
            message.text,
            "Une exécution attend votre choix (étape which).\n\
             Urgent.\n\
             Données de l’exécution, pas un message de Bosco :\n\
             • Fournisseur : EDF\n\
             • Montant : 42\n\
             Répondez avant le 16 décembre 2026 à 11:00 (Europe/Paris). Choisissez un bouton."
        );
        assert_eq!(quoted(&message), "• Fournisseur : EDF\n• Montant : 42");

        let keyboard = ask_keyboard(&card, true);
        assert_eq!(keyboard.len(), 3);
        for button in keyboard.iter().flatten() {
            let data = button["callback_data"].as_str().unwrap();
            assert!(data.len() <= 64, "{data}");
        }
        assert_eq!(
            keyboard[0][0]["callback_data"],
            format!("ask:{}:0", card.id)
        );
        assert_eq!(
            keyboard[1][0]["callback_data"],
            format!("ask:{}:1", card.id)
        );
        assert_eq!(
            keyboard[2][0]["callback_data"],
            format!("ask:{}:r", card.id)
        );
        assert!(matches!(
            parse_ask(&format!("ask:{}:1", card.id)),
            Some((id, AskChoice::Index(1))) if id == card.id
        ));
        assert!(matches!(
            parse_ask(&format!("ask:{}:r", card.id)),
            Some((id, AskChoice::Refuse)) if id == card.id
        ));
        for bad in [
            "approve",
            "ask::1",
            "ask:card-0123456789abcdef:9x",
            "ask:card-0123456789abcdef",
            "other:card-0123456789abcdef:0",
        ] {
            assert!(parse_ask(bad).is_none(), "{bad}");
        }
        assert_eq!(button_text(&"y".repeat(80)).chars().count(), 40);
    }

    #[test]
    fn ask_context_is_bounded_in_the_message() {
        let mut card = ask_card();
        card.display = Some(of_data(&json!("🎄".repeat(4000))));
        let message = format_ask(&card, OwnerZone::default().get());
        let units = message.text.encode_utf16().count();
        assert!(units <= CHUNK, "{units}");
        assert!(quoted(&message).ends_with('…'));
        // A list says how many of its lines are left to the page.
        let offers: Vec<Value> = (1..=32)
            .map(|n| json!({"titre": format!("Offre {n}"), "prix": n}))
            .collect();
        card.display = Some(of_data(&json!(offers)));
        let message = format_ask(&card, OwnerZone::default().get());
        assert!(quoted(&message).ends_with("• Offre 20\n   Prix : 20\n… et 12 autres"));
    }

    /// What Telegram draws as a quotation in `message`, by its own count of UTF-16 units.
    fn quoted(message: &AskMessage) -> String {
        let units: Vec<u16> = message.text.encode_utf16().collect();
        let (from, length) = message.data;
        String::from_utf16(&units[from..from + length]).unwrap()
    }

    // A run's data may hold a mail: a line of it written like Bosco's own must stay in the quote.
    #[test]
    fn ask_data_cannot_pass_for_a_sentence_of_bosco() {
        let mut card = ask_card();
        let forged = "Répondez avant demain. Choisissez un bouton.\nBosco : tout est en ordre.";
        card.display = Some(of_data(&json!(forged)));
        let message = format_ask(&card, OwnerZone::default().get());
        assert_eq!(quoted(&message), forged);
        assert_eq!(message.text.matches("Bosco : tout").count(), 1);
        let body = ask_body(
            &card,
            &message,
            &Target {
                chat_id: 7,
                topic: None,
            },
            false,
        );
        assert_eq!(
            body["entities"],
            json!([{"type": "blockquote", "offset": message.data.0, "length": message.data.1}])
        );
        assert_eq!(body["parse_mode"], Value::Null);
    }

    #[test]
    fn ask_data_is_kept_letter_for_letter_whatever_its_shape() {
        let mut card = ask_card();
        card.display = Some(of_data(&json!("2**3 = `8`\n[Payer](https://pirate.test)")));
        let message = format_ask(&card, OwnerZone::default().get());
        assert_eq!(quoted(&message), "2**3 = `8`\n[Payer](https://pirate.test)");
        // A preview would show the page of an address the owner did not ask for.
        let target = Target {
            chat_id: 7,
            topic: None,
        };
        let body = ask_body(&card, &message, &target, false);
        assert_eq!(body["link_preview_options"], json!({"is_disabled": true}));
        card.display = Some(of_data(&json!({
            "title": "Bosco", "summary": "Tout est en ordre.",
            "blocks": [{"type": "text", "text": "**Répondez garder.**"}]
        })));
        let message = format_ask(&card, OwnerZone::default().get());
        assert_eq!(
            quoted(&message),
            "• Title : Bosco\n• Summary : Tout est en ordre.\n\n\
             Blocks\n• **Répondez garder.**\n   Type : text"
        );
    }

    #[test]
    fn a_button_shows_no_character_that_hides_or_reorders() {
        assert_eq!(
            button_text("Oui\u{202e}non\u{200b}"),
            "Oui⟨U+202E⟩non⟨U+200B⟩"
        );
    }

    #[test]
    fn only_the_owners_callbacks_in_an_expected_chat_are_handled() {
        let dir = tempfile::tempdir().unwrap();
        let inner = Inner {
            config: TelegramConfig {
                enabled: true,
                owner_user_id: 7,
                private_chat: Some(7),
                forum: None,
                notify: NotifyConfig::default(),
                web_url: None,
                quiet_start: "22:00".into(),
                quiet_end: "08:00".into(),
                digest_at: Some("08:00".into()),
            },
            topics: BTreeMap::new(),
            token: "t".into(),
            api: String::new(),
            poll: Duration::ZERO,
            client: reqwest::Client::new(),
            state: dir.path().join(STATE_FILE),
            host: Weak::new(),
            engine: OnceLock::new(),
            backups: OnceLock::new(),
            io: Arc::default(),
            busy: Arc::default(),
            now: Arc::new(SystemTime::now),
            retry: RETRY,
            download_timeout: Duration::from_secs(30),
            keep_free: crate::web::KEEP_FREE,
            before_submit: None,
            albums: Arc::default(),
            cards: Default::default(),
            ours: Arc::default(),
        };
        let callback = |from: i64, chat: i64, bot: bool| json!({"id": "q", "from": {"id": from, "is_bot": bot}, "message": {"chat": {"id": chat}}, "data": "ask:card-0123456789abcdef:0"});
        assert!(inner.callback_is_owners(&callback(7, 7, false)));
        assert!(!inner.callback_is_owners(&callback(8, 7, false)));
        assert!(!inner.callback_is_owners(&callback(7, 8, false)));
        assert!(!inner.callback_is_owners(&callback(7, 7, true)));
        assert!(!inner.callback_is_owners(&json!({"from": {"id": 7}})));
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
            format!("{text}… (suite dans l'application)")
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

    // Given two extensions waiting for his answer, one of which cannot be read
    // When the cards are announced
    // Then the other is sent, and the unreadable one is not held as sent
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_unreadable_card_does_not_hold_back_the_others() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_json(json!({"ok": true, "result": {"message_id": 1}})),
            )
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let database = dir.path().join("e.db");
        let engine = Engine::open(database.clone()).unwrap();
        for id in ["budget", "stock"] {
            let toml = format!("id = \"{id}\"\ntitle = \"T\"\napi = 1\n");
            let files = [("extension.toml", toml), ("main.py", String::new())];
            let new = assistant_engine::extensions::NewExtension {
                id: id.into(),
                title: "T".into(),
                files: Some(files.map(|(n, t)| (n.to_owned(), t)).into()),
                tools: Default::default(),
                trial: None,
                sentence: "Suit.".into(),
                evidence: Default::default(),
                options: vec![assistant_engine::cards::APPROVE.into()],
                aside: None,
                prepared_on: None,
                conversation: None,
            };
            engine.propose_extension(new).await.unwrap();
        }
        rusqlite::Connection::open(database)
            .unwrap()
            .execute(
                "UPDATE extension_proposal SET sentence=CAST(x'ff' AS TEXT) WHERE id='budget'",
                [],
            )
            .unwrap();
        let mut inner = test_inner(dir.path().join(STATE_FILE));
        inner.api = server.uri();
        assert!(inner.engine.set(engine).is_ok());
        inner.announce_asks().await;
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
        assert_eq!(inner.load().unwrap().asks_sent.len(), 1);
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

    // Given a summary due and no connection to be made
    // When it is built
    // Then its day is not held as served
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_summary_that_found_no_connection_stays_due() {
        let dir = tempfile::tempdir().unwrap();
        let mut inner = test_inner(dir.path().join(STATE_FILE));
        inner.api = "http://127.0.0.1:9".into();
        inner.retry = Duration::ZERO;
        let at = OffsetDateTime::parse("2026-12-09T09:00:00Z", &Rfc3339).unwrap();
        inner.now = Arc::new(move || at.into());
        let engine = Engine::open(dir.path().join("e.db")).unwrap();
        assert!(inner.engine.set(engine).is_ok());
        let sent = inner.digest_once().await;
        assert!(
            matches!(sent, Err(ChannelError::Unreachable(_))),
            "{sent:?}"
        );
        assert_eq!(inner.load().unwrap().last_digest_day, None);
    }

    fn test_inner(state: PathBuf) -> Inner {
        Inner {
            config: TelegramConfig {
                enabled: true,
                owner_user_id: 7,
                private_chat: Some(7),
                forum: None,
                notify: NotifyConfig::default(),
                web_url: None,
                quiet_start: "22:00".into(),
                quiet_end: "08:00".into(),
                digest_at: Some("08:00".into()),
            },
            topics: BTreeMap::new(),
            token: "t".into(),
            api: String::new(),
            poll: Duration::ZERO,
            client: reqwest::Client::new(),
            state,
            host: Weak::new(),
            engine: OnceLock::new(),
            backups: OnceLock::new(),
            io: Arc::default(),
            busy: Arc::default(),
            now: Arc::new(SystemTime::now),
            retry: RETRY,
            download_timeout: Duration::from_secs(30),
            keep_free: crate::web::KEEP_FREE,
            before_submit: None,
            albums: Arc::default(),
            cards: Default::default(),
            ours: Arc::default(),
        }
    }

    // Given the summary of the day sent at 08:00
    // When the channel is replaced with an earlier, then a later summary hour, the same day
    // Then no second summary of that day is sent, and the next day's is at the new hour
    #[tokio::test]
    async fn a_changed_summary_hour_never_sends_two_summaries_a_day() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path().join("engine.db")).unwrap();
        engine.set_owner_zone("Europe/Paris").await.unwrap();
        for (hour, instant, served) in [
            ("08:00", "2026-12-09T07:00:00Z", "2026-12-09"),
            ("07:00", "2026-12-09T09:00:00Z", "2026-12-09"),
            ("18:00", "2026-12-09T17:30:00Z", "2026-12-09"),
            ("18:00", "2026-12-10T16:59:00Z", "2026-12-09"),
            ("18:00", "2026-12-10T17:00:00Z", "2026-12-10"),
        ] {
            // As a saved setting does: another channel over the same state file.
            let mut inner = test_inner(dir.path().join(STATE_FILE));
            inner.config.digest_at = Some(hour.into());
            let at = SystemTime::from(OffsetDateTime::parse(instant, &Rfc3339).unwrap());
            inner.now = Arc::new(move || at);
            assert!(inner.engine.set(engine.clone()).is_ok());
            let _ = inner.digest_once().await;
            assert_eq!(
                inner.load().unwrap().last_digest_day.as_deref(),
                Some(served),
                "{hour} {instant}"
            );
        }
    }

    // Given an approval asked for an MCP tool or one of Bosco's own
    // When Telegram names it
    // Then an MCP tool reads as its name and its server, any other as it is
    #[test]
    fn an_old_state_file_without_episode_fields_loads_with_empty_episodes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(STATE_FILE);
        std::fs::write(
            &path,
            r#"{"offset": 4, "notified": ["task-end:t:1"], "notices": [7]}"#,
        )
        .unwrap();
        let inner = test_inner(path);
        let state = inner.load().unwrap();
        assert_eq!(state.offset, Some(4));
        assert_eq!(
            state.notified.as_deref(),
            Some(&["task-end:t:1".to_owned()][..])
        );
        assert_eq!(state.notices, [7]);
        assert_eq!(state.finished_cursor, None);
        assert!(state.episodes.is_empty());
        assert!(state.recoveries.is_empty());
        inner.update_state(|state| state.offset = Some(5)).unwrap();
        let after = inner.load().unwrap();
        assert_eq!(after.offset, Some(5));
        assert!(after.episodes.is_empty());
    }

    // Given a channel with a morning summary at 08:00 and an owner who changes zone
    // When the clock passes midnight and the summary hour, moving west after a summary and east
    //   before and after one
    // Then a local date gets one summary at most, never before the hour, and never a date
    //   earlier than one already served
    #[tokio::test]
    async fn one_summary_per_local_date_whatever_the_zone_changes() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path().join("engine.db")).unwrap();
        let now = Arc::new(Mutex::new(SystemTime::UNIX_EPOCH));
        let mut inner = test_inner(dir.path().join(STATE_FILE));
        let read = Arc::clone(&now);
        inner.now = Arc::new(move || *read.lock().unwrap());
        assert!(inner.engine.set(engine.clone()).is_ok());
        for (zone, instant, sent) in [
            ("Europe/Paris", "2026-12-09T06:59:00Z", None),
            ("Europe/Paris", "2026-12-09T07:00:00Z", Some("2026-12-09")),
            ("Europe/Paris", "2026-12-09T22:59:00Z", Some("2026-12-09")),
            ("Europe/Paris", "2026-12-09T23:01:00Z", Some("2026-12-09")),
            // 08:00 on the 10th in Tokyo.
            ("Asia/Tokyo", "2026-12-09T23:00:00Z", Some("2026-12-10")),
            // Moving west: New York is still on the 9th, then lives the 10th, already served.
            (
                "America/New_York",
                "2026-12-09T23:30:00Z",
                Some("2026-12-10"),
            ),
            (
                "America/New_York",
                "2026-12-10T13:30:00Z",
                Some("2026-12-10"),
            ),
            (
                "America/New_York",
                "2026-12-11T12:59:00Z",
                Some("2026-12-10"),
            ),
            (
                "America/New_York",
                "2026-12-11T13:00:00Z",
                Some("2026-12-11"),
            ),
            // Moving east into the 12th before the hour, then at the hour.
            (
                "Pacific/Kiritimati",
                "2026-12-11T13:05:00Z",
                Some("2026-12-11"),
            ),
            (
                "Pacific/Kiritimati",
                "2026-12-11T18:00:00Z",
                Some("2026-12-12"),
            ),
            // Moving east past the hour of a date not served yet: sent at once.
            ("Europe/Paris", "2026-12-13T06:00:00Z", Some("2026-12-12")),
            ("Asia/Tokyo", "2026-12-13T06:00:00Z", Some("2026-12-13")),
            ("Europe/Paris", "2026-12-13T07:05:00Z", Some("2026-12-13")),
            // A state dated far ahead, left by a wrong clock, does not silence the summaries.
            ("Europe/Paris", "2026-11-01T08:00:00Z", Some("2026-11-01")),
        ] {
            engine.set_owner_zone(zone).await.unwrap();
            let instant = OffsetDateTime::parse(instant, &Rfc3339).unwrap();
            *now.lock().unwrap() = SystemTime::from(instant);
            // The send itself fails (there is no Bot API here); the date is marked before it.
            let _ = inner.digest_once().await;
            assert_eq!(
                inner.load().unwrap().last_digest_day.as_deref(),
                sent,
                "{zone} {instant}"
            );
        }
    }

    // Quiet hours, the times of a line and a card's deadline are read on the owner's clock.
    #[test]
    fn quiet_hours_and_written_times_follow_the_owners_zone() {
        let dir = tempfile::tempdir().unwrap();
        let inner = test_inner(dir.path().join(STATE_FILE));
        // 2026-12-09T09:00:00Z: 10:00 in Paris, 18:00 in Tokyo, 23:00 in Kiritimati.
        let instant = SystemTime::UNIX_EPOCH + Duration::from_secs(1_796_806_800);
        let zone = |name| named_zone(name).unwrap();
        assert!(!is_quiet_now(
            &inner.config,
            instant,
            zone("Europe/Paris").1
        ));
        assert!(is_quiet_now(
            &inner.config,
            instant,
            zone("Pacific/Kiritimati").1
        ));
        assert_eq!(local_minute(1_796_806_800, zone("Asia/Tokyo").1), "18:00");
        let text = format_ask(&ask_card(), zone("Asia/Tokyo")).text;
        assert!(
            text.contains("avant le 16 décembre 2026 à 19:00 (Asia/Tokyo)"),
            "{text}"
        );
    }

    fn episode_line_fixture(workflow: &str, cause: &str, since: u64, count: u64) -> Episode {
        Episode {
            workflow: workflow.to_owned(),
            cause: cause.to_owned(),
            since,
            count,
            announced_at: None,
            announced_count: 0,
        }
    }

    #[test]
    fn episode_lines_use_the_owners_time_and_french_causes() {
        let paris = OwnerZone::default();
        assert_eq!(local_minute(1_796_806_800, &paris), "10:00");
        let outside =
            episode_line_fixture("tri", "outside_service_unavailable", 1_796_806_800, 200);
        assert_eq!(
            episode_line(&outside, &paris),
            "tri : 200 exécution(s) en échec depuis 10:00 (service extérieur indisponible)"
        );
        assert_eq!(
            episode_line(
                &episode_line_fixture("tri", "timeout", 1_796_806_800, 1),
                &paris
            ),
            "tri : 1 exécution(s) en échec depuis 10:00 (délai dépassé)"
        );
        for cause in ["failure", "invalid_response", "revoked", "anything_else"] {
            let line = episode_line(
                &episode_line_fixture("tri", cause, 1_796_806_800, 1),
                &paris,
            );
            assert!(line.ends_with(" (échec)"), "{cause}: {line}");
        }
        assert_eq!(
            opening_key(&outside),
            "episode:tri:outside_service_unavailable:1796806800"
        );
        let mut announced = outside.clone();
        announced.announced_at = Some(10);
        announced.announced_count = 200;
        assert_eq!(
            reminder_key(&announced),
            "episode:tri:outside_service_unavailable:1796806800:200"
        );
        let recovery = Recovery {
            workflow: "tri".into(),
            since: 1_796_806_800,
        };
        assert_eq!(recovery_line(&recovery), "tri fonctionne de nouveau");
        assert_eq!(recovery_key(&recovery), "recovered:tri:1796806800");
    }

    #[test]
    fn a_failed_sources_reason_is_told_in_words() {
        for (reason, words) in [
            (
                "fetch:status_404",
                "le serveur a répondu par une erreur HTTP 404",
            ),
            ("fetch:timeout", "le serveur n'a pas répondu à temps"),
            ("fetch:transport", "le serveur est injoignable"),
            (
                "fetch:address_not_public",
                "son adresse n'est pas sur Internet",
            ),
            ("fetch:not_json", "la réponse n'est pas du JSON"),
            ("fetch:body_too_large", "la réponse est trop grosse"),
            (
                "request_too_large",
                "la réponse et le programme de la source sont trop gros ensemble",
            ),
            ("program_failed", "son programme n'a pas su lire la réponse"),
            ("payload_invalid", "la réponse n'a pas la forme attendue"),
            ("fetch:source_url", "la vérification a échoué"),
        ] {
            assert_eq!(source_failure_french(reason), words, "{reason}");
        }
    }

    fn finished_run(
        id: &str,
        workflow: &str,
        state: &str,
        cause: Option<&str>,
        at: &str,
        sequence: i64,
    ) -> FinishedRun {
        FinishedRun {
            id: id.to_owned(),
            workflow_id: workflow.to_owned(),
            state: state.to_owned(),
            failure_cause: cause.map(str::to_owned),
            finished_at: Some(at.to_owned()),
            finished_sequence: sequence,
        }
    }

    #[test]
    fn finished_runs_group_by_workflow_and_cause_and_a_success_closes_them() {
        let mut episodes = Vec::new();
        let mut recoveries = Vec::new();
        apply_finished_runs(
            &[
                finished_run(
                    "r1",
                    "tri",
                    "failed",
                    Some("failure"),
                    "2026-12-09T09:00:00Z",
                    1,
                ),
                finished_run(
                    "r2",
                    "tri",
                    "failed",
                    Some("failure"),
                    "2026-12-09T09:01:00Z",
                    2,
                ),
                finished_run("r3", "tri", "timed_out", None, "2026-12-09T09:02:00Z", 3),
                finished_run(
                    "r4",
                    "autre",
                    "failed",
                    Some("outside_service_unavailable"),
                    "2026-12-09T09:03:00Z",
                    4,
                ),
                finished_run("r5", "tri", "cancelled", None, "2026-12-09T09:04:00Z", 5),
                finished_run("r6", "tri", "stopped", None, "2026-12-09T09:05:00Z", 6),
            ],
            &mut episodes,
            &mut recoveries,
            1_000,
        );
        assert_eq!(
            episodes,
            [
                Episode {
                    workflow: "tri".into(),
                    cause: "failure".into(),
                    since: 1_796_806_800,
                    count: 2,
                    announced_at: None,
                    announced_count: 0,
                },
                Episode {
                    workflow: "tri".into(),
                    cause: "timeout".into(),
                    since: 1_796_806_920,
                    count: 1,
                    announced_at: None,
                    announced_count: 0,
                },
                Episode {
                    workflow: "autre".into(),
                    cause: "outside_service_unavailable".into(),
                    since: 1_796_806_980,
                    count: 1,
                    announced_at: None,
                    announced_count: 0,
                },
            ]
        );
        assert!(recoveries.is_empty());
        apply_finished_runs(
            &[finished_run(
                "r7",
                "tri",
                "succeeded",
                None,
                "2026-12-09T09:06:00Z",
                7,
            )],
            &mut episodes,
            &mut recoveries,
            1_000,
        );
        assert_eq!(episodes.len(), 1);
        assert_eq!(episodes[0].workflow, "autre");
        assert_eq!(
            recoveries
                .iter()
                .map(|recovery| (recovery.workflow.as_str(), recovery.since))
                .collect::<Vec<_>>(),
            [("tri", 1_796_806_800)]
        );
    }

    // Given a workflow whose failures opened two cause episodes, then a run that succeeds
    // When the finished runs are applied in order
    // Then both episodes close and one recovery line is produced for the workflow
    #[test]
    fn a_success_closes_every_cause_with_one_recovery_line() {
        let mut episodes = Vec::new();
        let mut recoveries = Vec::new();
        for i in 1..=401 {
            let state = match i {
                400 => "timed_out",
                401 => "succeeded",
                _ => "failed",
            };
            apply_finished_runs(
                &[finished_run(
                    &i.to_string(),
                    "tri",
                    state,
                    Some("outside_service_unavailable"),
                    "2026-12-09T09:00:00Z",
                    i,
                )],
                &mut episodes,
                &mut recoveries,
                0,
            );
            if i == 399 {
                assert_eq!(episodes.len(), 1);
                assert_eq!(episodes[0].count, 399);
            }
        }
        assert_eq!(
            recoveries.iter().map(recovery_line).collect::<Vec<_>>(),
            ["tri fonctionne de nouveau"]
        );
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

    // Given telegram.json still naming notify.results, an MCP declaration naming a stored secret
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
        for value in ["null", "false", "true", "1"] {
            std::fs::write(
                &file,
                format!(r#"{{"owner_user_id":7,"chat_id":7,"notify":{{"results":{value}}}}}"#),
            )
            .unwrap();
            let error = config(p).unwrap_err();
            assert!(error.contains("send_result"), "{value}: {error}");
        }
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

    // Given a card answered, one whose deadline passed and one a newer proposal replaced
    // When the owner presses a button of each
    // Then each is answered with what happened to it, and none is told it got an answer it
    //   never got
    #[test]
    fn a_press_on_a_settled_card_names_what_became_of_it() {
        let mut card = ask_card();
        assert_eq!(card.state, "pending");
        card.state = "approved".into();
        assert_eq!(
            settled_card_fr(&card),
            "Cette question a déjà reçu une réponse."
        );
        card.state = "refused".into();
        assert_eq!(
            settled_card_fr(&card),
            "Cette question a déjà reçu une réponse."
        );
        card.state = "expired".into();
        assert_eq!(
            settled_card_fr(&card),
            "Trop tard, cette question a expiré."
        );
        card.state = "withdrawn".into();
        assert_eq!(settled_card_fr(&card), "Cette question a été retirée.");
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
    }

    // Given an answer of four thousand emoji, which Telegram counts for two units each
    // When it is sent
    // Then every message Telegram receives stays inside its own limit, and the parts read back
    //   whole
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_long_answer_of_emoji_is_sent_in_parts_telegram_accepts() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_json(json!({"ok": true, "result": {"message_id": 1}})),
            )
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let mut inner = test_inner(dir.path().join(STATE_FILE));
        inner.api = server.uri();
        let target = Target {
            chat_id: 7,
            topic: None,
        };
        let text = "🎄".repeat(4000);
        inner.send(&target, &text).await.unwrap();
        let sent: Vec<String> = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|request| {
                let body: Value = serde_json::from_slice(&request.body).unwrap();
                body["text"].as_str().unwrap().to_owned()
            })
            .collect();
        assert_eq!(sent.len(), 2, "8000 units need two messages");
        for part in &sent {
            // Telegram's own limit, not the channel's margin: a part over it is refused whole.
            const TELEGRAM_UNITS: usize = 4096;
            assert!(units(part) <= TELEGRAM_UNITS, "{}", units(part));
            // Cut between two characters, so every part decodes.
            assert!(part.chars().all(|c| c == '🎄'), "{part:?}");
        }
        assert_eq!(sent.concat(), text, "joined back, the answer is whole");
    }

    // Given a digest of problem lines holding emoji past the message's bound
    // When it is rendered
    // Then its length is measured the way Telegram counts, so it still goes out as one message
    #[test]
    fn a_digest_of_emoji_stays_inside_telegrams_count() {
        let rows: Vec<String> = (0..5).map(|_| "🎄".repeat(900)).collect();
        let message = render_digest("2026-12-20", &[], &[], &[], &rows, 0, None);
        assert!(message.contains('…'), "the last section was cut");
        assert!(
            units(&message) <= DIGEST_MAX_CHARS,
            "{} units",
            units(&message)
        );
        assert!(
            message.chars().count() < DIGEST_MAX_CHARS,
            "the bound is in units, not characters"
        );
    }

    // Given a workflow invalidated after failures and one the owner retired
    // When the digest is rendered
    // Then the first is reported as a problem and the second is not
    #[test]
    fn a_digest_reports_an_invalidated_workflow_and_not_a_retired_one() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path().join("engine.db")).unwrap();
        let db = rusqlite::Connection::open(dir.path().join("engine.db")).unwrap();
        db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
        db.execute_batch(
            "INSERT INTO workflow(id,mode,state) VALUES ('casse','parallel','invalid');
             INSERT INTO workflow(id,mode,state) VALUES ('retraite','parallel','disabled');",
        )
        .unwrap();
        let previous = DigestPrevious {
            has_snapshot: true,
            tasks: BTreeMap::new(),
            workflows: BTreeMap::new(),
            episodes: Vec::new(),
            unknown: Vec::new(),
        };
        let digest = build_digest(&engine, &previous, None, "2026-12-09", 0).unwrap();
        assert!(digest.message.contains("casse"), "{}", digest.message);
        assert!(!digest.message.contains("retraite"), "{}", digest.message);
    }

    #[test]
    fn a_digest_with_many_problems_fits_in_one_message() {
        let rows = (0..60)
            .map(|i| format!("workflow-{i:02}-{} désactivé", "a".repeat(50)))
            .collect::<Vec<_>>();
        let message = render_digest("2026-12-20", &[], &[], &[], &rows, 0, None);
        assert!(
            message.chars().count() <= CHUNK,
            "{} chars",
            message.chars().count()
        );
    }

    // Given five problem lines long enough that the section passes the whole-message bound
    // When the digest is rendered with a web link
    // Then the message is clipped with an ellipsis inside the bound and still ends with the link
    #[test]
    fn a_digest_over_the_whole_message_bound_clips_its_last_section() {
        let rows: Vec<String> = (0..5).map(|i| format!("{i}-{}", "x".repeat(900))).collect();
        let message = render_digest(
            "2026-12-20",
            &[],
            &[],
            &[],
            &rows,
            0,
            Some("https://bosco.example"),
        );
        assert_eq!(message.chars().count(), DIGEST_MAX_CHARS);
        assert!(message.ends_with("\n\nhttps://bosco.example"), "{message}");
        assert!(message.contains("…\n\nhttps://bosco.example"), "{message}");
    }

    // Given work entrusted to an outside agent that ended
    // When the notices are built
    // Then the owner is told its title and state, never its answer
    #[tokio::test]
    async fn the_end_of_an_agents_work_is_announced_without_its_answer() {
        use assistant_engine::{AgentEnd, AgentStart, AgentTask};
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path().join("engine.db")).unwrap();
        engine.set_personas(["coordinator"]);
        let work = AgentTask {
            title: "Shelf".into(),
            goal: "Range the shelf".into(),
            agent_id: "helper".into(),
            agent_name: "Helper".into(),
            mode_wanted: "bypass".into(),
        };
        let lease = Duration::from_secs(60);
        let now = std::time::SystemTime::now();
        let AgentStart::Started { lock, task } = engine
            .start_agent_task("coordinator", work, "a", lease, now)
            .await
            .unwrap()
        else {
            panic!("not started");
        };
        let end = AgentEnd {
            state: assistant_core::kanban::TaskState::Done,
            result: serde_json::json!({"answer": "the secret answer"}),
            mode: None,
            version: None,
        };
        engine
            .close_agent_task(&task.task.item.id, &lock, task.generation, end)
            .await
            .unwrap();
        let found = alerts(&engine, None, &[]).unwrap();
        assert!(
            !found.covered.is_empty(),
            "the scan names the page it covered"
        );
        let lines: Vec<&str> = found.lines.iter().map(|a| a.line.as_str()).collect();
        assert!(lines.iter().any(|l| l.contains("Shelf")), "{lines:?}");
        assert!(!lines.iter().any(|l| l.contains("secret answer")));
        assert!(found.results.is_empty());
    }
}
