//! PROTOTYPE persistence for `assistant-poc`: one private SQLite file that keeps approved workflows,
//! mails already read with their classification, simulated tasks and notifications, the last trace
//! and the replay bookkeeping, so that a restart does not lose them.
//!
//! The file is named after the prototype and lives apart from WithNav's own databases; deleting it
//! (see [`default_path`]) wipes everything the prototype remembers. The store knows nothing of the
//! server's types: workflows, classifications, tasks, notifications and trace entries are kept as
//! the JSON the server hands over, and the server validates them again when it loads them.
//!
//! Next to that snapshot the store keeps an append-only log of time-stamped [`Event`]s (a mail
//! read, a task opened or closed, a notification), written in the same transaction as the change
//! they describe. The log starts when the file is created or upgraded to version 3
//! ([`Store::tracking_since_ms`]): nothing that happened before has a known time, and the store
//! never makes one up.
//!
//! The conversation with the assistant (see [`Message`]) is kept in its own append-only table,
//! written when a message is sent or answered, never by a state save.

use std::{
    collections::HashSet,
    ffi::OsString,
    fs::{DirBuilder, OpenOptions},
    io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
#[cfg(unix)]
use std::{
    fs::Permissions,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
};

mod times;
pub use times::Times;

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::Value;

/// Environment variable that replaces the default state file path.
pub const PATH_ENV: &str = "ASSISTANT_POC_STATE_DB";
/// Directory under `~/.local/share` holding the prototype's state.
pub const DIR_NAME: &str = "withnav-assistant-poc";
/// File name of the state database inside [`DIR_NAME`].
pub const FILE_NAME: &str = "state.sqlite3";

const SCHEMA_VERSION: &str = "3";

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS workflows (
    kind TEXT PRIMARY KEY,
    revision INTEGER NOT NULL,
    definition TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1
);
CREATE TABLE IF NOT EXISTS mails (
    position INTEGER PRIMARY KEY,
    message_id TEXT NOT NULL,
    sender TEXT NOT NULL,
    subject TEXT NOT NULL,
    date TEXT NOT NULL,
    body_excerpt TEXT NOT NULL,
    classification TEXT,
    error TEXT,
    account_id TEXT,
    source_folder TEXT,
    source_locator TEXT
);
CREATE TABLE IF NOT EXISTS processed (
    revision INTEGER NOT NULL,
    message_id TEXT NOT NULL,
    PRIMARY KEY (revision, message_id)
);
CREATE TABLE IF NOT EXISTS tasks (position INTEGER PRIMARY KEY, body TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS notifications (position INTEGER PRIMARY KEY, body TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS trace (position INTEGER PRIMARY KEY, body TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    at_ms INTEGER NOT NULL,
    kind TEXT NOT NULL,
    data TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS events_at ON events (at_ms);
CREATE TABLE IF NOT EXISTS untracked_mails (message_id TEXT PRIMARY KEY);
CREATE TABLE IF NOT EXISTS conversation (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    at_ms INTEGER NOT NULL,
    role TEXT NOT NULL,
    text TEXT NOT NULL,
    proposal_id INTEGER
);
";

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("no state file path: set {PATH_ENV} or HOME")]
    NoPath,
    #[error("state file {path}: {source}")]
    Io { path: PathBuf, source: io::Error },
    #[error("state database: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("state database holds invalid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("state database has schema version {0}, this build reads {SCHEMA_VERSION}")]
    Version(String),
    #[error("state database holds a negative or oversized counter")]
    Range,
    #[error("state database has no event log start")]
    NoTrackingStart,
}

/// Something that happened, at a known time: kept in the event log, never rewritten.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    /// Milliseconds since the Unix epoch, UTC.
    pub at_ms: i64,
    /// What happened, e.g. `mail_read`, `task_opened`, `task_closed`, `task_reopened`,
    /// `notification`, `workflow_run`, `workflow_enabled`, `workflow_disabled`.
    pub kind: String,
    /// The details the server recorded, as JSON.
    pub data: Value,
}

/// Who wrote a conversation message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Owner,
    Assistant,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Assistant => "assistant",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "owner" => Some(Self::Owner),
            "assistant" => Some(Self::Assistant),
            _ => None,
        }
    }
}

/// One message of the conversation with the assistant: what the owner asked or what the
/// assistant answered, as text only. The caller keeps mail bodies, model requests and workflow
/// definitions out of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    /// Milliseconds since the Unix epoch, UTC.
    pub at_ms: i64,
    pub role: Role,
    pub text: String,
    /// The proposal an assistant answer presented, if any.
    pub proposal_id: Option<u64>,
}

/// A workflow the owner approved, with the proposal id it was approved under.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredWorkflow {
    pub kind: String,
    pub revision: u64,
    pub definition: Value,
    /// The owner's switch, kept apart from the definition the model wrote. Workflows saved
    /// before the switch existed load as enabled.
    pub enabled: bool,
}

/// A mail already read. Only the body excerpt that replay feeds to `mail` workflows is kept; the
/// full body and the exact model input are not stored.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredMail {
    /// The identity the server de-duplicates and remembers the mail under; `processed` refers to
    /// it.
    pub message_id: String,
    /// The Thunderbird account the mail is shown under; `None` when it was not recorded.
    pub account_id: Option<String>,
    pub sender: String,
    pub subject: String,
    pub date: String,
    pub body_excerpt: String,
    pub classification: Option<Value>,
    pub error: Option<String>,
    /// Where the mail was read: its folder in `account_id` and the exact id Thunderbird fetched it
    /// by, to fetch it again. `None` for a mail read before it was recorded, or with no account.
    pub source: Option<MailSource>,
}

/// The private Thunderbird location of a saved mail; never shown.
#[derive(Clone, PartialEq, Eq)]
pub struct MailSource {
    pub folder_path: String,
    pub locator: String,
}

// The folder path and id can name the mailbox; never print them.
impl std::fmt::Debug for MailSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MailSource").finish_non_exhaustive()
    }
}

