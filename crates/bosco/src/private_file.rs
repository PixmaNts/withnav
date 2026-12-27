//! Replacing a file only its owner may read. The new bytes are written and synced under a hidden
//! name beside the target, then take the target's name in one step: a reader sees the old file or
//! the new one, never a part.
//!
//! The ways in differ in one guarantee. Once the new file has the name, its folder is synced so
//! that the name survives a crash. [`write_atomically`] and [`replace_unchanged`] report a failure
//! of that sync, although the file has already changed; [`write_private`] does not.
//!
//! Not every file Bosco rewrites goes through here. `extensions/approval.rs` syncs like this module
//! but keeps the default file mode. `update/status.rs`, `extensions/given.rs`, `extensions/shown.rs`, the
//! inbox answers of `extensions/drafts.rs` and the shipped skills of `persona_host.rs` rename a
//! fixed sibling without syncing anything, also at the default mode. Moving one of them here would
//! change the mode, the durability or the errors of that file.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Replaces `target` with `bytes`. An `Err` names `target`, which then holds what it held.
pub(crate) fn write_private(target: &Path, bytes: &[u8]) -> Result<(), String> {
    Pending::stage_private(target, bytes)?.commit_private()
}

/// Replaces `file` with `bytes`. An `Err` comes either before the file changed or from the folder
/// sync after it did.
pub(crate) fn write_atomically(file: &Path, bytes: &[u8]) -> io::Result<()> {
    Pending::stage(file, bytes)?.replace()?;
    sync_folder(file)
}

/// Replaces `file` with `bytes` as [`write_atomically`] does, only if it still holds `expected`
/// (`None`: does not exist); `false`, with nothing changed, if it does not. A file that appeared is
/// never replaced. One edited by a program that takes no lock is compared once the new content is
/// on disk, so what remains is the instant between that comparison and the rename.
pub(crate) fn replace_unchanged(
    file: &Path,
    expected: Option<&[u8]>,
    bytes: &[u8],
) -> io::Result<bool> {
    let pending = Pending::stage(file, bytes)?;
    match expected {
        None => match pending.create() {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
            created => created?,
        },
        Some(expected) => {
            let unchanged = std::fs::symlink_metadata(file).is_ok_and(|found| found.is_file())
                && std::fs::read(file).is_ok_and(|now| now == expected);
            if !unchanged {
                return Ok(false);
            }
            pending.replace()?;
        }
    }
    sync_folder(file)?;
    Ok(true)
}

/// New content on disk under a hidden name, not yet the target. The hidden file is removed when
/// this is dropped, so content that never takes the name leaves nothing behind.
pub(crate) struct Pending {
    hidden: PathBuf,
    target: PathBuf,
}

impl Pending {
    /// The first half of [`write_private`], for a caller that writes several files before any of
    /// them takes its name.
    pub(crate) fn stage_private(target: &Path, bytes: &[u8]) -> Result<Self, String> {
        Self::stage(target, bytes).map_err(|error| refusal(target, error))
    }

    /// The second half of [`write_private`].
    pub(crate) fn commit_private(self) -> Result<(), String> {
        let target = self.target.clone();
        self.replace().map_err(|error| refusal(&target, error))?;
        let _ = sync_folder(&target);
        Ok(())
    }

    fn stage(target: &Path, bytes: &[u8]) -> io::Result<Self> {
        let dir = target
            .parent()
            .ok_or_else(|| io::Error::other("the file has no folder"))?;
        let name = target
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| io::Error::other("the file has no name"))?;
        let pending = Self {
            hidden: dir.join(format!(".{name}.{}.new", ulid::Ulid::generate())),
            target: target.to_path_buf(),
        };
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&pending.hidden)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(pending)
    }

    /// Takes the target's name, over whatever holds it. The folder is not synced yet.
    fn replace(self) -> io::Result<()> {
        std::fs::rename(&self.hidden, &self.target)
    }

    /// Takes the target's name only if nothing holds it (`AlreadyExists` otherwise). The folder is
    /// not synced yet.
    fn create(self) -> io::Result<()> {
        std::fs::hard_link(&self.hidden, &self.target)?;
        std::fs::remove_file(&self.hidden)
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        // Already gone once the content has taken the target's name.
        let _ = std::fs::remove_file(&self.hidden);
    }
}

fn refusal(target: &Path, error: io::Error) -> String {
    format!("{}: {error}", target.display())
}

/// Makes the last change of names in `target`'s folder survive a crash.
fn sync_folder(target: &Path) -> io::Result<()> {
    #[cfg(unix)]
    if let Some(dir) = target.parent() {
        std::fs::File::open(dir)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = target;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Given a file edited, removed, created or turned into a link since it was read
    // When it is replaced on what was read
    // Then nothing is changed or left beside it; the same content is replaced, a missing file created
    #[test]
    fn a_file_changed_since_it_was_read_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f.json");
        let names = || {
            let mut names: Vec<_> = std::fs::read_dir(dir.path())
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            names.sort();
            names
        };
        assert!(!replace_unchanged(&file, Some(b"read"), b"new").unwrap());
        assert!(names().is_empty());
        assert!(replace_unchanged(&file, None, b"read").unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), b"read");
        std::fs::write(&file, "by hand").unwrap();
        for expected in [None, Some(&b"read"[..])] {
            assert!(!replace_unchanged(&file, expected, b"new").unwrap());
            assert_eq!(std::fs::read(&file).unwrap(), b"by hand");
        }
        assert!(replace_unchanged(&file, Some(b"by hand"), b"new").unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), b"new");
        assert_eq!(names(), ["f.json"]);
        #[cfg(unix)]
        {
            let target = dir.path().join("target");
            std::fs::rename(&file, &target).unwrap();
            std::os::unix::fs::symlink(&target, &file).unwrap();
            assert!(!replace_unchanged(&file, Some(b"new"), b"newer").unwrap());
            assert!(file.symlink_metadata().unwrap().is_symlink());
            assert_eq!(names(), ["f.json", "target"]);
        }
    }

    // Given a folder that can be written but not opened, so it cannot be synced
    // When each of the two writers replaces a file in it
    // Then both replace it, privately and alone; only the second reports the failed sync
    #[cfg(unix)]
    #[test]
    fn an_unsyncable_folder_is_reported_by_one_writer_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let mode = |path: &Path, mode| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        let file = dir.path().join("f");
        mode(dir.path(), 0o300);
        if std::fs::File::open(dir.path()).is_ok() {
            mode(dir.path(), 0o700);
            return; // Running as a user no mode stops: nothing to observe.
        }
        let private = write_private(&file, b"one");
        let after_private = std::fs::read(&file);
        let atomic = write_atomically(&file, b"two");
        let after_atomic = std::fs::read(&file);
        mode(dir.path(), 0o700);
        assert_eq!(private, Ok(()));
        assert_eq!(after_private.unwrap(), b"one");
        assert_eq!(
            atomic.unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
        assert_eq!(after_atomic.unwrap(), b"two");
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
