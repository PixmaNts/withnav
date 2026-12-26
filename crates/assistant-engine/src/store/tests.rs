use super::*;
use std::sync::{Mutex, mpsc as std_mpsc};
use tracing::{
    Event, Subscriber,
    field::{Field, Visit},
};
use tracing_subscriber::{Layer, layer::Context, prelude::*};

#[tokio::test]
async fn connection_pragmas_hold() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let store = Store::open(&path).unwrap();
    store.write(|tx| {
        tx.execute_batch("CREATE TABLE parent (id INTEGER PRIMARY KEY); CREATE TABLE child (parent INTEGER REFERENCES parent(id));")?;
        Ok(())
    }).await.unwrap();
    for _ in 0..2 {
        let reader = open_reader(&path).unwrap();
        assert!(reader.execute("INSERT INTO parent VALUES (1)", []).is_err());
        assert_eq!(
            reader
                .pragma_query_value(None, "busy_timeout", |r| r.get::<_, i64>(0))
                .unwrap(),
            5000
        );
    }
    assert!(
        store
            .write(|tx| {
                tx.execute("INSERT INTO child VALUES (9)", [])?;
                Ok(())
            })
            .await
            .is_err()
    );
    let writer_settings = store
        .write(|tx| {
            let mut values = Vec::new();
            for name in [
                "synchronous",
                "foreign_keys",
                "auto_vacuum",
                "journal_size_limit",
                "busy_timeout",
            ] {
                values.push(tx.pragma_query_value(None, name, |r| r.get::<_, i64>(0))?);
            }
            Ok(values)
        })
        .await
        .unwrap();
    assert_eq!(writer_settings, vec![2, 1, 2, JOURNAL_SIZE_LIMIT, 0]);
    store
        .read(|tx| {
            assert_eq!(
                tx.pragma_query_value(None, "synchronous", |r| r.get::<_, i64>(0))?,
                2
            );
            assert_eq!(
                tx.pragma_query_value(None, "foreign_keys", |r| r.get::<_, i64>(0))?,
                1
            );
            assert_eq!(
                tx.pragma_query_value(None, "auto_vacuum", |r| r.get::<_, i64>(0))?,
                2
            );
            assert_eq!(
                tx.pragma_query_value(None, "journal_size_limit", |r| r.get::<_, i64>(0))?,
                JOURNAL_SIZE_LIMIT
            );
            assert_eq!(
                tx.pragma_query_value(None, "journal_mode", |r| r.get::<_, String>(0))?
                    .to_lowercase(),
                "wal"
            );
            Ok(())
        })
        .unwrap();
}

