//! SQLite connection ownership for the engine. Domain operations will live here.
#![allow(dead_code)] // The runtime and domain repositories are not wired yet.
#![allow(clippy::disallowed_types)] // SQLite types stay inside the store module.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};
use tokio::sync::{mpsc, oneshot};

mod admission;
#[cfg(any(test, all(feature = "test-support", assistant_test_support)))]
pub(crate) mod card_fixture;
pub(crate) mod cards;
pub(crate) mod checkpoint;
pub(crate) mod claim;
#[cfg(any(test, all(feature = "test-support", assistant_test_support)))]
pub(crate) mod crash_fixture;
mod demo;
mod disk;
pub(crate) mod dispatcher;
pub(crate) mod effects;
pub(crate) mod kanban;
#[cfg(any(test, all(feature = "test-support", assistant_test_support)))]
pub(crate) mod m1_fixture;
mod migrations;
pub(crate) mod runs;
#[cfg(test)]
mod settings;
pub(crate) mod views;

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
    #[error(transparent)]
    Migration(#[from] migrations::MigrationError),
    #[error("refused input: {0}")]
    Input(&'static str),
}

type Result<T> = std::result::Result<T, StoreError>;
type Operation = Box<dyn FnOnce(&mut Connection) + Send>;

struct Job {
    queued_at: Instant,
    operation: Operation,
}

#[derive(Default)]
struct Metrics {
    transactions: AtomicU64,
    queue_jobs: AtomicU64,
}

#[derive(Clone)]
pub(crate) struct Store {
    path: Arc<PathBuf>,
    #[cfg(unix)]
    disk_identity: std::result::Result<disk::real::DatabaseIdentity, String>,
    sender: mpsc::Sender<Job>,
    metrics: Arc<Metrics>,
}

impl Store {
    pub(crate) fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_with_capacity(path, QUEUE_CAPACITY)
    }

    fn open_with_capacity(path: impl AsRef<Path>, capacity: usize) -> Result<Self> {
        assert!(capacity > 0, "writer queue capacity must be nonzero");
        let path = path.as_ref().to_owned();
        let mut connection = open_writer(&path)?;
        migrations::migrate(&mut connection, &path)?;
        Self::start_writer(path, connection, capacity)
    }

    fn start_writer(path: PathBuf, connection: Connection, capacity: usize) -> Result<Self> {
        #[cfg(unix)]
        let disk_identity = disk::real::DatabaseIdentity::capture(&connection, &path)
            .map_err(|error| error.to_string());
        drop(open_reader(&path)?);
        let (sender, mut receiver) = mpsc::channel::<Job>(capacity);
        let metrics = Arc::new(Metrics::default());
        let thread_metrics = Arc::clone(&metrics);
        std::thread::Builder::new()
            .name("assistant-sqlite-writer".into())
            .spawn(move || {
                let mut connection = connection;
                while let Some(job) = receiver.blocking_recv() {
                    thread_metrics.queue_jobs.fetch_add(1, Ordering::Relaxed);
                    tracing::info!(
                        queue_delay_us = elapsed_us(job.queued_at),
                        "store writer job dequeued"
                    );
                    (job.operation)(&mut connection);
                }
            })
            .map_err(StoreError::Thread)?;
        Ok(Self {
            path: Arc::new(path),
            #[cfg(unix)]
            disk_identity,
            sender,
            metrics,
        })
    }

    /// Each accepted job is committed before its result is acknowledged. Dropping
    /// the caller after admission does not cancel an already enqueued write.
    async fn write<T, F>(&self, operation: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Transaction<'_>) -> rusqlite::Result<T> + Send + 'static,
    {
        let (reply, response) = oneshot::channel();
        let metrics = Arc::clone(&self.metrics);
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
                metrics.transactions.fetch_add(1, Ordering::Relaxed);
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
            let mut connection = open_reader(&self.path)?;
            let transaction = connection.transaction()?;
            let value = operation(&transaction)?;
            transaction.commit()?;
            Ok(value)
        })();
        self.metrics.transactions.fetch_add(1, Ordering::Relaxed);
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

fn open_writer(path: &Path) -> Result<Connection> {
    let connection = Connection::open(path)?;
    connection.busy_timeout(Duration::ZERO)?;
    // This setting is effective before the first schema page is created.
    connection.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
    connection.pragma_update(None, "journal_mode", "WAL")?;
    configure(&connection, false)?;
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

#[cfg(test)]
mod tests;
