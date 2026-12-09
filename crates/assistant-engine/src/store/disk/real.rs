//! Filesystem measurement for the disk-floor policy.

use super::{DiskProbe, DiskSample};
#[cfg(unix)]
use std::fs;
use std::{io, path::Path};

#[cfg(unix)]
use std::{os::unix::fs::MetadataExt, path::PathBuf};

/// Best-effort pathname identity checked against SQLite's open file at startup.
/// These path checks are not atomic with filesystem changes; a privileged actor
/// can swap and restore paths during sampling. This is not a filesystem lock.
#[cfg(unix)]
#[derive(Clone)]
pub(crate) struct DatabaseIdentity {
    original: PathBuf,
    resolved: PathBuf,
    device: u64,
    inode: u64,
}

#[cfg(unix)]
fn unchanged(connection: &rusqlite::Connection) -> io::Result<()> {
    let mut moved = -1;
    connection
        .file_control(
            Some(rusqlite::MAIN_DB),
            rusqlite::FileControl::HasMoved(&mut moved),
        )
        .map_err(io::Error::other)?;
    if moved != 0 {
        return Err(io::Error::other(
            "open database identity unavailable or changed",
        ));
    }
    Ok(())
}

#[cfg(unix)]
impl DatabaseIdentity {
    pub(crate) fn original_path(&self) -> &Path {
        &self.original
    }
    pub(crate) fn capture(connection: &rusqlite::Connection, original: &Path) -> io::Result<Self> {
        let original = if original.is_absolute() {
            original.to_owned()
        } else {
            std::env::current_dir()?.join(original)
        };
        let resolved = fs::canonicalize(&original)?;
        let sqlite_path = connection
            .path()
            .filter(|p| !p.is_empty())
            .ok_or_else(|| io::Error::other("SQLite database path unavailable"))?;
        if fs::canonicalize(sqlite_path)? != resolved {
            return Err(io::Error::other(
                "SQLite and requested database paths differ",
            ));
        }
        unchanged(connection)?;
        let metadata = fs::metadata(&resolved)?;
        unchanged(connection)?;
        Ok(Self {
            original,
            resolved,
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }

    pub(crate) fn check(&self, connection: &rusqlite::Connection) -> io::Result<()> {
        unchanged(connection)?;
        if fs::canonicalize(&self.original)? != self.resolved {
            return Err(io::Error::other("database path changed"));
        }
        let metadata = fs::metadata(&self.resolved)?;
        if metadata.dev() != self.device || metadata.ino() != self.inode {
            return Err(io::Error::other("database file identity changed"));
        }
        unchanged(connection)
    }
}

pub(crate) struct FilesystemProbe;

impl DiskProbe for FilesystemProbe {
    #[cfg(unix)]
    fn sample(&self, database: &Path) -> io::Result<DiskSample> {
        // Count both the database file and WAL: uncheckpointed pages consume
        // the same filesystem and must not be ignored by the admission floor.
        // Resolve symlinks first so the WAL beside the real DB is also counted.
        // statvfs does not account for user or project quotas.
        let resolved = fs::canonicalize(database)?;
        let database = resolved.as_path();
        let main = fs::metadata(database)?.len();
        let mut wal = database.as_os_str().to_owned();
        wal.push("-wal");
        let wal = match fs::metadata(Path::new(&wal)) {
            Ok(metadata) => metadata.len(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
            Err(error) => return Err(error),
        };
        let database_bytes = main
            .checked_add(wal)
            .ok_or_else(|| io::Error::other("database size overflow"))?;
        let stat = nix::sys::statvfs::statvfs(database).map_err(io::Error::from)?;
        #[allow(clippy::useless_conversion)] // statvfs integer widths vary across Unix targets.
        let available_bytes = u64::from(stat.blocks_available())
            .checked_mul(u64::from(stat.fragment_size()))
            .ok_or_else(|| io::Error::other("filesystem free-space overflow"))?;
        Ok(DiskSample {
            database_bytes,
            available_bytes,
        })
    }

    #[cfg(not(unix))]
    fn sample(&self, _: &Path) -> io::Result<DiskSample> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "filesystem space probing is unavailable on this platform",
        ))
    }
}
