//! The synthetic mailbox: a folder of message files the assistant reads and never changes.
//!
//! Each `*.json` file holds one message:
//!
//! ```json
//! { "id": "m-0001", "received_at": "2026-12-01T06:40:00Z",
//!   "from": "billing@example.test", "subject": "Your invoice", "body": "..." }
//! ```
//!
//! A message's position is `(received_at, id)`, which, like an IMAP UID, must grow for new
//! messages: a read returns the messages after the stored cursor. Any unreadable folder or file,
//! or a malformed message, fails the whole read, so a failure is never mistaken for an empty
//! mailbox. A real mailbox adapter replaces this one behind the same [`Mail`] shape.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// The largest message file read, in bytes.
const MAX_FILE_BYTES: u64 = 256 * 1024;

/// One message, as the source identifies it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mail {
    pub message_id: String,
    pub received_at: OffsetDateTime,
    pub sender: String,
    pub subject: String,
    pub body: String,
}

impl Mail {
    /// The cursor position of this message: RFC 3339 UTC time, then the id.
    pub fn position(&self) -> String {
        position(self.received_at, &self.message_id)
    }
}

/// Whole seconds only, so that the text sorts as the time does (a fraction would print as
/// `.5Z`, which sorts before `Z`); the id orders messages within a second.
pub fn position(received_at: OffsetDateTime, id: &str) -> String {
    let utc = received_at
        .to_offset(time::UtcOffset::UTC)
        .replace_nanosecond(0)
        .unwrap_or(received_at);
    format!("{}|{id}", utc.format(&Rfc3339).unwrap_or_default())
}

#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    #[error("cannot read {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{path}: {what}")]
    Malformed { path: PathBuf, what: String },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMail {
    id: String,
    received_at: String,
    from: String,
    subject: String,
    body: String,
}

/// Every message of the folder after `cursor`, oldest first.
pub fn read_after(dir: &Path, cursor: Option<&str>) -> Result<Vec<Mail>, ReadError> {
    let io = |path: &Path| {
        let path = path.to_path_buf();
        move |source| ReadError::Io { path, source }
    };
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(io(dir))? {
        let path = entry.map_err(io(dir))?.path();
        if path.extension().is_some_and(|e| e == "json") {
            files.push(path);
        }
    }
    let mut mails = Vec::with_capacity(files.len());
    for path in files {
        let malformed = |what: String| ReadError::Malformed {
            path: path.clone(),
            what,
        };
        let size = std::fs::metadata(&path).map_err(io(&path))?.len();
        if size > MAX_FILE_BYTES {
            return Err(malformed(format!("larger than {MAX_FILE_BYTES} bytes")));
        }
        let text = std::fs::read_to_string(&path).map_err(io(&path))?;
        let raw: RawMail = serde_json::from_str(&text).map_err(|e| malformed(e.to_string()))?;
        if raw.id.trim().is_empty() || raw.id.contains('|') {
            return Err(malformed("id must be non-empty and without '|'".into()));
        }
        let received_at = OffsetDateTime::parse(&raw.received_at, &Rfc3339)
            .map_err(|e| malformed(format!("received_at: {e}")))?;
        mails.push(Mail {
            message_id: raw.id,
            received_at,
            sender: raw.from,
            subject: raw.subject,
            body: raw.body,
        });
    }
    mails.sort_by_key(Mail::position);
    if let Some(cursor) = cursor {
        mails.retain(|mail| mail.position().as_str() > cursor);
    }
    Ok(mails)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, name: &str, id: &str, at: &str) {
        std::fs::write(
            dir.join(name),
            serde_json::json!({"id": id, "received_at": at, "from": "a@example.test",
                "subject": "s", "body": "b"})
            .to_string(),
        )
        .unwrap();
    }

    #[test]
    fn reads_after_the_cursor_and_fails_whole_on_a_bad_file() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "b.json", "m2", "2026-12-01T09:00:00+01:00");
        write(dir.path(), "a.json", "m1", "2026-12-01T07:00:00Z");
        std::fs::write(dir.path().join("note.txt"), "ignored").unwrap();
        let all = read_after(dir.path(), None).unwrap();
        assert_eq!(
            all.iter()
                .map(|m| m.message_id.as_str())
                .collect::<Vec<_>>(),
            ["m1", "m2"]
        );
        let after = read_after(dir.path(), Some(&all[0].position())).unwrap();
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].message_id, "m2");
        std::fs::write(dir.path().join("c.json"), "{not json").unwrap();
        assert!(matches!(
            read_after(dir.path(), None),
            Err(ReadError::Malformed { .. })
        ));
        assert!(matches!(
            read_after(&dir.path().join("missing"), None),
            Err(ReadError::Io { .. })
        ));
    }
}
