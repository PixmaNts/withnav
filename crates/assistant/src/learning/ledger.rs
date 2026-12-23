//! How far each conversation was read, what a reading waits to keep, and what the readings cost,
//! in `data/withnav.db` beside the memory they feed: one file, so a backup never holds one without
//! the other, and a restored home reads nothing twice.
//!
//! Its own short-lived connections: the register's keep their transactions to themselves.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};

use crate::persona_memory::Lesson;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS learning_conversations (
    session_id TEXT PRIMARY KEY, persona TEXT NOT NULL,
    settled_seq INTEGER NOT NULL DEFAULT 0, seen_seq INTEGER NOT NULL DEFAULT 0,
    mark_seq INTEGER, mark_at INTEGER, held TEXT,
    attempts INTEGER NOT NULL DEFAULT 0, next_at INTEGER NOT NULL DEFAULT 0,
    kept INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS learning_calls (
    at INTEGER NOT NULL, model TEXT NOT NULL, input_tokens INTEGER, output_tokens INTEGER
);
CREATE TABLE IF NOT EXISTS learning_state (
    key TEXT PRIMARY KEY, value TEXT NOT NULL
);
";

/// Since when conversations are read, in Unix milliseconds: what was said before is not.
const SINCE: &str = "since";
/// There while the learning is off, so that it starts from the moment it is on again.
const STOPPED: &str = "stopped";
const FAULT: &str = "fault";

/// Where one conversation stands.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Row {
    /// The messages up to this event taught what they had to: they are never read again.
    pub settled_seq: u64,
    /// The last event looked at: nothing is loaded again while the conversation has no other.
    pub seen_seq: u64,
    /// The last message not settled yet, and when it was said, in Unix milliseconds.
    pub mark: Option<(u64, i64)>,
    pub held: Option<Held>,
    /// Failed readings of the messages up to `mark`, and when the next may be tried.
    pub attempts: u32,
    pub next_at: i64,
    /// Lessons this conversation taught so far.
    pub kept: u32,
}

/// A reading that is done and not kept yet.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Held {
    /// The owner showed he had what he wanted: kept at once, else when the conversation rests.
    pub done: bool,
    pub lessons: Vec<Lesson>,
    /// What was known when the model was asked ([`crate::persona_memory::BeforeReading`]): the
    /// lessons were chosen against it.
    pub known: String,
    /// The reading was already made a second time because that changed: it is not made a third.
    pub again: bool,
}

/// The readings fail since `since`, for the last `reason`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LearningFault {
    pub since: String,
    /// `no_model`, `provider`, `timeout` or `malformed`.
    pub reason: String,
}

/// What the readings cost over the last `days`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Usage {
    pub days: u32,
    pub calls: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub last_model: Option<String>,
}

const USAGE_DAYS: u32 = 30;

pub(crate) struct Ledger(Connection);

fn text(error: rusqlite::Error) -> String {
    error.to_string()
}

/// SQLite counts in `i64`.
fn stored(number: u64) -> i64 {
    i64::try_from(number).unwrap_or(i64::MAX)
}

fn number(row: &rusqlite::Row<'_>, at: usize) -> rusqlite::Result<u64> {
    Ok(row.get::<_, i64>(at)?.max(0).unsigned_abs())
}

impl Ledger {
    pub(crate) fn open(data_dir: &Path) -> Result<Self, String> {
        let db = Connection::open(data_dir.join("withnav.db")).map_err(text)?;
        (|| {
            db.busy_timeout(Duration::from_secs(5))?;
            db.pragma_update(None, "journal_mode", "WAL")?;
            // A held reading quotes the owner: what is deleted here is overwritten.
            db.pragma_update(None, "secure_delete", "ON")?;
            db.execute_batch(SCHEMA)
        })()
        .map_err(text)?;
        Ok(Self(db))
    }

    /// Where each conversation looked at stands; one that is not there is at its beginning.
    pub(crate) fn rows(&self) -> Result<BTreeMap<String, Row>, String> {
        let mut statement = self
            .0
            .prepare(
                "SELECT settled_seq, seen_seq, mark_seq, mark_at, held, attempts, next_at, kept,
                        session_id
                 FROM learning_conversations",
            )
            .map_err(text)?;
        statement
            .query_map([], |row| {
                let mark_seq: Option<i64> = row.get(2)?;
                let mark_at: Option<i64> = row.get(3)?;
                let held: Option<String> = row.get(4)?;
                let stands = Row {
                    settled_seq: number(row, 0)?,
                    seen_seq: number(row, 1)?,
                    mark: mark_seq.map(|seq| seq.max(0).unsigned_abs()).zip(mark_at),
                    // One written by a release that said it otherwise is read again.
                    held: held.and_then(|held| serde_json::from_str(&held).ok()),
                    attempts: row.get(5)?,
                    next_at: row.get(6)?,
                    kept: row.get(7)?,
                };
                Ok((row.get(8)?, stands))
            })
            .and_then(Iterator::collect)
            .map_err(text)
    }