/// The latest approval, which replay applies.
#[derive(Clone, Debug, PartialEq)]
pub struct Approved {
    pub kind: String,
    pub revision: u64,
}

/// Everything the prototype keeps across a restart. Pending proposals are deliberately absent: an
/// approval must come from the page that saw the proposal.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// Last proposal id handed out, so ids and workflow revisions never repeat after a restart.
    pub generation: u64,
    pub latest_approved: Option<Approved>,
    pub workflows: Vec<StoredWorkflow>,
    pub mails: Vec<StoredMail>,
    /// `(workflow revision, message id)` pairs already run, which keep replay from acting twice.
    pub processed: Vec<(u64, String)>,
    pub tasks: Vec<Value>,
    pub notifications: Vec<Value>,
    pub trace: Vec<Value>,
}

/// The default state file: `$ASSISTANT_POC_STATE_DB`, else
/// `$HOME/.local/share/withnav-assistant-poc/state.sqlite3`.
pub fn default_path() -> Result<PathBuf, StoreError> {
    resolve_path(std::env::var_os(PATH_ENV), std::env::var_os("HOME"))
}

fn resolve_path(
    override_path: Option<OsString>,
    home: Option<OsString>,
) -> Result<PathBuf, StoreError> {
    if let Some(path) = override_path.filter(|p| !p.is_empty()) {
        return Ok(PathBuf::from(path));
    }
    let home = home.filter(|h| !h.is_empty()).ok_or(StoreError::NoPath)?;
    Ok(PathBuf::from(home)
        .join(".local/share")
        .join(DIR_NAME)
        .join(FILE_NAME))
}

pub struct Store {
    conn: Connection,
}