#[tokio::test]
async fn commits_are_acknowledged_and_failures_roll_back() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("engine.db")).unwrap();
    store
        .write(|tx| {
            tx.execute_batch("CREATE TABLE items (id INTEGER PRIMARY KEY)")?;
            Ok(())
        })
        .await
        .unwrap();
    store
        .write(|tx| {
            tx.execute("INSERT INTO items VALUES (1)", [])?;
            Ok(())
        })
        .await
        .unwrap();
    assert!(
        store
            .write(|tx| {
                tx.execute("INSERT INTO items VALUES (2)", [])?;
                tx.execute("INSERT INTO items VALUES (1)", [])?;
                Ok(())
            })
            .await
            .is_err()
    );
    let count = store
        .read(|tx| tx.query_row("SELECT count(*) FROM items", [], |row| row.get::<_, u32>(0)))
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn panicking_job_rolls_back_and_writer_continues() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("engine.db")).unwrap();
    store
        .write(|tx| {
            tx.execute_batch("CREATE TABLE items (id INTEGER PRIMARY KEY)")?;
            Ok(())
        })
        .await
        .unwrap();
    let result = store
        .write(|tx| -> rusqlite::Result<()> {
            tx.execute("INSERT INTO items VALUES (1)", [])?;
            panic!("deliberate test panic");
        })
        .await;
    assert!(matches!(result, Err(StoreError::Panicked)));
    store
        .write(|tx| {
            tx.execute("INSERT INTO items VALUES (2)", [])?;
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(
        store
            .read(|tx| tx.query_row("SELECT sum(id) FROM items", [], |r| r.get::<_, i64>(0)))
            .unwrap(),
        2
    );
}

#[test]
fn incompatible_database_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("CREATE TABLE existing (id INTEGER)")
        .unwrap();
    drop(conn);
    assert!(matches!(
        Store::open(path),
        Err(StoreError::Setting("auto_vacuum"))
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bounded_queue_applies_backpressure_and_drains_cancelled_callers() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_with_capacity(dir.path().join("engine.db"), 1).unwrap();
    store
        .write(|tx| {
            tx.execute_batch("CREATE TABLE items (id INTEGER PRIMARY KEY)")?;
            Ok(())
        })
        .await
        .unwrap();
    let (started_tx, started_rx) = std_mpsc::channel();
    let (release_tx, release_rx) = std_mpsc::channel();
    let first_store = store.clone();
    let first = tokio::spawn(async move {
        first_store
            .write(move |tx| {
                started_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                tx.execute("INSERT INTO items VALUES (1)", [])?;
                Ok(())
            })
            .await
    });
    started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let queued_store = store.clone();
    let queued = tokio::spawn(async move {
        queued_store
            .write(|tx| {
                tx.execute("INSERT INTO items VALUES (2)", [])?;
                Ok(())
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        while store.sender.capacity() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(matches!(
        store.sender.try_reserve(),
        Err(tokio::sync::mpsc::error::TrySendError::Full(()))
    ));
    queued.abort();
    let pending_store = store.clone();
    let pending = tokio::spawn(async move {
        pending_store
            .write(|tx| {
                tx.execute("INSERT INTO items VALUES (3)", [])?;
                Ok(())
            })
            .await
    });
    tokio::task::yield_now().await;
    assert!(!pending.is_finished());
    pending.abort();
    assert!(pending.await.unwrap_err().is_cancelled());
    release_tx.send(()).unwrap();
    first.await.unwrap().unwrap();
    store
        .write(|tx| {
            tx.execute("INSERT INTO items VALUES (4)", [])?;
            Ok(())
        })
        .await
        .unwrap();
    let count = store
        .read(|tx| tx.query_row("SELECT count(*) FROM items", [], |r| r.get::<_, i64>(0)))
        .unwrap();
    assert_eq!(count, 3);
    assert_eq!(
        store
            .read(
                |tx| tx.query_row("SELECT count(*) FROM items WHERE id = 3", [], |r| r
                    .get::<_, i64>(0))
            )
            .unwrap(),
        0
    );
}

#[derive(Clone)]
struct Capture(Arc<Mutex<Vec<String>>>);
struct Fields(String);
impl Visit for Fields {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.0.push_str(&format!("{}={value:?} ", field.name()));
    }
}
impl<S: Subscriber> Layer<S> for Capture {
    fn on_new_span(
        &self,
        attrs: &tracing::span::Attributes<'_>,
        _: &tracing::Id,
        _: Context<'_, S>,
    ) {
        if attrs.metadata().name() == "store.transaction" {
            let mut fields = Fields(String::new());
            attrs.record(&mut fields);
            self.0.lock().unwrap().push(format!("span {}", fields.0));
        }
    }
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        let mut fields = Fields(String::new());
        event.record(&mut fields);
        self.0.lock().unwrap().push(fields.0);
    }
}

#[tokio::test(flavor = "current_thread")]
async fn store_metrics_cover_transactions() {
    // Tracing caches callsite interest process-wide. A scoped subscriber can
    // miss events when another parallel test reaches the same callsite first.
    const CHILD: &str = "BOSCO_STORE_METRICS_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "store::tests::store_metrics_cover_transactions",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    }
    let events = Arc::new(Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::registry().with(Capture(Arc::clone(&events)));
    tracing::subscriber::set_global_default(subscriber).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("engine.db")).unwrap();
    store
        .write(|tx| {
            tx.execute_batch("CREATE TABLE t (id INTEGER PRIMARY KEY)")?;
            Ok(())
        })
        .await
        .unwrap();
    assert!(
        store
            .write(|tx| {
                tx.execute_batch("INSERT INTO missing VALUES (1)")?;
                Ok(())
            })
            .await
            .is_err()
    );
    store
        .read(|tx| tx.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0)))
        .unwrap();
    let events = events.lock().unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| e.contains("queue_delay_us="))
            .count(),
        2
    );
    assert_eq!(
        events.iter().filter(|e| e.contains("duration_us=")).count(),
        3
    );
    assert!(events.iter().any(|e| e.contains("success=false")));
    assert_eq!(
        events
            .iter()
            .filter(|e| e.starts_with("span ") && e.contains("kind=\"write\""))
            .count(),
        2
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| e.starts_with("span ") && e.contains("kind=\"read\""))
            .count(),
        1
    );
}

