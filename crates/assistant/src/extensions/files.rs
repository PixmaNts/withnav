//! The files of the extensions' data: copied, swapped and fingerprinted.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rusqlite::backup::{Backup, StepResult};
use rusqlite::{Connection, OpenFlags};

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
/// given. The caller holds every call of the extension; a page may still be reading `at`.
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
