//! The SQLite connection and schema shared by rules, decisions and validations.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use rusqlite::{Connection, TransactionBehavior};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Database(#[from] rusqlite::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Invalid(String),
}

/// An independent connection to the shared database. The connection sits
/// behind a lock so that the agent loop can hold the store across the awaits of
/// one decision; each call is a short local query.
pub struct PermissionStore {
    pub(crate) connection: std::sync::Mutex<Connection>,
    /// Writes handed to [`Self::detach`] that have not run yet, so that a test
    /// can wait for them instead of polling the table.
    writes_in_flight: std::sync::atomic::AtomicUsize,
    /// Makes rule lookups for this action fail, to exercise failure paths.
    #[cfg(test)]
    pub(crate) fail_action: std::sync::Mutex<Option<String>>,
}

impl PermissionStore {
    pub fn open(data_dir: impl AsRef<Path>) -> Result<Self, Error> {
        std::fs::create_dir_all(data_dir.as_ref())?;
        let connection = Connection::open(data_dir.as_ref().join("withnav.db"))?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        Self::init(connection)
    }

    /// Rewrites the folder of every rule bound to one, in every scope that names a folder, where
    /// `moved` gives a new one, with the file an "Always" names in it; returns how many were
    /// rewritten and how many left as they were.
    /// For a host that moved those folders while nothing else has the database open.
    pub fn relocate_workspaces(
        data_dir: impl AsRef<Path>,
        moved: impl Fn(&Path) -> Option<PathBuf>,
    ) -> Result<(usize, usize), Error> {
        let database = data_dir.as_ref().join("withnav.db");
        if !database.is_file() {
            return Ok((0, 0));
        }
        let mut connection = Connection::open(database)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        // A file that is no database any more has no rule to move: the host keeps the rest.
        if !connection
            .table_exists(None, "permission_rules")
            .unwrap_or(false)
        {
            return Ok((0, 0));
        }
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let rows: Vec<(i64, String, String)> = transaction
            .prepare(
                "SELECT id, scope, scope_value FROM permission_rules
                 WHERE scope IN ('project','agent_workspace') ORDER BY id",
            )?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<Result<_, _>>()?;
        let (mut rewritten, mut unchanged) = (0, 0);
        for (id, scope, value) in rows {
            let new = if scope == "project" {
                match moved(Path::new(&value)) {
                    Some(new) => Some(path_text(&new)?.to_owned()),
                    None => None,
                }
            } else {
                let (agent, workspace): (String, PathBuf) = serde_json::from_str(&value)?;
                match moved(&workspace) {
                    Some(new) => {
                        super::rules::move_file(&transaction, id, &workspace, &new)?;
                        Some(serde_json::to_string(&(
                            agent,
                            path_text(&crate::tools::path_key(&new))?,
                        ))?)
                    }
                    None => None,
                }
            };
            let Some(new) = new else {
                unchanged += 1;
                continue;
            };
            transaction.execute(
                "UPDATE permission_rules SET scope_value=?1 WHERE id=?2",
                (new, id),
            )?;
            rewritten += 1;
        }
        transaction.commit()?;
        Ok((rewritten, unchanged))
    }

