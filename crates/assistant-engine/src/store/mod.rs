//! SQLite connection ownership for the engine. Domain operations will live here.
#![allow(clippy::disallowed_types)] // SQLite types stay inside the store module.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use assistant_core::execution::RunState;
use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};
use tokio::sync::{mpsc, oneshot};

/// The states of a run, under the words `run.state` stores.
pub(crate) const RUN_STATES: &[(&str, RunState)] = &[
    ("held", RunState::Held),
    ("queued", RunState::Queued),
    ("running", RunState::Running),
    ("waiting", RunState::Waiting),
    ("succeeded", RunState::Succeeded),
    ("failed", RunState::Failed),
    ("timed_out", RunState::TimedOut),
    ("stopped", RunState::Stopped),
    ("cancelled", RunState::Cancelled),
];

/// The state a stored word names, if it names one.
pub(crate) fn run_state(word: &str) -> Option<RunState> {
    RUN_STATES
        .iter()
        .find(|(name, _)| *name == word)
        .map(|(_, state)| *state)
}

/// The words of the states a run still leaves.
pub fn unfinished_run_states() -> impl Iterator<Item = &'static str> {
    RUN_STATES
        .iter()
        .filter(|(_, state)| !state.is_finished())
        .map(|(name, _)| *name)
}

/// The two SQL lists the queries are built with: the states a run never leaves, and the others.
/// `RunState::is_finished` is the answer and a test holds both lists to it. A new state also goes
/// into `RunState`, [`RUN_STATES`], the column's `CHECK` and the labels of the clients.
macro_rules! sql_finished_run_states {
    () => {
        "'succeeded','failed','timed_out','stopped','cancelled'"
    };
}
macro_rules! sql_unfinished_run_states {
    () => {
        "'held','queued','running','waiting'"
    };
}

/// The stored words of the effect classes whose call may be made again, as the SQL list recovery
/// is built with. `EffectClass::may_be_made_again` is the answer; a test holds this list to it.
macro_rules! sql_repeatable_effect_classes {
    () => {
        "'read','idempotent'"
    };
}

pub(crate) mod admission;
pub(crate) mod agent_calls;
pub(crate) mod calls;
pub(crate) mod cancel;
#[cfg(any(test, all(feature = "test-support", assistant_test_support)))]
pub(crate) mod card_fixture;
pub(crate) mod cards;
pub(crate) mod checkpoint;
pub(crate) mod claim;
pub(crate) mod clock;
#[cfg(any(test, all(feature = "test-support", assistant_test_support)))]
pub(crate) mod crash_fixture;
pub(crate) mod cron;
pub(crate) mod definitions;
mod disk;
pub(crate) mod displays;
pub(crate) mod drive;
pub(crate) mod effects;
mod extension_actions;
mod extension_messages;
pub use extension_messages::{Outgoing, Posted, Sending};
mod extensions;
mod grants;
mod hand_start;
pub(crate) mod kanban;
pub(crate) mod limits;
#[cfg(any(test, all(feature = "test-support", assistant_test_support)))]
pub(crate) mod m1_fixture;
pub(crate) mod missions;
pub(crate) mod notes;
pub(crate) mod owner_done;
pub(crate) mod persona;
pub(crate) mod restored;
pub(crate) mod retention;
pub(crate) mod retire;
pub(crate) mod runs;
pub(crate) mod seen;
pub(crate) mod settings;
pub(crate) mod simulation;
pub(crate) mod source;
pub(crate) mod timers;
pub(crate) mod views;
pub(crate) mod webhook;
pub(crate) mod workflow_models;
pub(crate) mod workflow_views;

/// The number of `schema.sql`: change it with every change of that file. A database of another
/// number is refused, never converted.
pub const SCHEMA_VERSION: i64 = 40;
const SCHEMA: &str = include_str!("schema.sql");