impl Store {
    /// Opens or creates the state file. A missing directory is created `0700`; the file is created
    /// `0600`, and an existing file is narrowed to `0600`, because it holds mail senders, subjects
    /// and body excerpts. SQLite gives its journal the database file's mode.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
        Self::open_at(path, now)
    }

    /// [`Store::open`], with `now_ms` as the start of the event log if this open creates the file
    /// or upgrades it to version 3.
    pub fn open_at(path: &Path, now_ms: i64) -> Result<Self, StoreError> {
        let io_error = |source| StoreError::Io {
            path: path.to_owned(),
            source,
        };
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty())
            && !parent.exists()
        {
            let mut dirs = DirBuilder::new();
            dirs.recursive(true);
            // The state file holds the owner's data: private to the owner on Unix. Other
            // platforms keep the profile directory's inherited access control.
            #[cfg(unix)]
            dirs.mode(0o700);
            dirs.create(parent).map_err(io_error)?;
        }
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        options.mode(0o600);
        let file = options.open(path).map_err(io_error)?;
        // An existing file may predate the private mode: narrow it on every open.
        #[cfg(unix)]
        file.set_permissions(Permissions::from_mode(0o600))
            .map_err(io_error)?;
        drop(file);
        let conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.execute_batch(SCHEMA)?;
        let version: Option<String> = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'schema_version'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let mut conn = conn;
        match version.as_deref() {
            None => {
                let tx = conn.transaction()?;
                tx.execute(
                    "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)",
                    [SCHEMA_VERSION],
                )?;
                tx.execute(
                    "INSERT INTO meta (key, value) VALUES ('events_since_ms', ?1)",
                    [now_ms.to_string()],
                )?;
                record_untracked_mails(&tx)?;
                tx.commit()?;
            }
            Some(SCHEMA_VERSION) => {
                let tx = conn.transaction()?;
                record_untracked_mails(&tx)?;
                tx.commit()?;
            }
            Some("2") => migrate_from_v2(&mut conn, now_ms)?,
            Some("1") => {
                migrate_from_v1(&mut conn)?;
                migrate_from_v2(&mut conn, now_ms)?;
            }
            Some(other) => return Err(StoreError::Version(other.to_owned())),
        }
        add_enabled_column(&mut conn)?;
        add_source_columns(&mut conn)?;
        Ok(Self { conn })
    }

    /// Reads the whole saved state; an empty file yields the default snapshot.
    pub fn load(&self) -> Result<Snapshot, StoreError> {
        let meta = |key: &str| -> Result<Option<String>, StoreError> {
            Ok(self
                .conn
                .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
                .optional()?)
        };
        let generation = meta("generation")?
            .map(|v| v.parse::<u64>().map_err(|_| StoreError::Range))
            .transpose()?
            .unwrap_or(0);
        let latest_approved = match (meta("latest_kind")?, meta("latest_revision")?) {
            (Some(kind), Some(revision)) => Some(Approved {
                kind,
                revision: revision.parse().map_err(|_| StoreError::Range)?,
            }),
            _ => None,
        };

        let mut workflows = Vec::new();
        let mut stmt = self.conn.prepare(
            "SELECT kind, revision, definition, enabled FROM workflows ORDER BY revision",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            workflows.push(StoredWorkflow {
                kind: row.get(0)?,
                revision: to_u64(row.get(1)?)?,
                definition: serde_json::from_str(&row.get::<_, String>(2)?)?,
                enabled: row.get::<_, i64>(3)? != 0,
            });
        }

        let mut mails = Vec::new();
        let mut stmt = self.conn.prepare(
            "SELECT message_id, sender, subject, date, body_excerpt, classification, error,
             account_id, source_folder, source_locator FROM mails ORDER BY position",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            mails.push(StoredMail {
                message_id: row.get(0)?,
                sender: row.get(1)?,
                subject: row.get(2)?,
                date: row.get(3)?,
                body_excerpt: row.get(4)?,
                classification: row
                    .get::<_, Option<String>>(5)?
                    .map(|text| serde_json::from_str(&text))
                    .transpose()?,
                error: row.get(6)?,
                account_id: row.get(7)?,
                source: match (row.get(8)?, row.get(9)?) {
                    (Some(folder_path), Some(locator)) => Some(MailSource {
                        folder_path,
                        locator,
                    }),
                    _ => None,
                },
            });
        }

        let mut processed = Vec::new();
        let mut stmt = self
            .conn
            .prepare("SELECT revision, message_id FROM processed ORDER BY revision, message_id")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            processed.push((to_u64(row.get(0)?)?, row.get(1)?));
        }

        Ok(Snapshot {
            generation,
            latest_approved,
            workflows,
            mails,
            processed,
            tasks: self.json_list("tasks")?,
            notifications: self.json_list("notifications")?,
            trace: self.json_list("trace")?,
        })
    }

    /// The start of the event log, in milliseconds since the Unix epoch: events before it were not
    /// recorded, so their time is unknown.
    pub fn tracking_since_ms(&self) -> Result<i64, StoreError> {
        self.conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'events_since_ms'",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .ok_or(StoreError::NoTrackingStart)?
            .parse()
            .map_err(|_| StoreError::Range)
    }

    /// The identities of the mails that may have been read before the event log started: their
    /// first read and number of reads are unknown. Recorded once, when the file is created (none),
    /// upgraded from version 2 (every mail it held), or first opened by a build that records them
    /// (every mail it held, since such a file cannot tell which mails predate its log).
    pub fn untracked_mails(&self) -> Result<HashSet<String>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT message_id FROM untracked_mails")?;
        let ids = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<_, _>>()?;
        Ok(ids)
    }

    /// Every logged event in the order it was recorded, which a clock set back cannot reorder;
    /// [`Store::events_between`] orders by time instead.
    pub fn events_in_log_order(&self) -> Result<Vec<Event>, StoreError> {
        self.query_events("SELECT at_ms, kind, data FROM events ORDER BY id", [])
    }

    /// The logged events with `start_ms <= at_ms <= end_ms`, oldest first, in the order recorded.
    pub fn events_between(&self, start_ms: i64, end_ms: i64) -> Result<Vec<Event>, StoreError> {
        self.query_events(
            "SELECT at_ms, kind, data FROM events WHERE at_ms >= ?1 AND at_ms <= ?2
             ORDER BY at_ms, id",
            [start_ms, end_ms],
        )
    }

    fn query_events(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
    ) -> Result<Vec<Event>, StoreError> {
        let mut stmt = self.conn.prepare(sql)?;
        let mut rows = stmt.query(params)?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(Event {
                at_ms: row.get(0)?,
                kind: row.get(1)?,
                data: serde_json::from_str(&row.get::<_, String>(2)?)?,
            });
        }
        Ok(out)
    }

    /// The saved simulated tasks, without loading the rest of the state.
    pub fn tasks(&self) -> Result<Vec<Value>, StoreError> {
        self.json_list("tasks")
    }

    /// Replaces the saved state with `snapshot` and appends `events` to the log, in one
    /// transaction: after a failure the file still holds the previous state in full and none of
    /// `events`.
    pub fn save(&mut self, snapshot: &Snapshot, events: &[Event]) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        for event in events {
            tx.execute(
                "INSERT INTO events (at_ms, kind, data) VALUES (?1, ?2, ?3)",
                params![event.at_ms, event.kind, event.data.to_string()],
            )?;
        }
        for table in [
            "workflows",
            "mails",
            "processed",
            "tasks",
            "notifications",
            "trace",
        ] {
            tx.execute(&format!("DELETE FROM {table}"), [])?;
        }
        tx.execute(
            "DELETE FROM meta WHERE key IN ('generation', 'latest_kind', 'latest_revision')",
            [],
        )?;
        tx.execute(
            "INSERT INTO meta (key, value) VALUES ('generation', ?1)",
            [snapshot.generation.to_string()],
        )?;
        if let Some(approved) = &snapshot.latest_approved {
            tx.execute(
                "INSERT INTO meta (key, value) VALUES ('latest_kind', ?1), ('latest_revision', ?2)",
                params![approved.kind, approved.revision.to_string()],
            )?;
        }
        for workflow in &snapshot.workflows {
            tx.execute(
                "INSERT INTO workflows (kind, revision, definition, enabled)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    workflow.kind,
                    to_i64(workflow.revision)?,
                    workflow.definition.to_string(),
                    workflow.enabled
                ],
            )?;
        }
        for (position, mail) in snapshot.mails.iter().enumerate() {
            tx.execute(
                "INSERT INTO mails (position, message_id, sender, subject, date, body_excerpt,
                 classification, error, account_id, source_folder, source_locator)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    to_i64(position as u64)?,
                    mail.message_id,
                    mail.sender,
                    mail.subject,
                    mail.date,
                    mail.body_excerpt,
                    mail.classification.as_ref().map(Value::to_string),
                    mail.error,
                    mail.account_id,
                    mail.source.as_ref().map(|s| &s.folder_path),
                    mail.source.as_ref().map(|s| &s.locator)
                ],
            )?;
        }
        for (revision, message_id) in &snapshot.processed {
            tx.execute(
                "INSERT OR IGNORE INTO processed (revision, message_id) VALUES (?1, ?2)",
                params![to_i64(*revision)?, message_id],
            )?;
        }
        insert_json_list(&tx, "tasks", &snapshot.tasks)?;
        insert_json_list(&tx, "notifications", &snapshot.notifications)?;
        insert_json_list(&tx, "trace", &snapshot.trace)?;
        tx.commit()?;
        Ok(())
    }

    /// Appends `message` to the conversation, durably, on its own: it does not touch the saved
    /// state. Messages keep the order they were appended in, whatever their times.
    pub fn append_message(&self, message: &Message) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO conversation (at_ms, role, text, proposal_id) VALUES (?1, ?2, ?3, ?4)",
            params![
                message.at_ms,
                message.role.as_str(),
                message.text,
                message.proposal_id.map(to_i64).transpose()?
            ],
        )?;
        Ok(())
    }

    /// Appends the assistant `message` presenting a new proposal and records `generation` (its
    /// proposal id) as the last id handed out, in one transaction. A proposal id reaches the
    /// owner in that message and in the coordinator's tool result, both outliving a restart; if
    /// the id were only saved with the next full state, a restart could hand it out again and a
    /// card still showing the old proposal would approve the new one. The stored generation
    /// never goes down.
    pub fn append_proposal_message(
        &self,
        message: &Message,
        generation: u64,
    ) -> Result<(), StoreError> {
        let tx = self.conn.unchecked_transaction()?;
        let stored: Option<String> = tx
            .query_row("SELECT value FROM meta WHERE key = 'generation'", [], |r| {
                r.get(0)
            })
            .optional()?;
        let stored = stored
            .map(|v| v.parse::<u64>().map_err(|_| StoreError::Range))
            .transpose()?
            .unwrap_or(0);
        tx.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('generation', ?1)",
            [stored.max(generation).to_string()],
        )?;
        tx.execute(
            "INSERT INTO conversation (at_ms, role, text, proposal_id) VALUES (?1, ?2, ?3, ?4)",
            params![
                message.at_ms,
                message.role.as_str(),
                message.text,
                message.proposal_id.map(to_i64).transpose()?
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The whole conversation, in the order it was appended. A message with a role this build
    /// does not know (written by a newer one) is left out rather than shown under a wrong role.
    pub fn conversation(&self) -> Result<Vec<Message>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT at_ms, role, text, proposal_id FROM conversation ORDER BY id")?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let Some(role) = Role::parse(&row.get::<_, String>(1)?) else {
                continue;
            };
            out.push(Message {
                at_ms: row.get(0)?,
                role,
                text: row.get(2)?,
                proposal_id: row.get::<_, Option<i64>>(3)?.map(to_u64).transpose()?,
            });
        }
        Ok(out)
    }

    fn json_list(&self, table: &str) -> Result<Vec<Value>, StoreError> {
        let mut stmt = self
            .conn
            .prepare(&format!("SELECT body FROM {table} ORDER BY position"))?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(serde_json::from_str(&row.get::<_, String>(0)?)?);
        }
        Ok(out)
    }
}

