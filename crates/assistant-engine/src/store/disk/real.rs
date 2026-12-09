//! Filesystem measurement for the disk-floor policy.

use super::{DiskProbe, DiskSample};
#[cfg(unix)]
use std::fs;
use std::{io, path::Path};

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