const QUEUE_CAPACITY: usize = 64;
const JOURNAL_SIZE_LIMIT: i64 = 64 * 1024 * 1024;
const READER_BUSY_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub(crate) enum StoreError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("writer thread: {0}")]
    Thread(std::io::Error),
    #[error("writer stopped before acknowledging the job")]
    WriterStopped,
    #[error("writer job panicked and was rolled back")]
    Panicked,
    #[error("sqlite connection setting {0} does not match the required value")]
    Setting(&'static str),
    #[error(
        "{} comes from another version of Bosco (schema {found}, this one reads {SCHEMA_VERSION}); \
         it is left untouched: run that version again, or start Bosco on a new data directory",
        path.display()
    )]
    Version { path: PathBuf, found: i64 },
    #[error("refused input: {0}")]
    Input(&'static str),
    /// Another `Store::open` (in this or another process) holds the database's writer lock.
    #[error("{0} is open in another process")]
    InUse(PathBuf),
    #[error("writer lock file: {0}")]
    Lock(std::io::Error),
}

impl StoreError {
    /// Whether the cause is a disk with no room left. `SQLITE_IOERR_SHMSIZE` is how SQLite says
    /// it when the shared memory file beside the database cannot grow, which any first read or
    /// write after a start needs (seen in a virtual machine, 2026-12-22).
    pub(crate) fn disk_full(&self) -> bool {
        match self {
            Self::Sqlite(rusqlite::Error::SqliteFailure(failure, _)) => {
                failure.code == rusqlite::ErrorCode::DiskFull
                    || failure.extended_code == rusqlite::ffi::SQLITE_IOERR_SHMSIZE
            }
            Self::Lock(error) | Self::Thread(error) => {
                error.kind() == std::io::ErrorKind::StorageFull
            }
            _ => false,
        }
    }
}

type Result<T> = std::result::Result<T, StoreError>;
type Operation = Box<dyn FnOnce(&mut Connection) + Send>;

struct Job {
    queued_at: Instant,
    operation: Operation,
}

#[cfg(test)]
#[derive(Default)]
struct Metrics {
    enqueued: tokio::sync::watch::Sender<u64>,
}

#[derive(Clone)]
pub(crate) struct Store {
    pub(crate) schedule_changed: Arc<tokio::sync::Notify>,
    path: Arc<PathBuf>,
    #[cfg(unix)]
    disk_identity: std::result::Result<disk::real::DatabaseIdentity, String>,
    sender: mpsc::Sender<Job>,
    /// Write jobs accepted into the writer's queue, so a test can wait until one is queued.
    #[cfg(test)]
    metrics: Arc<Metrics>,
    /// The writer thread, joined by [`Store::close`] on the last handle.
    writer: Arc<std::sync::Mutex<Option<std::thread::JoinHandle<()>>>>,
    /// A private in-memory database, used by replay: every read and write runs on this one
    /// connection under its mutex. No file path, sidecar, writer lock or WAL is ever opened for
    /// it, and it shares no connection or handle with a file-backed store.
    memory: Option<Arc<std::sync::Mutex<Connection>>>,
}