/// Version 1 kept one account and named each mail by its source-scoped Thunderbird name,
/// `tb:<len>:<account>:<len>:<folder>:<identity>`. Version 2 records the account and names a mail
/// with an RFC Message-ID by that `rfc:<id>` identity alone, so that the same message read from
/// another account is recognised; Thunderbird-local ids keep the full name. Mails and `processed`
/// marks are renamed together, so a workflow that already acted on a mail does not act again.
/// Names that do not parse are kept as they are, with no account. Runs in one transaction: a
/// failure leaves the version 1 file untouched.
fn migrate_from_v1(conn: &mut Connection) -> Result<(), StoreError> {
    let tx = conn.transaction()?;
    let has_account: bool = tx.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('mails') WHERE name = 'account_id'",
        [],
        |r| r.get::<_, i64>(0).map(|n| n > 0),
    )?;
    if !has_account {
        tx.execute("ALTER TABLE mails ADD COLUMN account_id TEXT", [])?;
    }
    let mails: Vec<(i64, String)> = tx
        .prepare("SELECT position, message_id FROM mails ORDER BY position")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let mut seen = std::collections::HashSet::new();
    for (position, old) in mails {
        let (account, id) = rename_v1(&old);
        if !seen.insert(id.clone()) {
            // Version 1 kept a single read of a single folder, whose names are unique; drop a
            // copy rather than show one mail twice.
            tx.execute("DELETE FROM mails WHERE position = ?1", [position])?;
            continue;
        }
        tx.execute(
            "UPDATE mails SET message_id = ?1, account_id = ?2 WHERE position = ?3",
            params![id, account, position],
        )?;
    }
    let processed: Vec<(i64, String)> = tx
        .prepare("SELECT revision, message_id FROM processed")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    tx.execute("DELETE FROM processed", [])?;
    for (revision, old) in processed {
        tx.execute(
            "INSERT OR IGNORE INTO processed (revision, message_id) VALUES (?1, ?2)",
            params![revision, rename_v1(&old).1],
        )?;
    }
    tx.execute(
        "UPDATE meta SET value = '2' WHERE key = 'schema_version'",
        [],
    )?;
    tx.commit()?;
    Ok(())
}

/// Records, once per file and in the caller's transaction, which saved mails may predate the event
/// log. A file created with the log has none. A version 2 file being upgraded has all of its mails.
/// A version 3 file opened for the first time by a build that records them may hold mails read
/// both before and after its log started, with nothing telling them apart: all of them are
/// recorded, so that no mail is ever shown a first read time or count it may not have. A file that
/// kept only the number of such leading mails has that prefix recorded by identity.
fn record_untracked_mails(tx: &Transaction) -> Result<(), StoreError> {
    let meta = |key: &str| -> Result<Option<String>, StoreError> {
        Ok(tx
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
            .optional()?)
    };
    if meta("untracked_recorded")?.is_some() {
        return Ok(());
    }
    match meta("untracked_mails")? {
        Some(count) => {
            let count: i64 = count.parse().map_err(|_| StoreError::Range)?;
            tx.execute(
                "INSERT OR IGNORE INTO untracked_mails (message_id)
                 SELECT message_id FROM mails WHERE position < ?1 AND message_id != ''",
                [count],
            )?;
        }
        None => {
            tx.execute(
                "INSERT OR IGNORE INTO untracked_mails (message_id)
                 SELECT message_id FROM mails WHERE message_id != ''",
                [],
            )?;
        }
    }
    tx.execute("DELETE FROM meta WHERE key = 'untracked_mails'", [])?;
    tx.execute(
        "INSERT INTO meta (key, value) VALUES ('untracked_recorded', '1')",
        [],
    )?;
    Ok(())
}

/// Version 3 adds the event log. A version 2 file keeps all its data; its mails, tasks and
/// notifications have no recorded time, so the log starts at `now_ms` instead of pretending to
/// know when they happened.
fn migrate_from_v2(conn: &mut Connection, now_ms: i64) -> Result<(), StoreError> {
    let tx = conn.transaction()?;
    tx.execute(
        "INSERT OR REPLACE INTO meta (key, value) VALUES ('events_since_ms', ?1)",
        [now_ms.to_string()],
    )?;
    record_untracked_mails(&tx)?;
    tx.execute(
        "UPDATE meta SET value = ?1 WHERE key = 'schema_version'",
        [SCHEMA_VERSION],
    )?;
    tx.commit()?;
    Ok(())
}

