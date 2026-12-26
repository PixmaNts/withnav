//! The files of the extensions' data: copied, swapped, fingerprinted, and all of them held still at
//! one moment for a backup.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rusqlite::backup::{Backup, StepResult};
use rusqlite::{Connection, OpenFlags};

/// Every extension's data and the engine's record of versions, at one moment: a commit holds it
/// shared for the time of the commit, a backup alone for the time of its copies. It is a lock on
/// a file, so the `bosco backup` of another process waits for it too.
pub(super) struct Moment(#[expect(dead_code, reason = "held for its lock")] File);

const MOMENT: &str = "moment.lock";

impl Moment {
    fn file(root: &Path) -> io::Result<File> {
        // The first draft of a home is tried before any extension was approved.
        crate::dirs::create_private(root).map_err(io::Error::other)?;
        File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(root.join(MOMENT))
    }

    pub(super) fn shared(root: &Path) -> io::Result<Self> {
        let file = Self::file(root)?;
        file.lock_shared()?;
        Ok(Self(file))
    }

    /// Alone, waiting at most `patience`; `None` when an extension was still writing then.
    pub(super) fn alone(root: &Path, patience: Duration) -> io::Result<Option<Self>> {
        Self::waited(root, File::try_lock, Instant::now() + patience)
    }

    /// Shared, waiting until `until` at most; `None` when a backup was still copying then.
    pub(super) fn shared_until(root: &Path, until: Instant) -> io::Result<Option<Self>> {
        Self::waited(root, File::try_lock_shared, until)
    }

    fn waited(
        root: &Path,
        lock: fn(&File) -> Result<(), fs::TryLockError>,
        until: Instant,
    ) -> io::Result<Option<Self>> {
        let file = Self::file(root)?;
        loop {
            match lock(&file) {
                Ok(()) => return Ok(Some(Self(file))),
                Err(fs::TryLockError::WouldBlock) if Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(fs::TryLockError::WouldBlock) => return Ok(None),
                Err(fs::TryLockError::Error(error)) => return Err(error),
            }
        }
    }
}

/// `path` with SQLite's two companions, which belong to it.
fn with_companions(path: &Path) -> [PathBuf; 3] {
    ["", "-wal", "-shm"].map(|end| {
        let mut name = path.as_os_str().to_owned();
        name.push(end);
        PathBuf::from(name)
    })
}

pub(super) fn erase(path: &Path) {
    let _ = gone(path);
}

/// Erases `path`, and fails when something of it may be left.
pub(super) fn gone(path: &Path) -> std::io::Result<()> {
    let mut left = Ok(());
    for file in with_companions(path) {
        match fs::remove_file(file) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => left = Err(error),
            _ => {}
        }
    }
    left
}

/// A consistent copy of the file at `from`, or a new empty one when there is none.
///
/// Page by page with SQLite's backup: `VACUUM INTO` may renumber the rowids of a table without an
/// integer key (SQLite's documentation, read 2026-12-23), and a program that kept one would then
/// point to another row. Only the owner's account reads the copy, and a failure leaves none.
pub(crate) fn copy(from: &Path, to: &Path) -> Result<(), String> {
    copy_as(from, to, OpenFlags::default())
}

/// [`copy`] of data that is only read: the file at `from` is not written, its journal not folded
/// into it.
pub(super) fn copy_unchanged(from: &Path, to: &Path) -> Result<(), String> {
    copy_as(from, to, OpenFlags::SQLITE_OPEN_READ_ONLY)
}

fn copy_as(from: &Path, to: &Path, source: OpenFlags) -> Result<(), String> {
    erase(to);
    if !from.exists() {
        return Ok(());
    }
    let copied = back_up(from, to, source);
    if copied.is_err() {
        erase(to);
    }
    copied
}

fn back_up(from: &Path, to: &Path, flags: OpenFlags) -> Result<(), String> {
    let words = |error: rusqlite::Error| format!("the copy of the data: {error}");
    let source = Connection::open_with_flags(from, flags).map_err(words)?;
    source.busy_timeout(Duration::from_secs(5)).map_err(words)?;
    let mut new = fs::OpenOptions::new();
    new.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut new, 0o600);
    new.open(to)
        .map_err(|error| format!("the copy of the data: {error}"))?;
    let mut copy = Connection::open(to).map_err(words)?;
    let backup = Backup::new(&source, &mut copy).map_err(words)?;
    let until = Instant::now() + Duration::from_secs(5);
    // All pages at once, so all from one moment; a writer in the way is waited for.
    while backup.step(-1).map_err(words)? != StepResult::Done {
        if Instant::now() > until {
            return Err("the copy of the data: it is in use".to_owned());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// Puts the file at `next` in the place of `at`, whose old content goes to `kept` when it is
/// given. The caller holds every call of the extension: no connection is open on either.
pub(super) fn replace(next: &Path, at: &Path, kept: Option<&Path>) -> io::Result<()> {
    // Its companions are folded into it first: a journal left behind would be read as the new
    // file's own.
    for file in [next, at] {
        if file.exists() {
            fold(file)?;
        }
    }
    if at.exists() {
        match kept {
            Some(kept) => fs::rename(at, kept)?,
            None => erase(at),
        }
    }
    fs::rename(next, at)
}

/// Folds SQLite's companions into the file at `path`. SQLite refuses at once while another
/// connection is open on it: a page reading at that instant is waited out.
fn fold(path: &Path) -> io::Result<()> {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let folded = Connection::open(path).and_then(|c| {
            c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
            c.pragma_update(None, "journal_mode", "delete")
        });
        match folded {
            Err(_) if Instant::now() < until => std::thread::sleep(Duration::from_millis(20)),
            folded => return folded.map_err(io::Error::other),
        }
    }
}

/// The digest of the file at `path`, whose companions were folded into it.
pub(super) fn digest(path: &Path) -> Result<String, String> {
    use sha2::Digest;
    let words = |error: io::Error| format!("the data cannot be read: {error}");
    let mut hash = sha2::Sha256::new();
    let mut file = File::open(path).map_err(words)?;
    let mut part = vec![0; 1 << 16];
    loop {
        match io::Read::read(&mut file, &mut part).map_err(words)? {
            0 => return Ok(hex::encode(hash.finalize())),
            read => hash.update(&part[..read]),
        }
    }
}