    /// A private database that lives as long as the store: an actor built
    /// outside a session starts with no rule and keeps what it learns to itself.
    pub fn in_memory() -> Result<Self, Error> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(connection: Connection) -> Result<Self, Error> {
        connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS permission_rules (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                action TEXT NOT NULL, resource TEXT NOT NULL,
                action_glob TEXT NOT NULL, resource_glob TEXT NOT NULL,
                action_bare_glob TEXT, resource_bare_glob TEXT,
                precision INTEGER NOT NULL,
                effect TEXT NOT NULL CHECK(effect IN ('allow','ask','deny')),
                scope TEXT NOT NULL
                    CHECK(scope IN ('global','project','agent','agent_workspace')),
                scope_value TEXT NOT NULL,
                origin TEXT NOT NULL CHECK(origin IN ('always','manual','flow')),
                created_at TEXT NOT NULL, revoked_at TEXT
            );
            CREATE TABLE IF NOT EXISTS permission_decisions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                time TEXT NOT NULL, session_id TEXT NOT NULL,
                turn_id TEXT NOT NULL, call_id TEXT NOT NULL, request_id TEXT,
                agent TEXT NOT NULL, workspace TEXT NOT NULL, tool TEXT NOT NULL,
                call_snapshot TEXT NOT NULL, command_matches TEXT NOT NULL,
                rule_id INTEGER, effect TEXT CHECK(effect IN ('allow','ask','deny')),
                flow_verdict TEXT, captain_answer TEXT,
                outcome TEXT NOT NULL CHECK(outcome IN
                    ('allowed','denied','pending','cancelled','expired')),
                approved_by TEXT
            );
            CREATE INDEX IF NOT EXISTS permission_decisions_session
                ON permission_decisions(session_id, id);
            CREATE INDEX IF NOT EXISTS permission_decisions_time
                ON permission_decisions(time DESC, id DESC);
            CREATE INDEX IF NOT EXISTS permission_decisions_session_time
                ON permission_decisions(session_id, time DESC, id DESC);",
        )?;
        // Added after the first release of the table: the scope of a rule saved for one agent
        // in one workspace. SQLite cannot change a CHECK in place, so a table created before it
        // is rebuilt once, every row and id kept.
        Self::allow_agent_workspace_scope(&connection)?;
        // Added after the first release of the table: the flow runs behind a
        // decision (run ids and per-node scores), as JSON.
        let has_trace = connection
            .prepare(
                "SELECT 1 FROM pragma_table_info('permission_decisions') WHERE name='flow_trace'",
            )?
            .exists([])?;
        if !has_trace {
            connection.execute(
                "ALTER TABLE permission_decisions ADD COLUMN flow_trace TEXT",
                [],
            )?;
        }
        connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS validations (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                kind TEXT NOT NULL CHECK(kind IN ('skill','flow')),
                name TEXT NOT NULL, location TEXT NOT NULL, content_sha256 TEXT NOT NULL,
                validated_at TEXT NOT NULL, revoked_at TEXT
            );
            CREATE INDEX IF NOT EXISTS validations_current
                ON validations(kind, location, content_sha256) WHERE revoked_at IS NULL;",
        )?;
        Ok(Self::with_connection(connection))
    }

    fn allow_agent_workspace_scope(connection: &Connection) -> Result<(), Error> {
        let current = |connection: &Connection| -> Result<bool, Error> {
            let sql: String = connection.query_row(
                "SELECT sql FROM sqlite_master WHERE type='table' AND name='permission_rules'",
                [],
                |row| row.get(0),
            )?;
            Ok(sql.contains("'agent_workspace'"))
        };
        if current(connection)? {
            return Ok(());
        }
        connection.execute_batch("BEGIN IMMEDIATE")?;
        let rebuilt = (|| -> Result<(), Error> {
            // Another process may have rebuilt it while this one waited for the lock.
            if current(connection)? {
                return Ok(());
            }
            connection.execute_batch(
                "ALTER TABLE permission_rules RENAME TO permission_rules_before_scope;
                 CREATE TABLE permission_rules (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    action TEXT NOT NULL, resource TEXT NOT NULL,
                    action_glob TEXT NOT NULL, resource_glob TEXT NOT NULL,
                    action_bare_glob TEXT, resource_bare_glob TEXT,
                    precision INTEGER NOT NULL,
                    effect TEXT NOT NULL CHECK(effect IN ('allow','ask','deny')),
                    scope TEXT NOT NULL
                        CHECK(scope IN ('global','project','agent','agent_workspace')),
                    scope_value TEXT NOT NULL,
                    origin TEXT NOT NULL CHECK(origin IN ('always','manual','flow')),
                    created_at TEXT NOT NULL, revoked_at TEXT
                 );
                 INSERT INTO permission_rules SELECT * FROM permission_rules_before_scope;
                 DROP TABLE permission_rules_before_scope;",
            )?;
            Ok(())
        })();
        match rebuilt {
            Ok(()) => connection.execute_batch("COMMIT")?,
            Err(error) => {
                let _ = connection.execute_batch("ROLLBACK");
                return Err(error);
            }
        }
        Ok(())
    }

    /// A store over an already opened connection, with nothing in flight.
    pub fn with_connection(connection: Connection) -> Self {
        Self {
            connection: std::sync::Mutex::new(connection),
            writes_in_flight: Default::default(),
            #[cfg(test)]
            fail_action: Default::default(),
        }
    }

    /// Runs `work` on the blocking pool. A query can wait up to the busy
    /// timeout on another connection's write; async code calls the store
    /// through here so that the wait never holds a runtime thread.
    pub async fn run<T: Send + 'static>(
        self: &std::sync::Arc<Self>,
        work: impl FnOnce(&Self) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || work(&store))
            .await
            .map_err(|error| Error::Invalid(format!("permission database task failed: {error}")))?
    }

    /// Like [`Self::run`] for a write nobody waits on. Outside a runtime it
    /// runs inline.
    pub fn detach(self: &std::sync::Arc<Self>, work: impl FnOnce(&Self) + Send + 'static) {
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                self.writes_in_flight
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                DETACHED_WRITES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                // The guard releases the count even if the task is cancelled
                // before it runs, so a waiter is never left waiting forever.
                let store = InFlight::new(self.clone());
                runtime.spawn_blocking(move || {
                    work(&store);
                });
            }
            Err(_) => work(self),
        }
    }

    /// Waits for the writes [`Self::detach`] started to land, for a test that
    /// reads the table right after a call instead of polling it. The writes run
    /// on the blocking pool, so spinning here never holds them up.
    #[cfg(test)]
    pub fn settled(&self) {
        use std::sync::atomic::Ordering;
        while self.writes_in_flight.load(Ordering::SeqCst) > 0 {
            std::thread::yield_now();
        }
    }

    pub(crate) fn db(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.connection.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Keeps a detached write counted while it runs, including when its task is
/// cancelled before it starts.
struct InFlight(std::sync::Arc<PermissionStore>);

impl InFlight {
    fn new(store: std::sync::Arc<PermissionStore>) -> Self {
        Self(store)
    }
}

impl std::ops::Deref for InFlight {
    type Target = PermissionStore;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0
            .writes_in_flight
            .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        DETACHED_WRITES.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Detached decision writes not yet on disk, across every store of the process: the owner waits
/// for them before it releases the database, so a decision made just before shutdown is not lost
/// to the process exiting under a blocking task.
static DETACHED_WRITES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Waits until every detached write has landed, or `deadline` passes; true when none is left.
pub async fn wait_for_detached_writes(deadline: std::time::Duration) -> bool {
    use std::sync::atomic::Ordering;
    let until = tokio::time::Instant::now() + deadline;
    while DETACHED_WRITES.load(Ordering::SeqCst) > 0 {
        if tokio::time::Instant::now() >= until {
            return false;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    true
}

pub(crate) fn path_text(path: &Path) -> Result<&str, Error> {
    path.to_str()
        .ok_or_else(|| Error::Invalid("permission paths must be valid UTF-8".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Given a database whose rules table was created before the agent-in-workspace scope, with a
    //   rule in it
    // When the store opens it
    // Then the table accepts the new scope, and the old rule keeps its id and content
    #[test]
    fn an_older_rules_table_accepts_the_agent_in_workspace_scope() {
        use crate::permission::rules::{Effect, RuleFilter, RuleOrigin, RuleScope};
        let dir = tempfile::tempdir().unwrap();
        {
            let connection = Connection::open(dir.path().join("withnav.db")).unwrap();
            connection
                .execute_batch(
                    "CREATE TABLE permission_rules (
                        id INTEGER PRIMARY KEY AUTOINCREMENT,
                        action TEXT NOT NULL, resource TEXT NOT NULL,
                        action_glob TEXT NOT NULL, resource_glob TEXT NOT NULL,
                        action_bare_glob TEXT, resource_bare_glob TEXT,
                        precision INTEGER NOT NULL,
                        effect TEXT NOT NULL CHECK(effect IN ('allow','ask','deny')),
                        scope TEXT NOT NULL CHECK(scope IN ('global','project','agent')),
                        scope_value TEXT NOT NULL,
                        origin TEXT NOT NULL CHECK(origin IN ('always','manual','flow')),
                        created_at TEXT NOT NULL, revoked_at TEXT
                    );
                    INSERT INTO permission_rules VALUES (7, 'read', 'x', 'read', 'x', NULL, NULL,
                        1, 'allow', 'agent', 'build', 'manual', '2026-01-01T00:00:00Z', NULL);",
                )
                .unwrap();
        }
        let store = PermissionStore::open(dir.path()).unwrap();
        let before = store.list(&RuleFilter::default()).unwrap();
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].id, 7);
        assert_eq!(before[0].scope, RuleScope::Agent("build".into()));
        let scope = crate::permission::rules::agent_in_workspace("budget", dir.path()).unwrap();
        let added = store
            .add(
                "write",
                "f",
                Effect::Allow,
                scope.clone(),
                RuleOrigin::Always,
            )
            .unwrap();
        assert!(added.id > 7);
        assert_eq!(added.scope, scope);
        drop(store);
        assert_eq!(
            PermissionStore::open(dir.path())
                .unwrap()
                .list(&RuleFilter::default())
                .unwrap()
                .len(),
            2
        );
    }

    // Given a decision write still running on the blocking pool
    // When the owner waits for detached writes before releasing the database
    // Then the wait ends only once the row is on disk
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn waiting_for_detached_writes_returns_after_they_land() {
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(PermissionStore::open(dir.path()).unwrap());
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        store.detach(move |store| {
            started_tx.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(200));
            store
                .db()
                .execute_batch("CREATE TABLE late_write (id INTEGER)")
                .unwrap();
        });
        started_rx.recv().unwrap();
        assert!(wait_for_detached_writes(std::time::Duration::from_secs(5)).await);
        let reopened = PermissionStore::open(dir.path()).unwrap();
        let tables: i64 = reopened
            .db()
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name = 'late_write'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(tables, 1);
    }

    #[test]
    fn standalone_connections_share_wal_database_without_seeding_rules() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let first = PermissionStore::open(&data).unwrap();
        let second = PermissionStore::open(&data).unwrap();
        let journal: String = first
            .db()
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .unwrap();
        let timeout: i64 = first
            .db()
            .pragma_query_value(None, "busy_timeout", |row| row.get(0))
            .unwrap();
        assert_eq!(journal, "wal");
        assert_eq!(timeout, 5000);
        assert!(
            second
                .list(&super::super::rules::RuleFilter::default())
                .unwrap()
                .is_empty()
        );
        assert!(
            second
                .list_decisions(&super::super::decisions::DecisionFilter::default(), 100)
                .unwrap()
                .is_empty()
        );
    }
}
