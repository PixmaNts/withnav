//! The opt-in file `config/telegram.json`, its validation, and the small checks the settings
//! share with it. Reading or checking the file never contacts Telegram.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

use super::clip;
use super::place::GENERAL_TOPIC;

/// The opt-in file, in Bosco's configuration directory.
pub const CONFIG_FILE: &str = "telegram.json";
/// The environment variable `serve` reads the bot token from.
pub const TOKEN_ENV: &str = "BOSCO_TELEGRAM_BOT_TOKEN";

/// The named secret read when [`TOKEN_ENV`] is not set.
pub const TOKEN_SECRET: &str = "telegram_bot_token";

/// Whether `config/telegram.json` asks for the channel.
pub(crate) fn configured_channel_enabled(config_dir: &std::path::Path) -> Result<bool, String> {
    Ok(config(config_dir)?.is_some_and(|config| config.enabled))
}

/// The longest `web_url` the opt-in file may name, in characters.
const WEB_URL_MAX: usize = 200;
/// What the opt-in file looks like, in an error.
const SHAPE: &str = "expected {\"owner_user_id\": <number>, \"chat_id\": <number>, \
    \"forum\": {\"chat_id\": <number>, \"topics\": {\"<topic id>\": \"<persona>\"}}, \
    \"web_url\": \"<http(s) URL>\", \"enabled\": <true|false>}; chat_id, forum, web_url and enabled \
    are optional";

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
    web_url: Option<String>,
}

fn default_enabled() -> bool {
    true
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawForum {
    chat_id: i64,
    #[serde(default)]
    topics: BTreeMap<String, String>,
}

/// `config/telegram.json`: who the owner is and where they talk to Bosco.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelegramConfig {
    /// Whether the channel runs; off, the file is kept and Telegram is never contacted.
    pub enabled: bool,
    /// The owner's numeric Telegram user id.
    pub owner_user_id: i64,
    /// The private chat with the bot, Bosco's (its id is the owner's user id).
    pub private_chat: Option<i64>,
    /// The forum supergroup, when the owner uses one.
    pub forum: Option<ForumConfig>,
    /// The web app's address, for task links in messages; absent keeps the generic hint.
    pub web_url: Option<String>,
}

/// The owner's forum supergroup and the persona each of its topics talks to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForumConfig {
    /// The supergroup's id (a negative number, `-100…`).
    pub chat_id: i64,
    /// Topic id to persona id. The General topic is not here: it is Bosco's.
    pub topics: BTreeMap<i64, String>,
}

/// Reads the opt-in file: `None` when it is absent.
///
/// # Errors
/// An unreadable or malformed file, a non-positive owner id, a private chat that is not the
/// owner's (a private chat's id is the user's id), no place to talk in, a forum that is not a
/// supergroup id, a topic id that is not a whole number above 1 or names no persona, or a `web_url` that is not an absolute `http` or `https`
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
pub(super) fn parse(shown: &str, text: &str) -> Result<TelegramConfig, String> {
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
                             topic is Bosco's and is not declared)"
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
    let web_url = raw
        .web_url
        .map(|web_url| web_app_url(&web_url).map_err(|error| format!("{shown}: {error}")))
        .transpose()?;
    Ok(TelegramConfig {
        enabled: raw.enabled,
        owner_user_id: raw.owner_user_id,
        private_chat: raw.chat_id,
        forum,
        web_url,
    })
}

/// The minutes since midnight of an `HH:MM` time.
pub(crate) fn hh_mm_minutes(text: &str) -> Option<u32> {
    let (hour, minute) = text.split_once(':')?;
    Some(hour.parse::<u32>().ok()? * 60 + minute.parse::<u32>().ok()?)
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

/// A forum topic naming a persona the host does not run.
pub(super) fn unknown_persona<'a>(topic: i64, id: &str, known: impl Iterator<Item = &'a str>) -> String {
    let known: Vec<&str> = known.collect();
    format!(
        "{CONFIG_FILE}: forum topic {topic} names the persona \"{}\", which this host does not run \
         (it runs: {})",
        clip(id, 40),
        known.join(", ")
    )
}
