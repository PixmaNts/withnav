//! The only code that removes a deleted persona's files ([`crate::persona_lifecycle`]).
//!
//! A folder is removed through open handles: each folder is opened, checked to be the one that
//! was listed, on the same mount as the folder agreed to, and its entries are then reached
//! through the handle itself (`/proc/self/fd/<n>`). A folder renamed or replaced by a link
//! meanwhile is therefore never followed. That needs Linux's `/proc`; anywhere else, or when it
//! cannot be read, no folder is removed.
//!
//! Where one file is expected, only a regular file is removed; anything else is reported.

use std::fs::Metadata;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// What a folder is on disk, whatever its path: another folder put in its place has another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Identity {
    device: u64,
    inode: u64,
}

impl Identity {
    fn of(meta: &Metadata) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Self {
                device: meta.dev(),
                inode: meta.ino(),
            }
        }
        #[cfg(not(unix))]
        {
            let _ = meta;
            Self {
                device: 0,
                inode: 0,
            }
        }
    }
}

/// A persona's folder as the owner is shown it before it is erased.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Folder {
    pub path: PathBuf,
    pub files: u64,
    pub bytes: u64,
    /// Symbolic links in it: the links go, what they point to stays.
    pub links: u64,
    #[serde(skip)]
    pub identity: Identity,
}

/// Something that is not erased, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Kept {
    pub path: PathBuf,
    /// For a folder `elsewhere`, `moved`, `link`, `overlap`, `mount`, `unreadable`, `replaced` or
    /// `foreign`; `not_a_file` where a file was expected; `assignment` for a model assignment.
    pub code: String,
    pub detail: String,
}

impl Kept {
    pub fn new(path: &Path, code: &str, detail: impl Into<String>) -> Self {
        Self {
            path: path.to_path_buf(),
            code: code.to_owned(),
            detail: detail.into(),
        }
    }
}

/// The mount points of this process's view of the file system, or `None` when the system does
/// not say: a folder is then never erased.
fn mount_points() -> Option<Vec<PathBuf>> {
    mounts_in(&std::fs::read_to_string("/proc/self/mountinfo").ok()?)
}

/// The fifth field of each line, with space, tab, newline and backslash written as octal
/// escapes. `None` when nothing in `table` reads as a mount table, which always names `/`.
fn mounts_in(table: &str) -> Option<Vec<PathBuf>> {
    let mounts: Vec<PathBuf> = table
        .lines()
        .filter_map(|line| line.split(' ').nth(4))
        .map(|field| {
            PathBuf::from(
                field
                    .replace("\\040", " ")
                    .replace("\\011", "\t")
                    .replace("\\012", "\n")
                    .replace("\\134", "\\"),
            )
        })
        .collect();
    mounts.contains(&PathBuf::from("/")).then_some(mounts)
}

/// Counts what is in `folder` without following a link.
///
/// # Errors
/// Why the folder must be kept: a part of it or the mounts cannot be read, another file system
/// is mounted in it, or it holds a Git checkout.
pub(crate) fn measure(folder: &Path) -> Result<Folder, Kept> {
    measure_among(folder, mount_points())
}

fn measure_among(folder: &Path, mounts: Option<Vec<PathBuf>>) -> Result<Folder, Kept> {
    let keep = |code: &str, detail: String| Kept::new(folder, code, detail);
    let unreadable = |path: &Path, error: std::io::Error| {
        keep("unreadable", format!("{}: {error}", path.display()))
    };
    let Some(mounts) = mounts else {
        return Err(keep(
            "mount",
            "the system does not say what is mounted in it".into(),
        ));
    };
    // The table names resolved paths.
    let resolved = std::fs::canonicalize(folder).map_err(|e| unreadable(folder, e))?;
    if let Some(mount) = mounts.iter().find(|mount| mount.starts_with(&resolved)) {
        return Err(keep(
            "mount",
            format!("{} is a mount point", mount.display()),
        ));
    }
    let own = Identity::of(&std::fs::symlink_metadata(folder).map_err(|e| unreadable(folder, e))?);
    let mut found = Folder {
        path: folder.to_path_buf(),
        files: 0,
        bytes: 0,
        links: 0,
        identity: own,
    };
    let mut pending = vec![folder.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).map_err(|e| unreadable(&dir, e))? {
            let entry = entry.map_err(|e| unreadable(&dir, e))?;
            let path = entry.path();
            if entry.file_name() == ".git" {
                return Err(keep(
                    "overlap",
                    format!("{} is a Git checkout", dir.display()),
                ));
            }
            let meta = std::fs::symlink_metadata(&path).map_err(|e| unreadable(&path, e))?;
            if meta.is_symlink() {
                found.links += 1;
            } else if Identity::of(&meta).device != own.device {
                return Err(keep("mount", format!("{} is another disk", path.display())));
            } else if meta.is_dir() {
                pending.push(path);
            } else {
                found.files += 1;
                found.bytes += meta.len();
            }
        }
    }
    Ok(found)
}

