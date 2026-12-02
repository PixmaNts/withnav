//! The assistant's routine settings, `assistant.json` in its configuration directory: which
//! mailbox it reads, when the daily digest is due and where it is delivered.
//!
//! ```json
//! {
//!   "mailbox": { "name": "fixture", "dir": "/abs/path/to/messages" },
//!   "digest": { "at": "07:30", "time_zone": "Europe/Paris" },
//!   "outbox": "/abs/path/to/outbox"
//! }
//! ```
//!
//! A named IANA time zone follows daylight saving time. Legacy fixed offsets remain supported.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use time::{Time, UtcOffset};

use crate::dirs::AssistantDirs;
use crate::gateway::telegram::TelegramConfig;
use crate::mail::ThunderbirdConfig;

/// The settings file, in the configuration directory.
pub const FILE: &str = "assistant.json";

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("cannot read {path}: {source}; see crates/assistant/README.md for its format")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{path}: {source}")]
    Parse {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error("{path}: {what}")]
    Invalid { path: PathBuf, what: String },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    mailbox: RawMailbox,
    digest: RawDigest,
    #[serde(default)]
    outbox: Option<PathBuf>,
    telegram: Option<TelegramConfig>,
    telegram_api_base: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMailbox {
    name: String,
    dir: Option<PathBuf>,
    thunderbird: Option<ThunderbirdConfig>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDigest {
    at: String,
    utc_offset: Option<String>,
    time_zone: Option<String>,
}

/// The read, validated settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The source name the mailbox's mail, cursor and health are stored under.
    pub mailbox_name: String,
    /// Fixture directory; empty for a Thunderbird mailbox.
    pub mailbox_dir: PathBuf,
    pub thunderbird: Option<ThunderbirdConfig>,
    /// The local time of day the digest becomes due.
    pub digest_at: Time,
    /// The zone used to decide the local day and the scheduled instant.
    pub time_zone: jiff::tz::TimeZone,
    /// Where the local delivery adapter writes digests.
    pub outbox: PathBuf,
    pub telegram: Option<TelegramConfig>,
    /// Optional numeric loopback Bot API endpoint, useful with a local Bot API server.
    pub telegram_api_base: Option<String>,
}

impl Settings {
    pub fn load(dirs: &AssistantDirs) -> Result<Self, SettingsError> {
        let path = dirs.config_dir.join(FILE);
        let text = std::fs::read_to_string(&path).map_err(|source| SettingsError::Read {
            path: path.clone(),
            source,
        })?;
        Self::parse(&path, &text, &dirs.data_dir)
    }

    fn parse(path: &Path, text: &str, data_dir: &Path) -> Result<Self, SettingsError> {
        let raw: Raw = serde_json::from_str(text).map_err(|source| SettingsError::Parse {
            path: path.to_path_buf(),
            source,
        })?;
        let invalid = |what: String| SettingsError::Invalid {
            path: path.to_path_buf(),
            what,
        };
        let name = raw.mailbox.name.trim();
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        {
            return Err(invalid(format!(
                "mailbox.name '{name}' must be letters, digits, '-', '_' or '.'"
            )));
        }
        let (mailbox_dir, thunderbird) = match (raw.mailbox.dir, raw.mailbox.thunderbird) {
            (Some(dir), None) if dir.is_absolute() => (dir, None),
            (Some(_), None) => return Err(invalid("mailbox.dir must be an absolute path".into())),
            (None, Some(config)) => (PathBuf::new(), Some(config)),
            _ => {
                return Err(invalid(
                    "mailbox requires exactly one of dir or thunderbird".into(),
                ));
            }
        };
        let outbox = raw.outbox.unwrap_or_else(|| data_dir.join("outbox"));
        if !outbox.is_absolute() {
            return Err(invalid("outbox must be an absolute path".into()));
        }
        if let Some(base) = &raw.telegram_api_base {
            let parsed = reqwest::Url::parse(base)
                .map_err(|_| invalid("invalid telegram_api_base".into()))?;
            let is_loopback = parsed
                .host_str()
                .and_then(|s| s.trim_matches(['[', ']']).parse::<std::net::IpAddr>().ok())
                .is_some_and(|ip| ip.is_loopback());
            if parsed.scheme() != "http"
                || !is_loopback
                || !parsed.username().is_empty()
                || parsed.password().is_some()
                || parsed.query().is_some()
                || parsed.fragment().is_some()
            {
                return Err(invalid("telegram_api_base must be a numeric loopback HTTP URL without credentials, query or fragment".into()));
            }
        }
        let time_zone = match (raw.digest.time_zone, raw.digest.utc_offset) {
            (Some(name), None) => jiff::tz::TimeZone::get(&name)
                .map_err(|_| invalid(format!("unknown digest.time_zone '{name}'")))?,
            (None, Some(offset)) => {
                let parsed = parse_offset(&offset).ok_or_else(|| {
                    invalid(format!(
                        "digest.utc_offset '{offset}' is not +HH:MM or -HH:MM"
                    ))
                })?;
                jiff::tz::TimeZone::fixed(
                    jiff::tz::Offset::from_seconds(parsed.whole_seconds())
                        .map_err(|_| invalid("digest.utc_offset is out of range".into()))?,
                )
            }
            _ => {
                return Err(invalid(
                    "digest requires exactly one of time_zone or utc_offset".into(),
                ));
            }
        };
        Ok(Self {
            mailbox_name: name.to_owned(),
            mailbox_dir,
            thunderbird,
            digest_at: parse_time(&raw.digest.at)
                .ok_or_else(|| invalid(format!("digest.at '{}' is not HH:MM", raw.digest.at)))?,
            time_zone,
            outbox,
            telegram: raw.telegram,
            telegram_api_base: raw.telegram_api_base,
        })
    }
}