impl Store {
    pub(crate) fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_with_capacity(path, QUEUE_CAPACITY)
    }

    /// Open a private in-memory engine with the production schema, for a replayed preview: no
    /// path, sidecar, writer lock or WAL exists, and all access uses this one connection.
    pub(crate) fn open_memory() -> Result<Self> {
        let mut connection = Connection::open_in_memory()?;
        configure_memory(&connection)?;
        install_schema(&mut connection)?;
        // No writer thread reads this channel; the memory branch of `write` uses the
        // connection directly and never yields a job.
        let (sender, receiver) = mpsc::channel::<Job>(1);
        drop(receiver);
        Ok(Self {
            schedule_changed: Arc::default(),
            path: Arc::new(PathBuf::from(":memory:")),
            #[cfg(unix)]
            disk_identity: Err("in-memory database has no file identity".into()),
            sender,
            #[cfg(test)]
            metrics: Arc::new(Metrics::default()),
            writer: Arc::new(std::sync::Mutex::new(None)),
            memory: Some(Arc::new(std::sync::Mutex::new(connection))),
        })
    }

    /// The engine.db this store writes.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    fn open_with_capacity(path: impl AsRef<Path>, capacity: usize) -> Result<Self> {
        assert!(capacity > 0, "writer queue capacity must be nonzero");
        let path = path.as_ref().to_owned();
        // One writer per database: SQLite alone lets a second process write between this
        // writer's transactions (a seeding command beside a running server, two servers),
        // so every opener first takes an exclusive lock that lives as long as the writer.
        let lock = lock_writer(&path)?;
        let connection = open_writer(&path)?;
        Self::start_writer_holding(path, connection, capacity, Some(lock))
    }

    /// The writer over a connection the caller already opened. Test-only: production goes
    /// through [`Self::start_writer_holding`], which takes the cross-process lock first.
    #[cfg(any(test, all(feature = "test-support", assistant_test_support)))]
    fn start_writer(path: PathBuf, connection: Connection, capacity: usize) -> Result<Self> {
        Self::start_writer_holding(path, connection, capacity, None)
    }

    fn start_writer_holding(
        path: PathBuf,
        connection: Connection,
        capacity: usize,
        lock: Option<WriterLock>,
    ) -> Result<Self> {
        let held = HeldWriter {
            connection,
            _lock: lock,
        };
        #[cfg(unix)]
        let disk_identity = disk::real::DatabaseIdentity::capture(&held.connection, &path)
            .map_err(|error| error.to_string());
        drop(open_reader(&path)?);
        let (sender, mut receiver) = mpsc::channel::<Job>(capacity);
        #[cfg(test)]
        let metrics = Arc::new(Metrics::default());
        let writer = std::thread::Builder::new()
            .name("bosco-sqlite-writer".into())
            .spawn(move || {
                let mut held = held;
                while let Some(job) = receiver.blocking_recv() {
                    tracing::info!(
                        queue_delay_us = elapsed_us(job.queued_at),
                        "store writer job dequeued"
                    );
                    (job.operation)(&mut held.connection);
                }
                drop(held);
            })
            .map_err(StoreError::Thread)?;
        Ok(Self {
            schedule_changed: Arc::default(),
            path: Arc::new(path),
            #[cfg(unix)]
            disk_identity,
            sender,
            #[cfg(test)]
            metrics,
            writer: Arc::new(std::sync::Mutex::new(Some(writer))),
            memory: None,
        })
    }

    /// Stop taking writes and, on the last handle, wait until the writer has closed the
    /// database and released its lock, so the next `open` (here or in another process) finds
    /// it free. Blocks for at most the jobs already queued.
    pub(crate) fn close(self) {
        let Self {
            sender,
            writer,
            memory,
            ..
        } = self;
        drop(sender);
        drop(memory);
        if let Ok(writer) = Arc::try_unwrap(writer)
            && let Some(handle) = writer.into_inner().unwrap_or_else(|e| e.into_inner())
        {
            let _ = handle.join();
        }
    }

    /// Each accepted job is committed before its result is acknowledged. Dropping
    /// the caller after admission does not cancel an already enqueued write.
    pub(crate) async fn write<T, F>(&self, operation: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Transaction<'_>) -> rusqlite::Result<T> + Send + 'static,
    {
        if let Some(memory) = &self.memory {
            let started = Instant::now();
            let span = tracing::info_span!("store.transaction", kind = "write");
            let _entered = span.enter();
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut connection = memory.lock().unwrap_or_else(|e| e.into_inner());
                let transaction =
                    connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
                let value = operation(&transaction)?;
                transaction.commit()?;
                Ok(value)
            }))
            .unwrap_or_else(|_| {
                tracing::error!("store writer job panicked");
                Err(StoreError::Panicked)
            });
            tracing::info!(
                duration_us = elapsed_us(started),
                success = result.is_ok(),
                "store transaction finished"
            );
            return result;
        }
        let (reply, response) = oneshot::channel();
        let job = Job {
            queued_at: Instant::now(),
            operation: Box::new(move |connection| {
                let started = Instant::now();
                let span = tracing::info_span!("store.transaction", kind = "write");
                let _entered = span.enter();
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let transaction =
                        connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
                    let value = operation(&transaction)?;
                    transaction.commit()?;
                    Ok(value)
                }))
                .unwrap_or_else(|_| {
                    tracing::error!("store writer job panicked");
                    Err(StoreError::Panicked)
                });
                tracing::info!(
                    duration_us = elapsed_us(started),
                    success = result.is_ok(),
                    "store transaction finished"
                );
                let _ = reply.send(result);
            }),
        };
        self.sender
            .send(job)
            .await
            .map_err(|_| StoreError::WriterStopped)?;
        #[cfg(test)]
        self.metrics.enqueued.send_modify(|count| *count += 1);
        response.await.map_err(|_| StoreError::WriterStopped)?
    }

    /// Copy the write-ahead log back into the database and empty it, so content a purge erased
    /// is not left in older copies of its pages there. Not blocking: when a reader still uses
    /// the log, it is kept and `false` returned.
    pub(crate) async fn truncate_wal(&self) -> Result<bool> {
        if self.memory.is_some() {
            return Ok(true);
        }
        let (reply, response) = oneshot::channel();
        // A checkpoint cannot run inside a transaction, so this job does not go through `write`.
        let job = Job {
            queued_at: Instant::now(),
            operation: Box::new(move |connection| {
                let busy = connection
                    .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                        row.get::<_, i64>(0)
                    })
                    .map_err(StoreError::from);
                let _ = reply.send(busy.map(|busy| busy == 0));
            }),
        };
        self.sender
            .send(job)
            .await
            .map_err(|_| StoreError::WriterStopped)?;
        response.await.map_err(|_| StoreError::WriterStopped)?
    }

    /// Runs a short, consistent snapshot. Async callers must use a blocking thread.
    fn read<T>(
        &self,
        operation: impl FnOnce(&Transaction<'_>) -> rusqlite::Result<T>,
    ) -> Result<T> {
        let started = Instant::now();
        let span = tracing::info_span!("store.transaction", kind = "read");
        let _entered = span.enter();
        let result = (|| {
            if let Some(memory) = &self.memory {
                let mut connection = memory.lock().unwrap_or_else(|e| e.into_inner());
                let transaction = connection.transaction()?;
                let value = operation(&transaction)?;
                transaction.commit()?;
                Ok(value)
            } else {
                let mut connection = open_reader(&self.path)?;
                let transaction = connection.transaction()?;
                let value = operation(&transaction)?;
                transaction.commit()?;
                Ok(value)
            }
        })();
        tracing::info!(
            duration_us = elapsed_us(started),
            success = result.is_ok(),
            "store transaction finished"
        );
        result
    }
}

