//! Disk-space decision for future admission and effect boundaries.

use std::{io, path::Path};

pub(crate) mod real;

/// 500 MB, with one MB equal to 1,000,000 bytes.
const MINIMUM_FREE_BYTES: u128 = 500_000_000;

/// One observation of the database size and available bytes on its filesystem.
///
/// The adapter must measure space available to the engine user on the filesystem
/// containing `database`, not total filesystem free space or an estimate. The
/// exact measurement of database size, including WAL, is an integration
/// decision; an adapter must document it and use it consistently.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DiskSample {
    pub(crate) database_bytes: u64,
    pub(crate) available_bytes: u64,
}

/// Adapter-provided disk observation. No free-space value is guessed on failure.
pub(crate) trait DiskProbe: Send + Sync {
    fn sample(&self, database: &Path) -> io::Result<DiskSample>;
}

/// A disk floor cannot authorize work when the measurement is unavailable.
#[derive(Debug)]
pub(crate) enum DiskFloor {
    Sufficient {
        sample: DiskSample,
        required_bytes: u128,
    },
    Below {
        sample: DiskSample,
        required_bytes: u128,
    },
    Unavailable(io::Error),
}

impl DiskFloor {
    /// Only a successful observation at or above the floor permits work.
    pub(crate) fn is_sufficient(&self) -> bool {
        matches!(self, Self::Sufficient { .. })
    }

    /// Sample at the boundary where a decision is needed; do not cache this result.
    pub(crate) fn check(probe: &(impl DiskProbe + ?Sized), database: &Path) -> Self {
        match probe.sample(database) {
            Ok(sample) => {
                let required_bytes = MINIMUM_FREE_BYTES.max(u128::from(sample.database_bytes) * 3);
                if u128::from(sample.available_bytes) < required_bytes {
                    Self::Below {
                        sample,
                        required_bytes,
                    }
                } else {
                    Self::Sufficient {
                        sample,
                        required_bytes,
                    }
                }
            }
            Err(error) => Self::Unavailable(error),
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(all(test, unix))]
mod real_tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn filesystem_probe_counts_wal_and_reports_user_available_space() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("engine.db");
        std::fs::write(&path, [0; 7]).unwrap();
        let mut wal = std::fs::File::create(dir.path().join("engine.db-wal")).unwrap();
        wal.write_all(&[0; 11]).unwrap();
        let sample = real::FilesystemProbe.sample(&path).unwrap();
        assert_eq!(sample.database_bytes, 18);
        assert!(sample.available_bytes > 0);
        std::os::unix::fs::symlink(&path, dir.path().join("link.db")).unwrap();
        assert_eq!(
            real::FilesystemProbe
                .sample(&dir.path().join("link.db"))
                .unwrap()
                .database_bytes,
            18
        );
        assert!(
            real::FilesystemProbe
                .sample(&dir.path().join("missing"))
                .is_err()
        );
    }
}
