//! PROTOTYPE persistence for `assistant-poc`: one private SQLite file that keeps approved workflows,
//! mails already read with their classification, simulated tasks and notifications, the last trace
//! and the replay bookkeeping, so that a restart does not lose them.
//!
//! The file is named after the prototype and lives apart from WithNav's own databases; deleting it
//! (see [`default_path`]) wipes everything the prototype remembers. The store knows nothing of the
//! server's types: workflows, classifications, tasks, notifications and trace entries are kept as
//! the JSON the server hands over, and the server validates them again when it loads them.

use std::{
    ffi::OsString,
    fs::{DirBuilder, OpenOptions, Permissions},
    io,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    time::Duration,
};

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::Value;

/// Environment variable that replaces the default state file path.
pub const PATH_ENV: &str = "ASSISTANT_POC_STATE_DB";
/// Directory under `~/.local/share` holding the prototype's state.
pub const DIR_NAME: &str = "withnav-assistant-poc";
/// File name of the state database inside [`DIR_NAME`].
pub const FILE_NAME: &str = "state.sqlite3";

const SCHEMA_VERSION: &str = "1";

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS workflows (
    kind TEXT PRIMARY KEY,
    revision INTEGER NOT NULL,
    definition TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS mails (
    position INTEGER PRIMARY KEY,
    message_id TEXT NOT NULL,
    sender TEXT NOT NULL,
    subject TEXT NOT NULL,
    date TEXT NOT NULL,
    body_excerpt TEXT NOT NULL,
    classification TEXT,
    error TEXT
);
CREATE TABLE IF NOT EXISTS processed (
    revision INTEGER NOT NULL,
    message_id TEXT NOT NULL,
    PRIMARY KEY (revision, message_id)
);
CREATE TABLE IF NOT EXISTS tasks (position INTEGER PRIMARY KEY, body TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS notifications (position INTEGER PRIMARY KEY, body TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS trace (position INTEGER PRIMARY KEY, body TEXT NOT NULL);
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
}

/// A workflow the owner approved, with the proposal id it was approved under.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredWorkflow {
    pub kind: String,
    pub revision: u64,
    pub definition: Value,
}

/// A mail already read. Only the body excerpt that replay feeds to `mail` workflows is kept; the
/// full body and the exact model input are not stored.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredMail {
    pub message_id: String,
    pub sender: String,
    pub subject: String,
    pub date: String,
    pub body_excerpt: String,
    pub classification: Option<Value>,
    pub error: Option<String>,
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
        let io_error = |source| StoreError::Io {
            path: path.to_owned(),
            source,
        };
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty())
            && !parent.exists()
        {
            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)
                .map_err(io_error)?;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(path)
            .map_err(io_error)?;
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
        match version {
            None => {
                conn.execute(
                    "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)",
                    [SCHEMA_VERSION],
                )?;
            }
            Some(version) if version == SCHEMA_VERSION => {}
            Some(version) => return Err(StoreError::Version(version)),
        }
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
        let mut stmt = self
            .conn
            .prepare("SELECT kind, revision, definition FROM workflows ORDER BY revision")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            workflows.push(StoredWorkflow {
                kind: row.get(0)?,
                revision: to_u64(row.get(1)?)?,
                definition: serde_json::from_str(&row.get::<_, String>(2)?)?,
            });
        }

        let mut mails = Vec::new();
        let mut stmt = self.conn.prepare(
            "SELECT message_id, sender, subject, date, body_excerpt, classification, error
             FROM mails ORDER BY position",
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

    /// Replaces the saved state with `snapshot` in one transaction: after a failure the file still
    /// holds the previous state in full.
    pub fn save(&mut self, snapshot: &Snapshot) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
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
                "INSERT INTO workflows (kind, revision, definition) VALUES (?1, ?2, ?3)",
                params![
                    workflow.kind,
                    to_i64(workflow.revision)?,
                    workflow.definition.to_string()
                ],
            )?;
        }
        for (position, mail) in snapshot.mails.iter().enumerate() {
            tx.execute(
                "INSERT INTO mails (position, message_id, sender, subject, date, body_excerpt,
                 classification, error) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    to_i64(position as u64)?,
                    mail.message_id,
                    mail.sender,
                    mail.subject,
                    mail.date,
                    mail.body_excerpt,
                    mail.classification.as_ref().map(Value::to_string),
                    mail.error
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
                },
                StoredWorkflow {
                    kind: "mail".into(),
                    revision: 7,
                    definition: json!({"id":"bank","kind":"mail","steps":[]}),
                },
            ],
            mails: vec![
                StoredMail {
                    message_id: "m-1".into(),
                    sender: "billing@acme.test".into(),
                    subject: "Facture".into(),
                    date: "2026-12-01T10:00:00Z".into(),
                    body_excerpt: "Montant 42 EUR".into(),
                    classification: Some(json!({
                        "is_invoice": true, "is_payment_receipt": false, "amount": 42.5,
                        "currency": "EUR", "vendor": "Acme", "due_date": null
                    })),
                    error: None,
                },
                StoredMail {
                    message_id: "m-2".into(),
                    sender: "x@test".into(),
                    subject: "?".into(),
                    date: "2026-12-02T10:00:00Z".into(),
                    body_excerpt: String::new(),
                    classification: None,
                    error: Some("Réponse JSON invalide.".into()),
                },
            ],
            processed: vec![(3, "m-1".into()), (7, "m-1".into())],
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
        Store::open(&path).unwrap().save(&snapshot).unwrap();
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
        store.save(&sample()).unwrap();
        let smaller = Snapshot {
            generation: 8,
            trace: vec![json!({"status":"final_state"})],
            ..Snapshot::default()
        };
        store.save(&smaller).unwrap();
        assert_eq!(store.load().unwrap(), smaller);
    }

    #[test]
    fn empty_file_loads_default() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("s.sqlite3")).unwrap();
        assert_eq!(store.load().unwrap(), Snapshot::default());
    }

    #[test]
    fn file_is_private_and_directory_created_private() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("nested/withnav-assistant-poc/state.sqlite3");
        Store::open(&path).unwrap().save(&sample()).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().unwrap()), 0o700);
    }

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
}