fn elapsed_us(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX)
}

/// The writer's connection with the lock that guards it. Fields drop in declaration order, so
/// on every path (a normal stop, a failed reader check, a failed thread spawn) the connection is
/// closed before the lock is released and no other opener can see the database still in use.
struct HeldWriter {
    connection: Connection,
    _lock: Option<WriterLock>,
}

/// The exclusive writer lock on `<database>.lock`, held from a successful `try_lock` until
/// dropped. Dropping unlocks explicitly before closing the file: a process forked by another
/// thread while the lock is held shares its open file description until that child execs or
/// exits, so closing alone would leave the database `InUse` for as long as the child lives
/// (the cause of intermittent `InUse` reopen failures in parallel tests, 2026-12).
/// The operating system still releases it when its holder exits, even when killed.
struct WriterLock(std::fs::File);

impl Drop for WriterLock {
    fn drop(&mut self) {
        if let Err(error) = self.0.unlock() {
            tracing::error!(%error, "engine database writer lock was not released");
        }
    }
}

/// Takes the writer lock, refused at once while another holder lives.
fn lock_writer(path: &Path) -> Result<WriterLock> {
    let mut lock_path = path.as_os_str().to_owned();
    lock_path.push(".lock");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .map_err(StoreError::Lock)?;
    match file.try_lock() {
        Ok(()) => Ok(WriterLock(file)),
        Err(std::fs::TryLockError::WouldBlock) => Err(StoreError::InUse(path.to_owned())),
        Err(std::fs::TryLockError::Error(error)) => Err(StoreError::Lock(error)),
    }
}

fn schema_version(connection: &Connection) -> rusqlite::Result<i64> {
    connection.pragma_query_value(None, "user_version", |row| row.get(0))
}

/// Creates the schema in an empty database; one that already has it is left as it is.
fn install_schema(connection: &mut Connection) -> Result<()> {
    if schema_version(connection)? == SCHEMA_VERSION {
        return Ok(());
    }
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(SCHEMA)?;
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    Ok(tx.commit()?)
}

