//! `assistant backup <dir>`: a consistent, private copy of a home, with its manifest.
//!
//! Every SQLite database is copied with `VACUUM INTO` through a read-only connection, so a
//! backup taken while `serve` runs is transaction-consistent and never a raw copy of a live
//! database. Everything else is copied as a file, skipping locks, migration markers and the
//! engine's pre-migration and safety copies. The destination is a new directory; an existing
//! path is refused.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::dirs::{AssistantDirs, create_private};

pub(crate) const MANIFEST_FILE: &str = "manifest.json";
const LIVE_NOTE: &str =
    "a backup taken while the host runs may miss the last seconds of a JSON state file";
const READ_BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// What `assistant backup <dir>` prints.
#[derive(Debug, Serialize)]
pub struct BackupReport {
    pub directory: PathBuf,
    pub databases: usize,
    pub files: usize,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Manifest {
    pub(crate) assistant_version: String,
    pub(crate) engine_schema_version: Option<i64>,
    pub(crate) created_at: String,
    pub(crate) live: bool,
    pub(crate) note: String,
    /// The source home's absolute path when the backup covers a `--home` layout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) source_home: Option<String>,
    /// The source persona working-folder parent, absolute as resolved at backup time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) persona_roots: Option<String>,
    pub(crate) files: Vec<ManifestFile>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct ManifestFile {
    pub(crate) path: String,
    pub(crate) size: u64,
    pub(crate) sha256: String,
}

/// Writes a backup of `dirs` into `target`, which must not exist yet.
pub fn backup(dirs: AssistantDirs, target: &Path) -> anyhow::Result<BackupReport> {
    refuse_existing(target)?;
    let absolute = std::path::absolute(target)?;
    for source in [
        &dirs.config_dir,
        &dirs.data_dir,
        &dirs.persona_roots,
        &dirs.personas_dir,
    ] {
        if absolute.starts_with(source) {
            bail!(
                "backup directory {} must be outside the assistant's home directories",
                target.display()
            );
        }
    }
    if let Some(parent) = target.parent().filter(|p| !p.as_os_str().is_empty()) {
        create_private(parent)?;
    }
    fs::create_dir(target)
        .with_context(|| format!("cannot create backup directory {}", target.display()))?;
    if let Err(error) = set_dir_mode(target, 0o700) {
        let _ = fs::remove_dir_all(target);
        return Err(error);
    }

    let result = write_backup(&dirs, target);
    if let Err(error) = result {
        let _ = fs::remove_dir_all(target);
        return Err(error);
    }
    result
}

/// The prefix of every backup the owner's page writes; it lists and deletes nothing else.
const PAGE_PREFIX: &str = "backup-";
/// Kept free beyond the size of what is copied: the manifest and the databases' growth meanwhile.
const SPACE_MARGIN: u64 = 64 * 1024 * 1024;

/// Where the backups asked from the owner's page go: `<home>/backups` in a `--home` layout,
/// else `<data directory>-backups` beside the data. Never inside a folder a backup copies.
pub fn page_backups_dir(dirs: &AssistantDirs) -> PathBuf {
    match home_of(dirs) {
        Some(home) => home.join("backups"),
        None => {
            let mut name = dirs.data_dir.file_name().unwrap_or_default().to_os_string();
            name.push("-backups");
            dirs.data_dir.with_file_name(name)
        }
    }
}

/// One backup the page wrote.
#[derive(Clone, Debug)]
pub struct PageBackup {
    pub name: String,
    pub directory: PathBuf,
    /// Absent for a backup cut off before its manifest was written.
    pub created_at: Option<String>,
    pub size_bytes: u64,
    pub complete: bool,
}

/// Why the page's backup was not written.
#[derive(Debug, thiserror::Error)]
pub enum PageBackupError {
    #[error("the backup folder {0} is inside a folder the backup copies, or is a link")]
    Location(PathBuf),
    #[error("not enough free space: {needed} bytes needed, {available} available")]
    Space { needed: u64, available: u64 },
    #[error("{0:#}")]
    Failed(#[from] anyhow::Error),
}

/// The bytes of the regular files under `path`; links are not followed, as a backup copies none.
fn tree_size(path: &Path) -> io::Result<u64> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        // A database's journal files come and go while the host runs.
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
    };
    if metadata.is_file() {
        return Ok(metadata.len());
    }
    let mut total = 0_u64;
    if metadata.is_dir() {
        for entry in fs::read_dir(path)? {
            total = total.saturating_add(tree_size(&entry?.path())?);
        }
    }
    Ok(total)
}

fn check_space(copied: u64, available: u64) -> Result<(), PageBackupError> {
    let needed = copied.saturating_add(SPACE_MARGIN);
    if available < needed {
        return Err(PageBackupError::Space { needed, available });
    }
    Ok(())
}

fn page_entry(directory: PathBuf, name: String) -> io::Result<PageBackup> {
    let manifest = fs::read(directory.join(MANIFEST_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Manifest>(&bytes).ok());
    Ok(PageBackup {
        size_bytes: tree_size(&directory)?,
        complete: manifest.is_some(),
        created_at: manifest.map(|manifest| manifest.created_at),
        directory,
        name,
    })
}

/// The name of a backup of the page: its prefix, then letters, digits and dashes, so it can
/// never name a path outside the backup folder.
fn page_name(name: &str) -> bool {
    name.len() <= 80
        && name.starts_with(PAGE_PREFIX)
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// The page's backups, newest first.
pub fn list_page_backups(dirs: &AssistantDirs) -> anyhow::Result<Vec<PageBackup>> {
    let folder = page_backups_dir(dirs);
    let entries = match fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).with_context(|| format!("read {}", folder.display())),
    };
    let mut backups = Vec::new();
    for entry in entries {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if page_name(&name) && entry.file_type()?.is_dir() {
            backups.push(page_entry(entry.path(), name)?);
        }
    }
    backups.sort_by(|a, b| b.name.cmp(&a.name));
    Ok(backups)
}

/// Writes one backup into the page's folder, private like the folder itself, after checking
/// that the disk can hold it. Safe while the host serves.
pub fn create_page_backup(dirs: &AssistantDirs) -> Result<PageBackup, PageBackupError> {
    let folder = page_backups_dir(dirs);
    let sources = [
        &dirs.config_dir,
        &dirs.data_dir,
        &dirs.persona_roots,
        &dirs.personas_dir,
    ];
    let linked = fs::symlink_metadata(&folder).is_ok_and(|metadata| metadata.is_symlink());
    if linked || sources.iter().any(|source| folder.starts_with(source)) {
        return Err(PageBackupError::Location(folder));
    }
    create_private(&folder).map_err(anyhow::Error::from)?;
    set_dir_mode(&folder, 0o700)?;
    let mut copied = tree_size(&dirs.config_dir)
        .and_then(|a| Ok(a.saturating_add(tree_size(&dirs.data_dir)?)))
        .and_then(|a| Ok(a.saturating_add(tree_size(&dirs.persona_roots)?)))
        .context("measuring what a backup copies")?;
    if !dirs.personas_dir.starts_with(&dirs.config_dir) {
        copied =
            copied.saturating_add(tree_size(&dirs.personas_dir).context("measuring the personas")?);
    }
    let available = assistant_engine::available_bytes(&folder).context("reading the free space")?;
    check_space(copied, available)?;
    let now = OffsetDateTime::now_utc();
    let name = format!(
        "{PAGE_PREFIX}{:04}{:02}{:02}-{:02}{:02}{:02}-{}",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute(),
        now.second(),
        // The random end of a ULID: two backups of one second keep two names.
        &ulid::Ulid::generate().to_string()[20..]
    );
    let directory = folder.join(&name);
    backup(dirs.clone(), &directory)?;
    Ok(page_entry(directory, name).context("reading the backup back")?)
}

/// Deletes the page's backup `name`; `false` when there is none of that name.
pub fn delete_page_backup(dirs: &AssistantDirs, name: &str) -> anyhow::Result<bool> {
    if !page_name(name) {
        return Ok(false);
    }
    let directory = page_backups_dir(dirs).join(name);
    // A link or a file under that name is not a backup of the page.
    if !fs::symlink_metadata(&directory).is_ok_and(|metadata| metadata.is_dir()) {
        return Ok(false);
    }
    fs::remove_dir_all(&directory).with_context(|| format!("delete {}", directory.display()))?;
    Ok(true)
}

fn refuse_existing(target: &Path) -> anyhow::Result<()> {
    match fs::symlink_metadata(target) {
        Ok(_) => bail!(
            "backup directory {} already exists; choose a new directory",
            target.display()
        ),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error)
            .with_context(|| format!("cannot check backup directory {}", target.display())),
    }
}