/// Removes `folder`, checked by [`measure`] just before, with what it holds.
///
/// # Errors
/// What could not be removed. What was removed before stays removed; the folder may be erased
/// again.
#[cfg(target_os = "linux")]
pub(crate) fn erase_tree(folder: &Folder) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("{}: {error}", folder.path.display());
    let handle = std::fs::File::open(&folder.path).map_err(failed)?;
    if Identity::of(&handle.metadata().map_err(failed)?) != folder.identity {
        return Err(format!("{} was replaced", folder.path.display()));
    }
    let mount = mount_of(&handle).map_err(failed)?;
    empty(&handle, &mount, &folder.path)?;
    // Removes an empty folder only, and never a link put in its place.
    std::fs::remove_dir(&folder.path).map_err(failed)
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn erase_tree(folder: &Folder) -> Result<(), String> {
    Err(format!(
        "{}: this system gives no safe way to erase a folder",
        folder.path.display()
    ))
}

/// The mount `handle` was opened on: two mounts of one disk have the same device.
#[cfg(target_os = "linux")]
fn mount_of(handle: &std::fs::File) -> std::io::Result<String> {
    use std::os::fd::AsRawFd;
    std::fs::read_to_string(format!("/proc/self/fdinfo/{}", handle.as_raw_fd()))?
        .lines()
        .find_map(|line| Some(line.strip_prefix("mnt_id:")?.trim().to_owned()))
        .ok_or_else(|| std::io::Error::other("the mount of an open folder is unknown"))
}

/// Empties the open folder `handle`, on `mount`, named `shown` in an error.
#[cfg(target_os = "linux")]
fn empty(handle: &std::fs::File, mount: &str, shown: &Path) -> Result<(), String> {
    use std::os::fd::AsRawFd;
    let failed = |path: &Path, error: std::io::Error| format!("{}: {error}", path.display());
    let here = PathBuf::from(format!("/proc/self/fd/{}", handle.as_raw_fd()));
    let names: Vec<_> = std::fs::read_dir(&here)
        .and_then(|entries| entries.map(|e| e.map(|e| e.file_name())).collect())
        .map_err(|e| failed(shown, e))?;
    for name in names {
        let (path, shown) = (here.join(&name), shown.join(&name));
        let meta = std::fs::symlink_metadata(&path).map_err(|e| failed(&shown, e))?;
        if !meta.is_dir() {
            std::fs::remove_file(&path).map_err(|e| failed(&shown, e))?;
            continue;
        }
        let child = std::fs::File::open(&path).map_err(|e| failed(&shown, e))?;
        let opened = child.metadata().map_err(|e| failed(&shown, e))?;
        if Identity::of(&opened) != Identity::of(&meta) {
            return Err(format!("{} was replaced", shown.display()));
        }
        if mount_of(&child).map_err(|e| failed(&shown, e))? != mount {
            return Err(format!("{} is a mount point", shown.display()));
        }
        empty(&child, mount, &shown)?;
        std::fs::remove_dir(&path).map_err(|e| failed(&shown, e))?;
    }
    Ok(())
}