    pub(crate) fn save(&self, session: &str, persona: &str, row: &Row) -> Result<(), String> {
        let held = row
            .held
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| e.to_string())?;
        self.0
            .execute(
                "INSERT OR REPLACE INTO learning_conversations
                 (session_id, persona, settled_seq, seen_seq, mark_seq, mark_at, held, attempts,
                  next_at, kept)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    session,
                    persona,
                    stored(row.settled_seq),
                    stored(row.seen_seq),
                    row.mark.map(|(seq, _)| stored(seq)),
                    row.mark.map(|(_, at)| at),
                    held,
                    row.attempts,
                    row.next_at,
                    row.kept
                ],
            )
            .map(drop)
            .map_err(text)
    }

    /// The persona of each conversation looked at.
    pub(crate) fn personas(&self) -> Result<BTreeMap<String, String>, String> {
        let mut statement = self
            .0
            .prepare("SELECT session_id, persona FROM learning_conversations")
            .map_err(text)?;
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .and_then(Iterator::collect)
            .map_err(text)
    }

    /// Forgets the deleted conversations `sessions`, and empties the journal: it still holds the
    /// pages as they were.
    pub(crate) fn forget(&self, sessions: &[String]) -> Result<(), String> {
        for session in sessions {
            self.0
                .execute(
                    "DELETE FROM learning_conversations WHERE session_id = ?1",
                    [session],
                )
                .map_err(text)?;
        }
        self.empty_journal()
    }

    /// The entry `id` was erased: a held lesson that would have replaced it says it again, so it is
    /// dropped, and its conversation read anew. The journal is emptied.
    pub(crate) fn erased(&self, id: &str) -> Result<(), String> {
        self.0
            .execute(
                "UPDATE learning_conversations SET held = NULL WHERE instr(held, ?1) > 0",
                [id],
            )
            .map_err(text)?;
        self.empty_journal()
    }

    /// Empties the database's journal, which holds the pages as they were before what was erased
    /// last, whichever connection erased it.
    pub(crate) fn empty_journal(&self) -> Result<(), String> {
        let busy: bool = self
            .0
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))
            .map_err(text)?;
        if busy {
            tracing::warn!("what was erased stays in the memory's journal until its next emptying");
        }
        Ok(())
    }

    fn state(&self, key: &str) -> Result<Option<String>, String> {
        self.0
            .query_row(
                "SELECT value FROM learning_state WHERE key = ?1",
                [key],
                |row| row.get(0),
            )
            .optional()
            .map_err(text)
    }

    fn set_state(&self, key: &str, value: &str) -> Result<(), String> {
        self.0
            .execute(
                "INSERT OR REPLACE INTO learning_state (key, value) VALUES (?1, ?2)",
                [key, value],
            )
            .map(drop)
            .map_err(text)
    }

    /// Since when conversations are read; from `now` on the first time.
    pub(crate) fn since(&self, now: i64) -> Result<i64, String> {
        match self.state(SINCE)?.and_then(|since| since.parse().ok()) {
            Some(since) => Ok(since),
            None => self.set_state(SINCE, &now.to_string()).map(|()| now),
        }
    }

    /// The learning is off: what waited to be read or kept is dropped, its words erased.
    pub(crate) fn stop(&self) -> Result<(), String> {
        if self.state(STOPPED)?.is_some() {
            return Ok(());
        }
        self.0
            .execute_batch(&format!(
                "BEGIN IMMEDIATE;
                 INSERT OR REPLACE INTO learning_state (key, value) VALUES ('{STOPPED}', '1');
                 UPDATE learning_conversations
                    SET held = NULL, mark_seq = NULL, mark_at = NULL, attempts = 0, next_at = 0;
                 COMMIT;"
            ))
            .map_err(text)?;
        self.empty_journal()
    }

    /// The learning is on at `now`: after a stop, nothing said before is ever read.
    pub(crate) fn resume(&self, now: i64) -> Result<(), String> {
        if self.state(STOPPED)?.is_none() {
            return Ok(());
        }
        self.0
            .execute_batch(&format!(
                "BEGIN IMMEDIATE;
                 INSERT OR REPLACE INTO learning_state (key, value) VALUES ('{SINCE}', '{now}');
                 DELETE FROM learning_state WHERE key = '{STOPPED}';
                 COMMIT;"
            ))
            .map_err(text)
    }

    pub(crate) fn fault(&self) -> Result<Option<LearningFault>, String> {
        Ok(self
            .state(FAULT)?
            .and_then(|fault| serde_json::from_str(&fault).ok()))
    }

    /// A reading failed at `at` for `reason`: the date of the first one stays.
    pub(crate) fn failed(&self, at: String, reason: &str) -> Result<(), String> {
        let since = self.fault()?.map_or(at, |fault| fault.since);
        let fault = serde_json::json!({"since": since, "reason": reason});
        self.set_state(FAULT, &fault.to_string())
    }

    pub(crate) fn recovered(&self) -> Result<(), String> {
        self.0
            .execute("DELETE FROM learning_state WHERE key = ?1", [FAULT])
            .map(drop)
            .map_err(text)
    }

    pub(crate) fn count(
        &self,
        now: i64,
        model: &str,
        tokens: Option<(u64, u64)>,
    ) -> Result<(), String> {
        self.0
            .execute(
                "INSERT INTO learning_calls (at, model, input_tokens, output_tokens)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    now,
                    model,
                    tokens.map(|(input, _)| stored(input)),
                    tokens.map(|(_, output)| stored(output))
                ],
            )
            .map(drop)
            .map_err(text)
    }

    pub(crate) fn usage(&self, now: i64) -> Result<Usage, String> {
        let after = now - i64::from(USAGE_DAYS) * 86_400_000;
        self.0
            .query_row(
                "SELECT count(*), coalesce(sum(input_tokens), 0), coalesce(sum(output_tokens), 0),
                        (SELECT model FROM learning_calls ORDER BY rowid DESC LIMIT 1)
                 FROM learning_calls WHERE at >= ?1",
                [after],
                |row| {
                    Ok(Usage {
                        days: USAGE_DAYS,
                        calls: number(row, 0)?,
                        input_tokens: number(row, 1)?,
                        output_tokens: number(row, 2)?,
                        last_model: row.get(3)?,
                    })
                },
            )
            .map_err(text)
    }
}
