//! The assistant's routine settings, `assistant.json` in its configuration directory: which
//! mailbox it reads, when the daily digest is due and where it is delivered.
//!
//! ```json
//! {
//!   "mailbox": { "name": "fixture", "dir": "/abs/path/to/messages" },
//!   "digest": { "at": "07:30", "utc_offset": "+01:00" },
//!   "outbox": "/abs/path/to/outbox"
//! }
//! ```
//!
//! The time zone is a fixed UTC offset: no time-zone database is read, so a change to or from
//! daylight saving time needs the offset edited.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use time::{Time, UtcOffset};

use crate::dirs::AssistantDirs;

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
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMailbox {
    name: String,
    dir: PathBuf,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDigest {
    at: String,
    utc_offset: String,
}

/// The read, validated settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The source name the mailbox's mail, cursor and health are stored under.
    pub mailbox_name: String,
    /// The folder of message files the fixture mailbox reads (`mailbox` module).
    pub mailbox_dir: PathBuf,
    /// The local time of day the digest becomes due.
    pub digest_at: Time,
    /// The owner's offset from UTC, which decides the local day and time.
    pub utc_offset: UtcOffset,
    /// Where the local delivery adapter writes digests.
    pub outbox: PathBuf,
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
        if !raw.mailbox.dir.is_absolute() {
            return Err(invalid("mailbox.dir must be an absolute path".into()));
        }
        let outbox = raw.outbox.unwrap_or_else(|| data_dir.join("outbox"));
        if !outbox.is_absolute() {
            return Err(invalid("outbox must be an absolute path".into()));
        }
        Ok(Self {
            mailbox_name: name.to_owned(),
            mailbox_dir: raw.mailbox.dir,
            digest_at: parse_time(&raw.digest.at)
                .ok_or_else(|| invalid(format!("digest.at '{}' is not HH:MM", raw.digest.at)))?,
            utc_offset: parse_offset(&raw.digest.utc_offset).ok_or_else(|| {
                invalid(format!(
                    "digest.utc_offset '{}' is not +HH:MM or -HH:MM",
                    raw.digest.utc_offset
                ))
            })?,
            outbox,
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
        assert_eq!(ok.utc_offset, UtcOffset::from_hms(-5, -30, 0).unwrap());
        assert_eq!(ok.outbox, data.join("outbox"));
        for bad in [
            r#"{"mailbox":{"name":"a b","dir":"/m"},"digest":{"at":"07:30","utc_offset":"+01:00"}}"#,
            r#"{"mailbox":{"name":"f","dir":"m"},"digest":{"at":"07:30","utc_offset":"+01:00"}}"#,
            r#"{"mailbox":{"name":"f","dir":"/m"},"digest":{"at":"7:30","utc_offset":"+01:00"}}"#,
            r#"{"mailbox":{"name":"f","dir":"/m"},"digest":{"at":"07:30","utc_offset":"01:00"}}"#,
            r#"{"mailbox":{"name":"f","dir":"/m"},"digest":{"at":"07:30","utc_offset":"+01:00"},"x":1}"#,
        ] {
            assert!(Settings::parse(path, bad, data).is_err(), "{bad}");
        }
    }
}
