//! A file the owner attaches, written in a folder below a session's root. Unlike an image it is
//! not kept in the conversation database: the session reads it with its own file tools.
//!
//! The path is walked one folder at a time from open directory handles, each opened without
//! following a link, so a link placed anywhere on the way (before or during the write) makes the
//! write fail instead of landing somewhere else. The file is created, never opened: an existing
//! name, a dangling link included, is [`std::io::ErrorKind::AlreadyExists`].

use std::path::Path;

/// Tells one created file from any other, and from itself once it was written to again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileMark {
    device: u64,
    inode: u64,
    size: i64,
    modified: (i64, i64),
}

#[cfg(unix)]
impl FileMark {
    // The width of these fields differs between systems.
    #[allow(clippy::unnecessary_cast)]
    fn of(stat: &nix::sys::stat::FileStat) -> Self {
        Self {
            device: stat.st_dev as u64,
            inode: stat.st_ino as u64,
            size: stat.st_size as i64,
            modified: (stat.st_mtime as i64, stat.st_mtime_nsec as i64),
        }
    }
}

/// Creates `<root>/<folders…>/<name>` with `bytes`, readable by the user alone; missing `folders`
/// are created private to the user, `root` must exist and hold no link in its path (pass a
/// resolved path). Each of `folders` and `name` is one plain path component. A link or a file in
/// place of a folder is [`std::io::ErrorKind::NotADirectory`].
#[cfg(unix)]
pub fn create_new(
    root: &Path,
    folders: &[&str],
    name: &str,
    bytes: &[u8],
) -> std::io::Result<FileMark> {
    use nix::fcntl::{OFlag, openat};
    use nix::sys::stat::{Mode, fstat};
    use nix::unistd::{UnlinkatFlags, unlinkat};
    use std::io::Write as _;

    let at = walk(root, folders, name, true)?;
    let created = openat(
        &at,
        name,
        OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
        Mode::S_IRUSR | Mode::S_IWUSR,
    )
    .map_err(io)?;
    let mut file = std::fs::File::from(created);
    let written = file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        .and_then(|()| fstat(&file).map_err(io));
    if written.is_err() {
        // This call created the name, so nothing of the user's is removed with it.
        let _ = unlinkat(&at, name, UnlinkatFlags::NoRemoveDir);
    }
    written.map(|stat| FileMark::of(&stat))
}

/// Removes `<root>/<folders…>/<name>` when it is still the very file [`create_new`] gave `mark`
/// for, unchanged since; `false` when another file, a link or other content is there now. Creates
/// nothing and follows no link.
#[cfg(unix)]
pub fn remove_exact(
    root: &Path,
    folders: &[&str],
    name: &str,
    mark: &FileMark,
) -> std::io::Result<bool> {
    use nix::fcntl::AtFlags;
    use nix::sys::stat::fstatat;
    use nix::unistd::{UnlinkatFlags, unlinkat};

    let at = walk(root, folders, name, false)?;
    let now = fstatat(&at, name, AtFlags::AT_SYMLINK_NOFOLLOW).map_err(io)?;
    if FileMark::of(&now) != *mark {
        return Ok(false);
    }
    unlinkat(&at, name, UnlinkatFlags::NoRemoveDir).map_err(io)?;
    Ok(true)
}

/// The last of `folders` below `root`, each opened from the one before without following a link;
/// `create` makes the missing ones. `name`, what the caller acts on there, is only checked.
#[cfg(unix)]
fn walk(
    root: &Path,
    folders: &[&str],
    name: &str,
    create: bool,
) -> std::io::Result<std::os::fd::OwnedFd> {
    use nix::errno::Errno;
    use nix::fcntl::{OFlag, open, openat};
    use nix::sys::stat::{Mode, mkdirat};
    use std::io::Error;
    use std::path::Component;

    for part in folders.iter().chain([&name]) {
        if !one_component(part) {
            return Err(Error::other("not a plain file or folder name"));
        }
    }
    // A handle that only names the folder is enough to walk through it, and works on a parent
    // the user may cross but not list.
    #[cfg(target_os = "linux")]
    let access = OFlag::O_PATH;
    #[cfg(not(target_os = "linux"))]
    let access = OFlag::O_RDONLY;
    let folder = access | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;

    let mut parts = root.components();
    if parts.next() != Some(Component::RootDir) {
        return Err(Error::other("the root is not an absolute path"));
    }
    let mut at = open("/", folder, Mode::empty()).map_err(io)?;
    for part in parts {
        let Component::Normal(part) = part else {
            return Err(Error::other("the root is not a resolved path"));
        };
        at = openat(&at, part, folder, Mode::empty()).map_err(io)?;
    }
    for part in folders {
        if create {
            match mkdirat(&at, *part, Mode::S_IRWXU) {
                Ok(()) | Err(Errno::EEXIST) => {}
                Err(error) => return Err(io(error)),
            }
        }
        at = openat(&at, *part, folder, Mode::empty()).map_err(io)?;
    }
    Ok(at)
}

#[cfg(unix)]
fn io(error: nix::errno::Errno) -> std::io::Error {
    match error {
        // Which of the two a refused link gives depends on the system and the flags.
        nix::errno::Errno::ELOOP => std::io::ErrorKind::NotADirectory.into(),
        error => std::io::Error::from_raw_os_error(error as i32),
    }
}