fn two_digits(text: &str) -> Option<u8> {
    (text.len() == 2 && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

fn parse_time(text: &str) -> Option<Time> {
    let (hours, minutes) = text.split_once(':')?;
    Time::from_hms(two_digits(hours)?, two_digits(minutes)?, 0).ok()
}

fn parse_offset(text: &str) -> Option<UtcOffset> {
    let sign: i8 = match text.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let (hours, minutes) = text[1..].split_once(':')?;
    let hours = i8::try_from(two_digits(hours)?).ok()?;
    let minutes = i8::try_from(two_digits(minutes)?).ok()?;
    UtcOffset::from_hms(sign * hours, sign * minutes, 0).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_validated() {
        let path = Path::new("/c/assistant.json");
        let data = Path::new("/d");
        let ok = Settings::parse(
            path,
            r#"{"mailbox":{"name":"fixture","dir":"/m"},"digest":{"at":"07:30","utc_offset":"-05:30"}}"#,
            data,
        )
        .unwrap();
        assert_eq!(ok.digest_at, Time::from_hms(7, 30, 0).unwrap());
        assert_eq!(
            ok.time_zone,
            jiff::tz::TimeZone::fixed(
                jiff::tz::offset(-5)
                    .checked_sub(jiff::SignedDuration::from_mins(30))
                    .unwrap()
            )
        );
        assert_eq!(ok.outbox, data.join("outbox"));
        assert!(ok.telegram.is_none());
        let local = Settings::parse(path, r#"{"mailbox":{"name":"fixture","dir":"/m"},"digest":{"at":"07:30","time_zone":"UTC"},"telegram_api_base":"http://127.0.0.1:9000"}"#, data).unwrap();
        assert_eq!(
            local.telegram_api_base.as_deref(),
            Some("http://127.0.0.1:9000")
        );
        let configured = Settings::parse(
            path,
            r#"{"mailbox":{"name":"fixture","dir":"/m"},"digest":{"at":"07:30","utc_offset":"+00:00"},"telegram":{"owner_id":7,"group_id":-1001,"topics":{"9":"budget"}}}"#,
            data,
        ).unwrap().telegram.unwrap();
        assert_eq!(
            configured.topics.get(&9).map(String::as_str),
            Some("budget")
        );
        for bad in [
            r#"{"mailbox":{"name":"a b","dir":"/m"},"digest":{"at":"07:30","utc_offset":"+01:00"}}"#,
            r#"{"mailbox":{"name":"f","dir":"m"},"digest":{"at":"07:30","utc_offset":"+01:00"}}"#,
            r#"{"mailbox":{"name":"f","dir":"/m"},"digest":{"at":"7:30","utc_offset":"+01:00"}}"#,
            r#"{"mailbox":{"name":"f","dir":"/m"},"digest":{"at":"07:30","utc_offset":"01:00"}}"#,
            r#"{"mailbox":{"name":"f","dir":"/m"},"digest":{"at":"07:30","time_zone":"Not/AZone"}}"#,
            r#"{"mailbox":{"name":"f","dir":"/m"},"digest":{"at":"07:30","time_zone":"Europe/Paris","utc_offset":"+01:00"}}"#,
            r#"{"mailbox":{"name":"f","dir":"/m"},"digest":{"at":"07:30","utc_offset":"+01:00"},"x":1}"#,
            r#"{"mailbox":{"name":"f","dir":"/m"},"digest":{"at":"07:30","utc_offset":"+01:00"},"telegram":{"owner_id":7,"group_id":-1001,"token":"not-allowed"}}"#,
            r#"{"mailbox":{"name":"f","dir":"/m"},"digest":{"at":"07:30","utc_offset":"+01:00"},"telegram_api_base":"https://example.com"}"#,
            r#"{"mailbox":{"name":"f","dir":"/m"},"digest":{"at":"07:30","utc_offset":"+01:00"},"telegram_api_base":"http://user@127.0.0.1"}"#,
        ] {
            assert!(Settings::parse(path, bad, data).is_err(), "{bad}");
        }
    }
}