pub(crate) fn open_writer(path: &Path) -> Result<Connection> {
    let mut connection = Connection::open(path)?;
    connection.busy_timeout(Duration::ZERO)?;
    // Refused before any setting below writes to the file.
    let found = schema_version(&connection)?;
    if found != 0 && found != SCHEMA_VERSION {
        return Err(StoreError::Version {
            path: path.to_owned(),
            found,
        });
    }
    // This setting is effective before the first schema page is created.
    connection.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
    connection.pragma_update(None, "journal_mode", "WAL")?;
    // Overwritten and deleted content is zeroed instead of lingering in free space, so what the
    // retention purge erases cannot be read back from the file.
    connection.pragma_update(None, "secure_delete", "ON")?;
    let secure: i64 = connection.pragma_query_value(None, "secure_delete", |row| row.get(0))?;
    if secure != 1 {
        return Err(StoreError::Setting("secure_delete"));
    }
    configure(&connection, false)?;
    install_schema(&mut connection)?;
    Ok(connection)
}

fn open_reader(path: &Path) -> Result<Connection> {
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    connection.busy_timeout(READER_BUSY_TIMEOUT)?;
    configure(&connection, true)?;
    Ok(connection)
}

fn configure_memory(connection: &Connection) -> Result<()> {
    connection.pragma_update(None, "foreign_keys", "ON")?;
    let foreign_keys: i64 =
        connection.pragma_query_value(None, "foreign_keys", |row| row.get(0))?;
    if foreign_keys != 1 {
        return Err(StoreError::Setting("foreign_keys"));
    }
    Ok(())
}

fn configure(connection: &Connection, reader: bool) -> Result<()> {
    connection.pragma_update(None, "synchronous", "FULL")?;
    connection.pragma_update(None, "foreign_keys", "ON")?;
    connection.pragma_update(None, "journal_size_limit", JOURNAL_SIZE_LIMIT)?;
    let journal: String = connection.pragma_query_value(None, "journal_mode", |row| row.get(0))?;
    if !journal.eq_ignore_ascii_case("wal") {
        return Err(StoreError::Setting("journal_mode"));
    }
    for (name, expected) in [
        ("synchronous", 2),
        ("foreign_keys", 1),
        ("auto_vacuum", 2),
        ("journal_size_limit", JOURNAL_SIZE_LIMIT),
        (
            "busy_timeout",
            if reader {
                READER_BUSY_TIMEOUT.as_millis() as i64
            } else {
                0
            },
        ),
    ] {
        let actual: i64 = connection.pragma_query_value(None, name, |row| row.get(0))?;
        if actual != expected {
            return Err(StoreError::Setting(name));
        }
    }
    Ok(())
}

/// Runs `sql` on `path`'s engine.db through a connection of its own, as another process would,
/// from code that cannot wait on the store's writer (a driver hook, which is synchronous).
#[cfg(test)]
pub(crate) fn execute_beside_for_test(path: &std::path::Path, sql: &str) {
    let db = rusqlite::Connection::open(path).unwrap();
    db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    db.execute_batch(sql).unwrap();
}

/// Raw SQL for tests outside the store that set up rows no store operation writes.
#[cfg(test)]
impl Store {
    pub(crate) async fn execute_batch_for_test(&self, sql: String) {
        self.write(move |tx| tx.execute_batch(&sql)).await.unwrap();
    }

    /// Occupy the writer until `release` receives or closes; `started` is sent once it holds it,
    /// so jobs queued afterwards wait behind it.
    pub(crate) async fn hold_writer_for_test(
        &self,
        started: tokio::sync::oneshot::Sender<()>,
        release: std::sync::mpsc::Receiver<()>,
    ) {
        self.write(move |_| {
            let _ = started.send(());
            let _ = release.recv();
            Ok(())
        })
        .await
        .unwrap();
    }

    /// How many write jobs entered the writer's queue so far.
    #[cfg(test)]
    pub(crate) fn enqueued_for_test(&self) -> u64 {
        *self.metrics.enqueued.borrow()
    }

    /// Wait until more than `seen` write jobs have entered the writer's queue.
    #[cfg(test)]
    pub(crate) async fn wait_enqueued_for_test(&self, seen: u64) {
        let mut watch = self.metrics.enqueued.subscribe();
        watch.wait_for(|count| *count > seen).await.unwrap();
    }

    pub(crate) fn text_for_test(&self, sql: &'static str) -> Option<String> {
        self.read(|tx| tx.query_row(sql, [], |r| r.get(0))).unwrap()
    }
}

#[cfg(test)]
mod tests;