/// The home of a `--home` layout, absent for the spread per-user directories.
fn home_of(dirs: &AssistantDirs) -> Option<&Path> {
    let parent = dirs.config_dir.parent()?;
    let home_layout = dirs.config_dir.file_name()? == "config"
        && dirs.data_dir.file_name()? == "data"
        && dirs.data_dir.parent()? == parent;
    home_layout.then_some(parent)
}

/// The source home of a `--home` layout, absent for the spread per-user directories.
fn recorded_source_home(dirs: &AssistantDirs) -> Option<String> {
    home_of(dirs).map(recorded_path)
}

fn recorded_path(path: &Path) -> String {
    fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

fn write_backup(dirs: &AssistantDirs, target: &Path) -> anyhow::Result<BackupReport> {
    let mut writer = Writer {
        files: BTreeMap::new(),
        databases: 0,
        key_file: crate::vault::key_file_path(&dirs.config_dir),
    };
    writer.copy_tree(&dirs.config_dir, &target.join("config"), "config")?;
    // `assistant.json` may move the persona definitions out of `config/`; keep them in the
    // backup's logical home layout so a restore has one place for the configuration.
    let default_personas = dirs.config_dir.join("personas");
    if dirs.personas_dir != default_personas && !dirs.personas_dir.starts_with(&dirs.config_dir) {
        writer.copy_tree(
            &dirs.personas_dir,
            &target.join("config/personas"),
            "config/personas",
        )?;
    }
    writer.copy_tree(&dirs.data_dir, &target.join("data"), "data")?;
    writer.copy_tree(&dirs.persona_roots, &target.join("personas"), "personas")?;

    let engine_copy = target.join("data/engine.db");
    let engine_schema_version = if engine_copy.is_file() {
        let db = Connection::open_with_flags(
            &engine_copy,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .with_context(|| format!("open {}", engine_copy.display()))?;
        Some(db.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))?)
    } else {
        None
    };

    let files: Vec<ManifestFile> = writer.files.into_values().collect();
    let report = BackupReport {
        directory: target.to_path_buf(),
        databases: writer.databases,
        files: files.len(),
    };
    let manifest = Manifest {
        assistant_version: env!("CARGO_PKG_VERSION").to_owned(),
        engine_schema_version,
        created_at: OffsetDateTime::now_utc().format(&Rfc3339)?,
        live: true,
        note: LIVE_NOTE.to_owned(),
        source_home: recorded_source_home(dirs),
        persona_roots: Some(recorded_path(&dirs.persona_roots)),
        files,
    };
    let manifest_text = serde_json::to_vec_pretty(&manifest)?;
    write_private_file(&target.join(MANIFEST_FILE), &manifest_text)?;
    Ok(report)
}