/// Files written before the owner could disable a workflow have no `enabled` column: it is added
/// with every saved workflow enabled, as they all ran until then. Older servers ignore the column.
fn add_enabled_column(conn: &mut Connection) -> Result<(), StoreError> {
    let has_enabled: bool = conn.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('workflows') WHERE name = 'enabled'",
        [],
        |r| r.get::<_, i64>(0).map(|n| n > 0),
    )?;
    if !has_enabled {
        conn.execute(
            "ALTER TABLE workflows ADD COLUMN enabled INTEGER NOT NULL DEFAULT 1",
            [],
        )?;
    }
    Ok(())
}

/// Files written before mails kept where they were read have no `source_folder` and
/// `source_locator` columns: they are added empty, so those mails cannot be fetched again until a
/// read records them; nothing is guessed. Older servers ignore the columns, and a save by one
/// clears them.
fn add_source_columns(conn: &mut Connection) -> Result<(), StoreError> {
    for column in ["source_folder", "source_locator"] {
        let present: bool = conn.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('mails') WHERE name = ?1",
            [column],
            |r| r.get::<_, i64>(0).map(|n| n > 0),
        )?;
        if !present {
            conn.execute(&format!("ALTER TABLE mails ADD COLUMN {column} TEXT"), [])?;
        }
    }
    Ok(())
}

/// `(account, version 2 name)` of a version 1 mail name.
fn rename_v1(old: &str) -> (Option<String>, String) {
    // One length-prefixed field: `<len>:<value>:`, returning the value and the rest.
    fn field(rest: &str) -> Option<(&str, &str)> {
        let (len, rest) = rest.split_once(':')?;
        let len: usize = len.parse().ok()?;
        let value = rest.get(..len)?;
        Some((value, rest.get(len..)?.strip_prefix(':')?))
    }
    let parsed = old.strip_prefix("tb:").and_then(|rest| {
        let (account, rest) = field(rest)?;
        let (_folder, identity) = field(rest)?;
        Some((account, identity))
    });
    match parsed {
        Some((account, identity)) if identity.starts_with("rfc:") => {
            (Some(account.to_owned()), identity.to_owned())
        }
        Some((account, _)) => (Some(account.to_owned()), old.to_owned()),
        None => (None, old.to_owned()),
    }
}

fn insert_json_list(tx: &Transaction<'_>, table: &str, items: &[Value]) -> Result<(), StoreError> {
    let mut stmt = tx.prepare(&format!(
        "INSERT INTO {table} (position, body) VALUES (?1, ?2)"
    ))?;
    for (position, item) in items.iter().enumerate() {
        stmt.execute(params![to_i64(position as u64)?, item.to_string()])?;
    }
    Ok(())
}

fn to_i64(value: u64) -> Result<i64, StoreError> {
    i64::try_from(value).map_err(|_| StoreError::Range)
}