/// Removes the regular file `path` if it is there; anything else there is left and returned.
pub(crate) fn erase_file(path: &Path) -> Result<Option<Kept>, String> {
    let failed = |error: std::io::Error| format!("{}: {error}", path.display());
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(failed(error)),
        Ok(meta) if !meta.is_file() => Ok(Some(Kept::new(
            path,
            "not_a_file",
            "a file was expected there",
        ))),
        Ok(_) => std::fs::remove_file(path).map(|()| None).map_err(failed),
    }
}

/// Removes the lock files of `folder`, the harness's `<database>.instances`, then the folder when
/// nothing else is in it; otherwise it is left and returned.
pub(crate) fn erase_locks(folder: &Path) -> Result<Option<Kept>, String> {
    let failed = |error: std::io::Error| format!("{}: {error}", folder.display());
    match std::fs::symlink_metadata(folder) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(failed(error)),
        Ok(meta) if !meta.is_dir() => {
            return Ok(Some(Kept::new(
                folder,
                "not_a_file",
                "the folder of a database's locks was expected there",
            )));
        }
        Ok(_) => {}
    }
    let mut foreign = false;
    for entry in std::fs::read_dir(folder).map_err(failed)? {
        let path = entry.map_err(failed)?.path();
        if path.extension().is_some_and(|e| e == "lock") {
            foreign |= erase_file(&path)?.is_some();
        } else {
            foreign = true;
        }
    }
    if foreign {
        return Ok(Some(Kept::new(
            folder,
            "foreign",
            "it holds more than the database's locks",
        )));
    }
    std::fs::remove_dir(folder).map(|()| None).map_err(failed)
}

fn plain_folder(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

/// Whether anything is in `folder` besides the files `ours` and the folders leading to them.
fn holds_more(folder: &Path, ours: &[PathBuf]) -> bool {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return true;
    };
    entries.into_iter().any(|entry| {
        let Ok(path) = entry.map(|e| e.path()) else {
            return true;
        };
        if ours.contains(&path) {
            return false;
        }
        let leads = matches!(
            path.file_name().and_then(|n| n.to_str()),
            Some(".agents" | "skills")
        ) || ours.iter().any(|file| file.starts_with(&path));
        !(leads && plain_folder(&path)) || holds_more(&path, ours)
    })
}

/// Settles `folder`, `<personas_dir>/<id>`, a place that may be the owner's: with `remove`, takes
/// out each skill in `shipped` (its name and the digest of the text the host installed) that is
/// still that exact file, then the folders left empty. Returns `folder` when anything else is in
/// it, which stays; nothing is reached through a link.
pub(crate) fn settle_skills(
    folder: &Path,
    shipped: &std::collections::BTreeMap<String, String>,
    remove: bool,
) -> Result<Option<Kept>, String> {
    if std::fs::symlink_metadata(folder).is_err() {
        return Ok(None);
    }
    let kept = || {
        Some(Kept::new(
            folder,
            "foreign",
            "it holds more than the skills the assistant installed",
        ))
    };
    let skills = folder.join(".agents").join("skills");
    let mut ours = Vec::new();
    if plain_folder(folder) && plain_folder(&folder.join(".agents")) && plain_folder(&skills) {
        for (name, digest) in shipped {
            let file = skills.join(name).join("SKILL.md");
            let regular = plain_folder(&skills.join(name))
                && std::fs::symlink_metadata(&file).is_ok_and(|meta| meta.is_file());
            if regular
                && std::fs::read(&file)
                    .is_ok_and(|bytes| crate::persona_editor::digest(&bytes) == *digest)
            {
                ours.push(file);
            }
        }
    }
    if !plain_folder(folder) {
        return Ok(kept());
    }
    let more = holds_more(folder, &ours);
    if remove {
        for file in &ours {
            erase_file(file)?;
            // Each folder goes only when it is empty.
            let _ = file.parent().map(std::fs::remove_dir);
        }
        if plain_folder(&folder.join(".agents")) {
            let _ = std::fs::remove_dir(&skills);
            let _ = std::fs::remove_dir(folder.join(".agents"));
        }
        let _ = std::fs::remove_dir(folder);
    }
    Ok(if more { kept() } else { None })
}

#[cfg(test)]
#[path = "persona_erase_tests.rs"]
mod tests;