struct Writer {
    files: BTreeMap<String, ManifestFile>,
    databases: usize,
    /// The vault key file, never copied into a backup (when it is misplaced inside the home).
    key_file: Option<PathBuf>,
}

impl Writer {
    fn copy_tree(
        &mut self,
        source: &Path,
        destination: &Path,
        relative: &str,
    ) -> anyhow::Result<()> {
        let entries = match fs::read_dir(source) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(error).with_context(|| format!("read directory {}", source.display()));
            }
        };
        let mut entries = entries
            .collect::<Result<Vec<_>, _>>()
            .with_context(|| format!("read directory {}", source.display()))?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                bail!(
                    "cannot back up a path whose name is not UTF-8: {}",
                    entry.path().display()
                );
            };
            if is_skipped(name_str) {
                continue;
            }
            let file_type = entry
                .file_type()
                .with_context(|| format!("inspect {}", entry.path().display()))?;
            let child_relative = format!("{relative}/{name_str}");
            let child_destination = destination.join(&name);
            if file_type.is_dir() {
                if name_str.ends_with(".instances") {
                    continue;
                }
                self.copy_tree(&entry.path(), &child_destination, &child_relative)?;
            } else if file_type.is_file() {
                if self
                    .key_file
                    .as_deref()
                    .is_some_and(|key| same_path(&entry.path(), key))
                {
                    continue;
                }
                if has_sqlite_header(&entry.path())? {
                    copy_sqlite(&entry.path(), &child_destination)?;
                    self.databases += 1;
                } else {
                    copy_file(&entry.path(), &child_destination)?;
                }
                self.record(&child_destination, child_relative)?;
            }
            // Symlinks, sockets, pipes and devices are never copied.
        }
        Ok(())
    }

    fn record(&mut self, copied: &Path, relative: String) -> anyhow::Result<()> {
        let (size, sha256) = digest_file(copied)?;
        let entry = ManifestFile {
            path: relative.clone(),
            size,
            sha256,
        };
        if self.files.insert(relative.clone(), entry).is_some() {
            bail!("two files would be backed up as {relative}");
        }
        Ok(())
    }
}

fn is_skipped(name: &str) -> bool {
    name == "vault.key"
        || name == "vault-key"
        || name.ends_with(".lock")
        || name.ends_with(".migration-in-progress")
        || (name.ends_with(".db")
            && (name.contains(".pre-migration-") || name.contains(".safety-before-")))
        || name.ends_with("-wal")
        || name.ends_with("-shm")
        || name.ends_with("-journal")
}