fn to_u64(value: i64) -> Result<u64, StoreError> {
    u64::try_from(value).map_err(|_| StoreError::Range)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Snapshot {
        Snapshot {
            generation: 7,
            latest_approved: Some(Approved {
                kind: "mail".into(),
                revision: 7,
            }),
            workflows: vec![
                StoredWorkflow {
                    kind: "invoice".into(),
                    revision: 3,
                    definition: json!({"id":"invoice","kind":"invoice","steps":[]}),
                    enabled: false,
                },
                StoredWorkflow {
                    kind: "mail".into(),
                    revision: 7,
                    definition: json!({"id":"bank","kind":"mail","steps":[]}),
                    enabled: true,
                },
            ],
            mails: vec![
                StoredMail {
                    message_id: "rfc:m-1@acme.test".into(),
                    account_id: Some("account1".into()),
                    sender: "billing@acme.test".into(),
                    subject: "Facture".into(),
                    date: "2026-12-01T10:00:00Z".into(),
                    body_excerpt: "Montant 42 EUR".into(),
                    classification: Some(json!({
                        "is_invoice": true, "is_payment_receipt": false, "amount": 42.5,
                        "currency": "EUR", "vendor": "Acme", "due_date": null
                    })),
                    error: None,
                    source: Some(MailSource {
                        folder_path: "imap://account1/INBOX".into(),
                        locator: "local-17".into(),
                    }),
                },
                StoredMail {
                    message_id: "m-2".into(),
                    account_id: None,
                    sender: "x@test".into(),
                    subject: "?".into(),
                    date: "2026-12-02T10:00:00Z".into(),
                    body_excerpt: String::new(),
                    classification: None,
                    error: Some("Réponse JSON invalide.".into()),
                    source: None,
                },
            ],
            processed: vec![
                (3, "rfc:m-1@acme.test".into()),
                (7, "rfc:m-1@acme.test".into()),
            ],
            tasks: vec![
                json!({"id":"task-1","title":"Invoice review","status":"done","amount":42.5}),
            ],
            notifications: vec![json!({"delivered":true,"owner":"owner","text":"Invoice"})],
            trace: vec![
                json!({"step":"task","status":"completed","tool":"create_task"}),
                json!({"status":"final_state","tasks":[],"outbox":[]}),
            ],
        }
    }

    #[test]
    fn restores_everything_after_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.sqlite3");
        let snapshot = sample();
        Store::open(&path).unwrap().save(&snapshot, &[]).unwrap();
        let loaded = Store::open(&path).unwrap().load().unwrap();
        assert_eq!(loaded, snapshot);
        let classification = loaded.mails[0].classification.as_ref().unwrap();
        assert_eq!(classification["amount"], 42.5);
        assert_eq!(classification["vendor"], "Acme");
        assert_eq!(loaded.trace[1]["status"], "final_state");
    }

    #[test]
    fn save_replaces_the_previous_state() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("s.sqlite3")).unwrap();
        store.save(&sample(), &[]).unwrap();
        let smaller = Snapshot {
            generation: 8,
            trace: vec![json!({"status":"final_state"})],
            ..Snapshot::default()
        };
        store.save(&smaller, &[]).unwrap();
        assert_eq!(store.load().unwrap(), smaller);
    }

    #[test]
    fn empty_file_loads_default() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("s.sqlite3")).unwrap();
        assert_eq!(store.load().unwrap(), Snapshot::default());
    }

    #[cfg(unix)]
    #[test]
    fn file_is_private_and_directory_created_private() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("nested/withnav-assistant-poc/state.sqlite3");
        Store::open(&path).unwrap().save(&sample(), &[]).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().unwrap()), 0o700);
    }

    #[cfg(unix)]
    #[test]
    fn existing_loose_file_is_narrowed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sqlite3");
        std::fs::write(&path, b"").unwrap();
        std::fs::set_permissions(&path, Permissions::from_mode(0o644)).unwrap();
        Store::open(&path).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn open_failure_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("file");
        std::fs::write(&blocker, b"").unwrap();
        let error = Store::open(&blocker.join("state.sqlite3")).err().unwrap();
        assert!(matches!(error, StoreError::Io { .. }), "{error}");
    }

    #[test]
    fn foreign_schema_version_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sqlite3");
        drop(Store::open(&path).unwrap());
        Connection::open(&path)
            .unwrap()
            .execute(
                "UPDATE meta SET value = '99' WHERE key = 'schema_version'",
                [],
            )
            .unwrap();
        assert!(matches!(Store::open(&path), Err(StoreError::Version(v)) if v == "99"));
    }

    /// The version 1 layout, as released before accounts were recorded.
    const V1_SCHEMA: &str = "
        CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
        CREATE TABLE workflows (kind TEXT PRIMARY KEY, revision INTEGER NOT NULL,
            definition TEXT NOT NULL);
        CREATE TABLE mails (position INTEGER PRIMARY KEY, message_id TEXT NOT NULL,
            sender TEXT NOT NULL, subject TEXT NOT NULL, date TEXT NOT NULL,
            body_excerpt TEXT NOT NULL, classification TEXT, error TEXT);
        CREATE TABLE processed (revision INTEGER NOT NULL, message_id TEXT NOT NULL,
            PRIMARY KEY (revision, message_id));
        CREATE TABLE tasks (position INTEGER PRIMARY KEY, body TEXT NOT NULL);
        CREATE TABLE notifications (position INTEGER PRIMARY KEY, body TEXT NOT NULL);
        CREATE TABLE trace (position INTEGER PRIMARY KEY, body TEXT NOT NULL);
        INSERT INTO meta VALUES ('schema_version', '1'), ('generation', '4'),
            ('latest_kind', 'mail'), ('latest_revision', '4');
        INSERT INTO workflows VALUES ('mail', 4, '{\"id\":\"bank\"}');
        INSERT INTO mails VALUES
            (0, 'tb:8:account1:12:imap://inbox:rfc:inv@acme.test', 'a@acme.test', 'Facture',
                '2026-12-01T10:00:00Z', 'Montant', '{\"is_invoice\":true}', NULL),
            (1, 'tb:8:account1:12:imap://inbox:tb:17', 'b@test', 'Local', '2026-12-02T10:00:00Z',
                '', NULL, 'Réponse JSON invalide.'),
            (2, '', '', '', '2026-12-03T10:00:00Z', '', NULL, 'Mail rejeté');
        INSERT INTO processed VALUES (4, 'tb:8:account1:12:imap://inbox:rfc:inv@acme.test'),
            (4, 'tb:8:account1:12:imap://inbox:tb:17');
        INSERT INTO tasks VALUES (0, '{\"id\":\"task-1\"}');
        INSERT INTO notifications VALUES (0, '{\"text\":\"n\"}');
        INSERT INTO trace VALUES (0, '{\"status\":\"final_state\"}');
    ";

    #[test]
    fn version_1_file_is_migrated_without_loss() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sqlite3");
        Connection::open(&path)
            .unwrap()
            .execute_batch(V1_SCHEMA)
            .unwrap();
        let store = Store::open_at(&path, 42).unwrap();
        assert_eq!(store.tracking_since_ms().unwrap(), 42);
        assert!(store.events_between(i64::MIN, i64::MAX).unwrap().is_empty());
        let loaded = store.load().unwrap();
        let mails: Vec<_> = loaded
            .mails
            .iter()
            .map(|m| {
                (
                    m.message_id.as_str(),
                    m.account_id.as_deref(),
                    m.subject.as_str(),
                )
            })
            .collect();
        assert_eq!(
            mails,
            [
                ("rfc:inv@acme.test", Some("account1"), "Facture"),
                (
                    "tb:8:account1:12:imap://inbox:tb:17",
                    Some("account1"),
                    "Local"
                ),
                ("", None, ""),
            ]
        );
        assert_eq!(
            loaded.mails[0].classification,
            Some(json!({"is_invoice": true}))
        );
        assert_eq!(
            loaded.mails[1].error.as_deref(),
            Some("Réponse JSON invalide.")
        );
        assert_eq!(
            loaded.processed,
            [
                (4, "rfc:inv@acme.test".to_owned()),
                (4, "tb:8:account1:12:imap://inbox:tb:17".to_owned()),
            ]
        );
        assert_eq!(loaded.generation, 4);
        assert_eq!(
            loaded.latest_approved,
            Some(Approved {
                kind: "mail".into(),
                revision: 4
            })
        );
        assert_eq!(loaded.workflows[0].definition, json!({"id": "bank"}));
        // Workflows saved before the owner's switch existed load enabled.
        assert!(loaded.workflows[0].enabled);
        assert_eq!(loaded.tasks, [json!({"id": "task-1"})]);
        assert_eq!(loaded.notifications, [json!({"text": "n"})]);
        assert_eq!(loaded.trace, [json!({"status": "final_state"})]);
        // The file now carries version 3 and opens again without migrating twice.
        let again = Store::open(&path).unwrap().load().unwrap();
        assert_eq!(again, loaded);
        let version: String = Connection::open(&path)
            .unwrap()
            .query_row(
                "SELECT value FROM meta WHERE key = 'schema_version'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
    }

    fn event(at_ms: i64, kind: &str) -> Event {
        Event {
            at_ms,
            kind: kind.into(),
            data: json!({"at": at_ms}),
        }
    }

    #[test]
    fn events_are_selected_within_inclusive_bounds_and_survive_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sqlite3");
        let mut store = Store::open_at(&path, 500).unwrap();
        assert_eq!(store.tracking_since_ms().unwrap(), 500);
        // A new file logs every read of every mail it will hold.
        assert!(store.untracked_mails().unwrap().is_empty());
        store
            .save(
                &sample(),
                &[event(999, "a"), event(1000, "b"), event(1500, "c")],
            )
            .unwrap();
        store
            .save(&sample(), &[event(2000, "d"), event(2001, "e")])
            .unwrap();
        drop(store);
        // A later open neither moves the log start nor loses events.
        let store = Store::open_at(&path, 9_999).unwrap();
        assert_eq!(store.tracking_since_ms().unwrap(), 500);
        let kinds =
            |events: Vec<Event>| -> Vec<String> { events.into_iter().map(|e| e.kind).collect() };
        assert_eq!(
            kinds(store.events_between(1000, 2000).unwrap()),
            ["b", "c", "d"]
        );
        assert_eq!(
            store.events_between(1000, 1000).unwrap(),
            [event(1000, "b")]
        );
        assert!(store.events_between(2002, 3000).unwrap().is_empty());
        assert_eq!(store.tasks().unwrap(), sample().tasks);
    }

    #[test]
    fn a_failed_save_records_no_event() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open_at(&dir.path().join("s.sqlite3"), 0).unwrap();
        store.save(&sample(), &[event(1, "kept")]).unwrap();
        let mut broken = sample();
        // Inserted after the events, so the transaction fails once they are already written.
        broken.workflows[0].revision = u64::MAX;
        assert!(matches!(
            store.save(&broken, &[event(2, "lost")]),
            Err(StoreError::Range)
        ));
        assert_eq!(store.events_between(0, 10).unwrap(), [event(1, "kept")]);
        assert_eq!(store.load().unwrap(), sample());
    }

    #[test]
    fn version_2_file_is_upgraded_without_loss_and_without_invented_times() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sqlite3");
        // A version 2 file: the version 1 layout with accounts recorded.
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(V1_SCHEMA).unwrap();
        conn.execute_batch(
            "ALTER TABLE mails ADD COLUMN account_id TEXT;
             UPDATE mails SET account_id = 'account1' WHERE position = 0;
             UPDATE meta SET value = '2' WHERE key = 'schema_version';",
        )
        .unwrap();
        let before: Vec<String> = conn
            .prepare("SELECT message_id FROM mails ORDER BY position")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        drop(conn);
        let store = Store::open_at(&path, 1_765_000_000_000).unwrap();
        let loaded = store.load().unwrap();
        // Version 2 names are not renamed again.
        let after: Vec<_> = loaded.mails.iter().map(|m| m.message_id.clone()).collect();
        assert_eq!(after, before);
        assert_eq!(loaded.mails[0].account_id.as_deref(), Some("account1"));
        assert_eq!(loaded.tasks, [json!({"id": "task-1"})]);
        assert_eq!(loaded.notifications, [json!({"text": "n"})]);
        assert_eq!(loaded.processed.len(), 2);
        assert_eq!(store.tracking_since_ms().unwrap(), 1_765_000_000_000);
        assert!(store.events_between(i64::MIN, i64::MAX).unwrap().is_empty());
        // Every mail of the upgraded file predates the log; one with no identity cannot be named.
        let untracked: HashSet<String> =
            before.iter().filter(|id| !id.is_empty()).cloned().collect();
        assert_eq!(untracked.len(), 2);
        assert_eq!(store.untracked_mails().unwrap(), untracked);
        drop(store);
        // Opening again keeps the set instead of adding mails read since the upgrade.
        let mut store = Store::open_at(&path, 1_765_000_000_999).unwrap();
        let mut grown = loaded.clone();
        grown.mails.push(StoredMail {
            message_id: "rfc:new@test".into(),
            ..loaded.mails[0].clone()
        });
        store.save(&grown, &[]).unwrap();
        drop(store);
        let store = Store::open_at(&path, 1_765_000_001_000).unwrap();
        assert_eq!(store.untracked_mails().unwrap(), untracked);
    }

    #[test]
    fn version_1_names_are_split_by_their_length_prefixes() {
        // Colons inside the account or folder do not confuse the split.
        assert_eq!(
            rename_v1("tb:3:a:b:8:imap://x:rfc:id@h"),
            (Some("a:b".into()), "rfc:id@h".into())
        );
        assert_eq!(rename_v1("m-1"), (None, "m-1".into()));
        assert_eq!(rename_v1("tb:99:short"), (None, "tb:99:short".into()));
    }

    #[test]
    fn path_override_wins_and_home_is_the_fallback() {
        assert_eq!(
            resolve_path(Some("/x/state.db".into()), Some("/home/u".into())).unwrap(),
            PathBuf::from("/x/state.db")
        );
        assert_eq!(
            resolve_path(Some("".into()), Some("/home/u".into())).unwrap(),
            PathBuf::from("/home/u/.local/share/withnav-assistant-poc/state.sqlite3")
        );
        assert!(matches!(resolve_path(None, None), Err(StoreError::NoPath)));
    }

    fn mail(id: &str) -> StoredMail {
        StoredMail {
            message_id: id.into(),
            account_id: Some("account1".into()),
            sender: "s@test".into(),
            subject: "S".into(),
            date: "2026-12-01T10:00:00Z".into(),
            body_excerpt: String::new(),
            classification: None,
            error: None,
            source: None,
        }
    }

    /// A version 3 file as written before the untracked mails were recorded: one mail, read once
    /// before the log started and once after, with nothing telling the two reads apart.
    fn version_3_without_untracked(path: &Path) {
        let mut store = Store::open_at(path, 1_000).unwrap();
        let snapshot = Snapshot {
            mails: vec![mail("rfc:old@test")],
            ..Snapshot::default()
        };
        let read = Event {
            at_ms: 2_000,
            kind: "mail_read".into(),
            data: json!({"message_id": "rfc:old@test"}),
        };
        store.save(&snapshot, &[read]).unwrap();
        drop(store);
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(
            "DELETE FROM untracked_mails;
             DELETE FROM meta WHERE key IN ('untracked_recorded', 'untracked_mails');",
        )
        .unwrap();
    }

    #[test]
    fn a_version_3_file_without_the_record_counts_every_mail_as_untracked_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sqlite3");
        version_3_without_untracked(&path);
        let mut store = Store::open_at(&path, 3_000).unwrap();
        let old: HashSet<String> = ["rfc:old@test".to_string()].into();
        assert_eq!(store.untracked_mails().unwrap(), old);
        // Later mails are not added, across saves and reopens; nothing else is lost.
        let mut snapshot = store.load().unwrap();
        snapshot.mails.push(mail("rfc:new@test"));
        store.save(&snapshot, &[]).unwrap();
        drop(store);
        let store = Store::open_at(&path, 4_000).unwrap();
        assert_eq!(store.untracked_mails().unwrap(), old);
        assert_eq!(store.load().unwrap(), snapshot);
        assert_eq!(store.tracking_since_ms().unwrap(), 1_000);
        assert_eq!(store.events_in_log_order().unwrap().len(), 1);
    }

    #[test]
    fn a_recorded_count_of_leading_mails_becomes_their_identities() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sqlite3");
        let mut store = Store::open_at(&path, 1_000).unwrap();
        let snapshot = Snapshot {
            mails: vec![mail("rfc:a@test"), mail("rfc:b@test")],
            ..Snapshot::default()
        };
        store.save(&snapshot, &[]).unwrap();
        drop(store);
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "DELETE FROM untracked_mails;
                 DELETE FROM meta WHERE key = 'untracked_recorded';
                 INSERT INTO meta VALUES ('untracked_mails', '1');",
            )
            .unwrap();
        let store = Store::open_at(&path, 2_000).unwrap();
        assert_eq!(
            store.untracked_mails().unwrap(),
            ["rfc:a@test".to_string()].into()
        );
    }

    #[test]
    fn a_proposal_message_records_its_id_as_handed_out_and_never_lowers_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sqlite3");
        let store = Store::open_at(&path, 0).unwrap();
        let message = |id| Message {
            at_ms: 1_000,
            role: Role::Assistant,
            text: format!("Proposition {id}"),
            proposal_id: Some(id),
        };
        store.append_proposal_message(&message(5), 5).unwrap();
        assert_eq!(store.load().unwrap().generation, 5);
        store.append_proposal_message(&message(3), 3).unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!(store.load().unwrap().generation, 5);
        assert_eq!(store.conversation().unwrap(), [message(5), message(3)]);
    }

    #[test]
    fn the_conversation_keeps_its_order_across_saves_and_reopens_and_skips_unknown_roles() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sqlite3");
        let mut store = Store::open_at(&path, 0).unwrap();
        assert!(store.conversation().unwrap().is_empty());
        let owner = Message {
            at_ms: 5_000,
            role: Role::Owner,
            text: "Préviens-moi".into(),
            proposal_id: None,
        };
        // Answered with the clock set back: still after the question.
        let answer = Message {
            at_ms: 4_000,
            role: Role::Assistant,
            text: "Voici".into(),
            proposal_id: Some(3),
        };
        store.append_message(&owner).unwrap();
        store.append_message(&answer).unwrap();
        // Saving the state neither drops nor duplicates the conversation.
        store.save(&sample(), &[]).unwrap();
        drop(store);
        Connection::open(&path)
            .unwrap()
            .execute(
                "INSERT INTO conversation (at_ms, role, text) VALUES (6000, 'system', 'x')",
                [],
            )
            .unwrap();
        let store = Store::open(&path).unwrap();
        assert_eq!(store.conversation().unwrap(), [owner, answer]);
        #[cfg(unix)]
        {
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn an_older_file_gains_an_empty_conversation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sqlite3");
        Connection::open(&path)
            .unwrap()
            .execute_batch(V1_SCHEMA)
            .unwrap();
        let store = Store::open_at(&path, 1).unwrap();
        assert!(store.conversation().unwrap().is_empty());
        let message = Message {
            at_ms: 2,
            role: Role::Owner,
            text: "Bonjour".into(),
            proposal_id: None,
        };
        store.append_message(&message).unwrap();
        assert_eq!(store.load().unwrap().tasks, [json!({"id": "task-1"})]);
        assert_eq!(store.conversation().unwrap(), [message]);
    }

    #[test]
    fn log_order_survives_a_clock_set_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sqlite3");
        let mut store = Store::open_at(&path, 0).unwrap();
        store.save(&sample(), &[event(5_000, "first")]).unwrap();
        store.save(&sample(), &[event(4_000, "second")]).unwrap();
        let kinds =
            |events: Vec<Event>| -> Vec<String> { events.into_iter().map(|e| e.kind).collect() };
        assert_eq!(
            kinds(store.events_in_log_order().unwrap()),
            ["first", "second"]
        );
        // The digest's query stays chronological.
        assert_eq!(
            kinds(store.events_between(0, 10_000).unwrap()),
            ["second", "first"]
        );
    }

    #[test]
    fn a_file_without_mail_sources_gains_empty_ones() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.sqlite3");
        Store::open(&path).unwrap().save(&sample(), &[]).unwrap();
        // As a server from before the columns left it.
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "ALTER TABLE mails DROP COLUMN source_folder; ALTER TABLE mails DROP COLUMN source_locator;",
        )
        .unwrap();
        drop(conn);
        let loaded = Store::open(&path).unwrap().load().unwrap();
        assert!(loaded.mails.iter().all(|m| m.source.is_none()));
        assert_eq!(loaded.mails[0].message_id, "rfc:m-1@acme.test");
        assert!(!format!("{:?}", sample().mails[0]).contains("local-17"));
    }
}