/// A process forked by another thread while the writer lock is held shares the lock's open
/// file description until it execs or exits. Closing the owner must still release the lock,
/// otherwise the next open fails with `InUse` for as long as that child lives.
#[cfg(unix)]
#[test]
fn closing_releases_the_lock_while_a_forked_child_still_holds_its_descriptor() {
    use nix::sys::wait::{WaitStatus, waitpid};
    use nix::unistd::{ForkResult, fork, pipe, read, write};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let owner = Store::open(&path).unwrap();
    let (release_read, release_write) = pipe().unwrap();
    // SAFETY: the child only closes its write end, blocks on read(2) and leaves with _exit(2),
    // all async-signal-safe, so it touches no state another thread may have locked.
    let child = match unsafe { fork() }.unwrap() {
        ForkResult::Child => {
            // Only the parent's write end is left, so a parent that panics before releasing the
            // child still ends it: its exit closes that end and the read returns end of file.
            drop(release_write);
            let mut byte = [0u8; 1];
            let _ = read(&release_read, &mut byte);
            unsafe { nix::libc::_exit(0) }
        }
        ForkResult::Parent { child } => child,
    };
    drop(release_read);

    assert!(matches!(Store::open(&path), Err(StoreError::InUse(_))));
    owner.close();
    assert_eq!(
        waitpid(child, Some(nix::sys::wait::WaitPidFlag::WNOHANG)).unwrap(),
        WaitStatus::StillAlive
    );
    let reopened = Store::open(&path);
    write(&release_write, &[1]).unwrap();
    assert!(matches!(
        waitpid(child, None).unwrap(),
        WaitStatus::Exited(_, 0)
    ));
    reopened.unwrap().close();
}

// Given SQLite's two answers for a full disk, a lock file that cannot be written for it, and an
//   I/O error of another cause
// When the engine reports each
// Then the first three name the full disk and the last one does not
#[tokio::test]
async fn a_full_disk_is_named_whatever_sqlite_calls_it() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("engine.db")).unwrap();
    // The real error of a database that cannot grow.
    let full = store
        .write(|tx| {
            tx.pragma_update(None, "max_page_count", 1)?;
            tx.execute_batch("CREATE TABLE big (x); INSERT INTO big VALUES (zeroblob(4000000));")
        })
        .await
        .unwrap_err();
    let io_error = |extended| {
        let failure = rusqlite::ffi::Error::new(extended);
        StoreError::from(rusqlite::Error::SqliteFailure(failure, None))
    };
    let said = |error: StoreError| crate::EngineError::from(error).to_string();
    let named = "engine store: the disk is full (";
    let text = said(full);
    assert!(text.starts_with(named), "{text}");
    let text = said(io_error(rusqlite::ffi::SQLITE_IOERR_SHMSIZE));
    assert!(text.starts_with(named), "{text}");
    let text = said(StoreError::Lock(std::io::ErrorKind::StorageFull.into()));
    assert!(text.starts_with(named), "{text}");
    let text = said(io_error(rusqlite::ffi::SQLITE_IOERR_READ));
    assert!(!text.contains("disk is full"), "{text}");
}

#[tokio::test]
async fn a_new_database_is_created_and_opens_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    for _ in 0..2 {
        Store::open(&path).unwrap().close();
    }
    assert_eq!(
        schema_version(&open_reader(&path).unwrap()).unwrap(),
        SCHEMA_VERSION
    );
}

#[test]
fn a_database_of_another_number_is_refused_and_left_as_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let other = Connection::open(&path).unwrap();
    other
        .execute_batch("CREATE TABLE kept(value); PRAGMA user_version = 7;")
        .unwrap();
    drop(other);
    let before = std::fs::read(&path).unwrap();
    let error = Store::open(&path).err().unwrap();
    assert!(
        matches!(error, StoreError::Version { found: 7, .. }),
        "{error}"
    );
    assert!(error.to_string().contains("new data directory"), "{error}");
    assert_eq!(std::fs::read(&path).unwrap(), before);
}