/// Whether two paths name the same file, as written or after resolving existing ancestors.
fn same_path(left: &Path, right: &Path) -> bool {
    let resolve = |path: &Path| {
        std::fs::canonicalize(path)
            .or_else(|_| std::path::absolute(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    resolve(left) == resolve(right)
}

/// Whether the file starts with SQLite's magic header, whatever its name or folder.
fn has_sqlite_header(path: &Path) -> anyhow::Result<bool> {
    let mut file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut header = [0_u8; 16];
    match file.read_exact(&mut header) {
        Ok(()) => Ok(&header == b"SQLite format 3\0"),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(error) => Err(error).with_context(|| format!("read {}", path.display())),
    }
}

fn copy_file(source: &Path, destination: &Path) -> anyhow::Result<()> {
    ensure_parent(destination)?;
    let mut input = File::open(source).with_context(|| format!("open {}", source.display()))?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut output = options
        .open(destination)
        .with_context(|| format!("create {}", destination.display()))?;
    io::copy(&mut input, &mut output)
        .with_context(|| format!("copy {} to {}", source.display(), destination.display()))?;
    output.sync_all()?;
    set_file_mode(destination, 0o600)?;
    Ok(())
}

fn copy_sqlite(source: &Path, destination: &Path) -> anyhow::Result<()> {
    ensure_parent(destination)?;
    let connection = Connection::open_with_flags(
        source,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .with_context(|| format!("open {} for backup", source.display()))?;
    connection.busy_timeout(READ_BUSY_TIMEOUT)?;
    let destination_str = destination.to_str().ok_or_else(|| {
        anyhow::anyhow!(
            "backup destination path is not valid UTF-8: {}",
            destination.display()
        )
    })?;
    connection
        .execute("VACUUM main INTO ?1", [destination_str])
        .with_context(|| format!("copy {} with VACUUM INTO", source.display()))?;
    drop(connection);
    File::open(destination)?.sync_all()?;
    // A database carries the owner's messages and state, so the backup copy is private even
    // when the source file was group- or world-readable.
    set_file_mode(destination, 0o600)?;
    Ok(())
}

fn ensure_parent(path: &Path) -> anyhow::Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        create_private(parent)?;
    }
    Ok(())
}

fn write_private_file(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    use std::io::Write;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .with_context(|| format!("create {}", path.display()))?;
    file.write_all(bytes)?;
    file.sync_all()?;
    set_file_mode(path, 0o600)?;
    Ok(())
}

pub(crate) fn digest_file(path: &Path) -> anyhow::Result<(u64, String)> {
    let mut file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    let mut size = 0_u64;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        size = size
            .checked_add(read as u64)
            .ok_or_else(|| anyhow::anyhow!("file size overflow for {}", path.display()))?;
    }
    Ok((size, hex::encode(hasher.finalize())))
}

#[cfg(unix)]
pub(crate) fn set_dir_mode(path: &Path, mode: u32) -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .with_context(|| format!("set mode on {}", path.display()))
}

#[cfg(not(unix))]
pub(crate) fn set_dir_mode(_path: &Path, _mode: u32) -> anyhow::Result<()> {
    Ok(())
}

#[cfg(unix)]
pub(crate) fn set_file_mode(path: &Path, mode: u32) -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .with_context(|| format!("set mode on {}", path.display()))
}

#[cfg(not(unix))]
pub(crate) fn set_file_mode(_path: &Path, _mode: u32) -> anyhow::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Given less free space than what is copied and its margin
    // When the space is checked
    // Then the backup is refused with both figures
    #[test]
    fn a_backup_needs_room_for_what_it_copies_and_a_margin() {
        assert!(check_space(10, 10 + SPACE_MARGIN).is_ok());
        assert!(matches!(
            check_space(10, 9 + SPACE_MARGIN),
            Err(PageBackupError::Space { needed, available })
                if needed == 10 + SPACE_MARGIN && available == 9 + SPACE_MARGIN
        ));
    }

    // Given a home layout, then spread per-user directories
    // When the page's backup folder is chosen
    // Then it is beside the data and inside no folder a backup copies
    #[test]
    fn page_backups_go_beside_the_data() {
        let root = tempfile::tempdir().unwrap();
        let mut dirs = AssistantDirs::under(root.path()).unwrap();
        assert_eq!(page_backups_dir(&dirs), root.path().join("backups"));
        dirs.data_dir = root.path().join("share/assistant");
        assert_eq!(
            page_backups_dir(&dirs),
            root.path().join("share/assistant-backups")
        );
    }
}