/// Without directory handles a link could be followed, so nothing is written.
#[cfg(not(unix))]
pub fn create_new(_: &Path, _: &[&str], _: &str, _: &[u8]) -> std::io::Result<FileMark> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// Nothing was created here, so there is nothing to remove.
#[cfg(not(unix))]
pub fn remove_exact(_: &Path, _: &[&str], _: &str, _: &FileMark) -> std::io::Result<bool> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(unix)]
fn one_component(part: &str) -> bool {
    !matches!(part, "" | "." | "..") && !part.contains(['/', '\0'])
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::ErrorKind;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn root() -> (tempfile::TempDir, std::path::PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("root");
        std::fs::create_dir(&root).unwrap();
        (temp, root)
    }

    #[test]
    fn a_file_and_its_folders_are_created_private_to_the_user() {
        let (_temp, root) = root();
        create_new(&root, &["joined", "2026-12-22"], "a.txt", b"hello").unwrap();
        let file = root.join("joined/2026-12-22/a.txt");
        assert_eq!(std::fs::read(&file).unwrap(), b"hello");
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&file), 0o600);
        assert_eq!(mode(&root.join("joined")), 0o700);
        assert_eq!(mode(&root.join("joined/2026-12-22")), 0o700);
    }

    #[test]
    fn an_existing_name_is_never_replaced() {
        let (_temp, root) = root();
        std::fs::write(root.join("a.txt"), "kept").unwrap();
        let error = create_new(&root, &[], "a.txt", b"new").unwrap_err();
        assert_eq!(error.kind(), ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "kept");
    }

    // Given a link in place of the file, of a folder on the way, or of the root itself
    // Then the write fails and nothing appears where the link leads
    #[test]
    fn a_link_at_any_level_is_never_followed() {
        let (temp, root) = root();
        let outside = temp.path().canonicalize().unwrap().join("outside");
        std::fs::create_dir(&outside).unwrap();
        symlink(outside.join("stolen.txt"), root.join("a.txt")).unwrap();
        symlink(&outside, root.join("joined")).unwrap();
        std::fs::create_dir(root.join("real")).unwrap();
        symlink(&outside, root.join("real/day")).unwrap();
        let alias = temp.path().canonicalize().unwrap().join("alias");
        symlink(&root, &alias).unwrap();

        assert!(create_new(&root, &[], "a.txt", b"x").is_err());
        assert_eq!(
            create_new(&root, &["joined"], "b.txt", b"x")
                .unwrap_err()
                .kind(),
            ErrorKind::NotADirectory
        );
        assert!(create_new(&root, &["joined", "day"], "b.txt", b"x").is_err());
        assert!(create_new(&root, &["real", "day"], "b.txt", b"x").is_err());
        assert!(create_new(&alias, &[], "b.txt", b"x").is_err());
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
        assert!(!root.join("b.txt").exists());
    }

    #[test]
    fn a_name_that_is_not_one_component_is_refused() {
        let (temp, root) = root();
        for bad in ["", ".", "..", "../b.txt", "a/b.txt", "/tmp/b.txt", "a\0b"] {
            assert!(create_new(&root, &[], bad, b"x").is_err(), "name {bad:?}");
            assert!(
                create_new(&root, &[bad], "b.txt", b"x").is_err(),
                "folder {bad:?}"
            );
        }
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
        assert!(!temp.path().join("b.txt").exists());
    }

    #[test]
    fn a_created_file_is_removed_by_the_mark_it_was_given() {
        let (_temp, root) = root();
        let mark = create_new(&root, &["day"], "a.txt", b"x").unwrap();
        let other = create_new(&root, &["day"], "b.txt", b"x").unwrap();
        assert!(!remove_exact(&root, &["day"], "a.txt", &other).unwrap());
        assert!(root.join("day/a.txt").exists());
        assert!(remove_exact(&root, &["day"], "a.txt", &mark).unwrap());
        assert!(!root.join("day/a.txt").exists());
        assert!(root.join("day/b.txt").exists());
        let gone = remove_exact(&root, &["day"], "a.txt", &mark).unwrap_err();
        assert_eq!(gone.kind(), ErrorKind::NotFound);
    }

    // Given a created file that was rewritten, replaced, or whose name or folder became a link
    // Then removing it removes nothing
    #[test]
    fn a_file_that_is_no_longer_the_one_created_is_kept() {
        let (temp, root) = root();
        let mark = create_new(&root, &["day"], "a.txt", b"x").unwrap();
        std::fs::write(root.join("day/a.txt"), "rewritten").unwrap();
        assert!(!remove_exact(&root, &["day"], "a.txt", &mark).unwrap());

        let mark = create_new(&root, &["day"], "b.txt", b"x").unwrap();
        let elsewhere = temp.path().canonicalize().unwrap().join("moved.txt");
        std::fs::rename(root.join("day/b.txt"), &elsewhere).unwrap();
        symlink(&elsewhere, root.join("day/b.txt")).unwrap();
        assert!(!remove_exact(&root, &["day"], "b.txt", &mark).unwrap());

        let mark = create_new(&root, &["day"], "c.txt", b"x").unwrap();
        std::fs::rename(root.join("day"), root.join("real")).unwrap();
        symlink(root.join("real"), root.join("day")).unwrap();
        assert!(remove_exact(&root, &["day"], "c.txt", &mark).is_err());
        assert!(elsewhere.exists() && root.join("real/c.txt").exists());
        assert!(remove_exact(&root, &["missing"], "c.txt", &mark).is_err());
        assert!(!root.join("missing").exists());
    }

    #[test]
    fn a_missing_root_is_not_created() {
        let (temp, root) = root();
        let missing = root.join("gone");
        assert!(create_new(&missing, &["day"], "a.txt", b"x").is_err());
        assert!(!missing.exists());
        drop(temp);
    }
}
