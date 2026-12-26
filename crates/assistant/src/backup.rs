//! `bosco backup <dir>`: a consistent, private copy of a home, with its manifest.
//!
//! Every SQLite database is copied with `VACUUM INTO` through a read-only connection (those of
//! the extensions page by page, so that their rows keep their identity), so a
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
use assistant_api::admin::NotIncluded;
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::dirs::{AssistantDirs, create_private};
use crate::personas::Persona;

pub(crate) const MANIFEST_FILE: &str = "manifest.json";
const LIVE_NOTE: &str =
    "a backup taken while the host runs may miss the last seconds of a JSON state file";
const READ_BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// What `bosco backup <dir>` prints.
#[derive(Debug, Serialize)]
pub struct BackupReport {
    pub directory: PathBuf,
    pub databases: usize,
    pub files: usize,
    pub not_included: Vec<NotIncluded>,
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
    #[serde(default)]
    pub(crate) not_included: Vec<NotIncluded>,
    /// Present in a backup the host wrote on its own; absent, it is never deleted by the host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) automatic: Option<Automatic>,
    pub(crate) files: Vec<ManifestFile>,
}

/// What marks an automatic backup in its manifest.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Automatic {
    /// The order the automatic backups were written in, which a wrong clock does not disturb.
    sequence: u64,
    /// The date of the owner's calendar this backup is for.
    day: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct ManifestFile {
    pub(crate) path: String,
    pub(crate) size: u64,
    pub(crate) sha256: String,
}

/// Writes a backup of `dirs` into `target`, which must not exist yet.
pub fn backup(dirs: AssistantDirs, target: &Path) -> anyhow::Result<BackupReport> {
    backup_at(&dirs, target, OffsetDateTime::now_utc(), None)
}

fn backup_at(
    dirs: &AssistantDirs,
    target: &Path,
    now: OffsetDateTime,
    automatic: Option<Automatic>,
) -> anyhow::Result<BackupReport> {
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
                "backup directory {} must be outside Bosco's home directories",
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

    let result = write_backup(dirs, target, now, automatic);
    if let Err(error) = result {
        let _ = fs::remove_dir_all(target);
        return Err(error);
    }
    result
}

/// The prefix of every backup the owner's page writes; it lists and deletes nothing else.
const PAGE_PREFIX: &str = "backup-";
/// The prefix of those the host writes on its own, among the page's.
const AUTO_PREFIX: &str = "backup-auto-";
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

/// One backup of the page's folder.
#[derive(Clone, Debug)]
pub struct PageBackup {
    pub name: String,
    pub directory: PathBuf,
    /// Absent for a backup cut off before its manifest was written.
    pub created_at: Option<String>,
    pub size_bytes: u64,
    pub complete: bool,
    /// Written by the host on its own, or what such a backup left when it was cut off.
    pub automatic: bool,
    pub not_included: Vec<NotIncluded>,
    /// Its rank among the automatic ones and its date.
    marker: Option<Automatic>,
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
        let entries = match fs::read_dir(path) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(error),
        };
        for entry in entries {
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
    let marker = manifest
        .as_ref()
        .and_then(|manifest| manifest.automatic.clone())
        .filter(|_| automatic_name(&name));
    Ok(PageBackup {
        automatic: marker.is_some() || (manifest.is_none() && automatic_name(&name)),
        marker,
        size_bytes: tree_size(&directory)?,
        complete: manifest.is_some(),
        not_included: manifest
            .as_ref()
            .map(|manifest| manifest.not_included.clone())
            .unwrap_or_default(),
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

/// Exactly the names [`write_page_backup`] gives an automatic backup: `backup-auto-`, a date, a
/// time and six random characters. A folder of the owner with a nearby name is not one.
fn automatic_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix(AUTO_PREFIX) else {
        return false;
    };
    let parts: Vec<&str> = rest.split('-').collect();
    let [date, time, random] = parts[..] else {
        return false;
    };
    let digits = |part: &str, len| part.len() == len && part.bytes().all(|b| b.is_ascii_digit());
    digits(date, 8)
        && digits(time, 6)
        && random.len() == 6
        && random.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// The page's backup folder, refused when it is a link or lies inside a folder a backup copies:
/// listing, writing and deleting all go through here.
fn page_folder(dirs: &AssistantDirs) -> Result<PathBuf, PageBackupError> {
    let folder = page_backups_dir(dirs);
    let linked = fs::symlink_metadata(&folder).is_ok_and(|metadata| metadata.is_symlink());
    let copied = copied_trees(dirs)
        .iter()
        .any(|(source, _)| folder.starts_with(source));
    if linked || copied {
        return Err(PageBackupError::Location(folder));
    }
    Ok(folder)
}

/// The page's backups, newest first.
pub fn list_page_backups(dirs: &AssistantDirs) -> Result<Vec<PageBackup>, PageBackupError> {
    let folder = page_folder(dirs)?;
    let entries = match fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(error)
                .with_context(|| format!("read {}", folder.display()))
                .map_err(Into::into);
        }
    };
    let mut backups = Vec::new();
    for entry in entries {
        let entry = entry.context("reading the backup folder")?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if page_name(&name) && entry.file_type().context("inspecting a backup")?.is_dir() {
            backups.push(page_entry(entry.path(), name).context("reading a backup")?);
        }
    }
    // By the date and time in the name, whoever wrote it.
    let stamp = |name: &str| {
        name.strip_prefix(AUTO_PREFIX)
            .or_else(|| name.strip_prefix(PAGE_PREFIX))
            .unwrap_or(name)
            .to_owned()
    };
    backups.sort_by_cached_key(|backup| std::cmp::Reverse(stamp(&backup.name)));
    Ok(backups)
}

/// Writes the backup the owner asked for. Safe while the host serves.
pub fn create_page_backup(dirs: &AssistantDirs) -> Result<PageBackup, PageBackupError> {
    write_page_backup(dirs, OffsetDateTime::now_utc(), None)
}

/// Writes the automatic backup of the owner's date `day`, first removing what an attempt cut
/// off by a stop left (a folder of that name without a manifest, which can never be restored and
/// may hold the space this one needs). The caller holds the permit no other backup runs under.
pub(crate) fn create_automatic_backup(
    dirs: &AssistantDirs,
    now: OffsetDateTime,
    day: &str,
) -> Result<PageBackup, PageBackupError> {
    let existing = list_page_backups(dirs)?;
    for backup in &existing {
        let unwritten = matches!(
            fs::symlink_metadata(backup.directory.join(MANIFEST_FILE)),
            Err(error) if error.kind() == io::ErrorKind::NotFound
        );
        if backup.automatic && unwritten {
            delete_page_backup(dirs, &backup.name)?;
        }
    }
    let last = existing
        .iter()
        .filter_map(|backup| Some(backup.marker.as_ref()?.sequence))
        .max()
        .unwrap_or(0);
    let marker = Automatic {
        sequence: last.saturating_add(1),
        day: day.to_owned(),
    };
    let written = write_page_backup(dirs, now, Some(marker))?;
    if let Err(error) = check_written(&written.directory) {
        let _ = fs::remove_dir_all(&written.directory);
        return Err(error.into());
    }
    Ok(written)
}

/// Reads a backup's manifest back and checks that every file it names is there at its size.
fn check_written(directory: &Path) -> anyhow::Result<()> {
    let manifest: Manifest = serde_json::from_slice(&fs::read(directory.join(MANIFEST_FILE))?)
        .context("reading the manifest back")?;
    for file in &manifest.files {
        let size = fs::symlink_metadata(directory.join(&file.path))
            .with_context(|| format!("checking {}", file.path))?
            .len();
        if size != file.size {
            bail!("{} is not complete in the backup", file.path);
        }
    }
    // The new one must outlive a power cut before an older one goes.
    File::open(directory)?.sync_all()?;
    if let Some(parent) = directory.parent() {
        File::open(parent)?.sync_all()?;
    }
    Ok(())
}

/// Deletes the automatic backups beyond the `keep` last written, never `newest`, the one just
/// made. Only a folder with both the name and the manifest of an automatic backup is counted or
/// deleted.
pub(crate) fn rotate_automatic(
    dirs: &AssistantDirs,
    keep: u8,
    newest: &str,
) -> Result<(), PageBackupError> {
    let mut older: Vec<(u64, String)> = list_page_backups(dirs)?
        .into_iter()
        .filter(|backup| backup.name != newest)
        .filter_map(|backup| Some((backup.marker?.sequence, backup.name)))
        .collect();
    older.sort();
    let excess = (older.len() + 1).saturating_sub(usize::from(keep.max(1)));
    for (_, name) in older.into_iter().take(excess) {
        delete_page_backup(dirs, &name)?;
    }
    Ok(())
}

/// The owner's dates the automatic backups of the folder are for, oldest first; none when the
/// folder cannot be read.
pub(crate) fn automatic_days(dirs: &AssistantDirs) -> Vec<String> {
    let mut markers: Vec<Automatic> = list_page_backups(dirs)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|backup| backup.marker)
        .collect();
    markers.sort_by_key(|marker| marker.sequence);
    markers.into_iter().map(|marker| marker.day).collect()
}

/// Writes one backup into the page's folder, private like the folder itself, after checking
/// that the disk can hold it.
fn write_page_backup(
    dirs: &AssistantDirs,
    now: OffsetDateTime,
    automatic: Option<Automatic>,
) -> Result<PageBackup, PageBackupError> {
    let folder = page_folder(dirs)?;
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
    let prefix = if automatic.is_some() {
        AUTO_PREFIX
    } else {
        PAGE_PREFIX
    };
    let name = format!(
        "{prefix}{:04}{:02}{:02}-{:02}{:02}{:02}-{}",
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
    backup_at(dirs, &directory, now, automatic)?;
    Ok(page_entry(directory, name).context("reading the backup back")?)
}

/// Deletes the page's backup `name`; `false` when there is none of that name. The manifest goes
/// first, so what an interrupted deletion leaves is shown as incomplete.
pub fn delete_page_backup(dirs: &AssistantDirs, name: &str) -> Result<bool, PageBackupError> {
    if !page_name(name) {
        return Ok(false);
    }
    let directory = page_folder(dirs)?.join(name);
    // A link or a file under that name is not a backup of the page.
    if !fs::symlink_metadata(&directory).is_ok_and(|metadata| metadata.is_dir()) {
        return Ok(false);
    }
    let failed = || format!("delete {}", directory.display());
    match fs::remove_file(directory.join(MANIFEST_FILE)) {
        Ok(()) => File::open(&directory)
            .and_then(|folder| folder.sync_all())
            .with_context(failed)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(anyhow::Error::from(error).context(failed()).into()),
    }
    fs::remove_dir_all(&directory).with_context(failed)?;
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

/// The folders a backup copies, each with its place in the backup. `bosco.json` may move the
/// persona definitions out of `config/`; they keep their logical place there, so a restore has
/// one place for the configuration.
fn copied_trees(dirs: &AssistantDirs) -> Vec<(&Path, &'static str)> {
    let mut trees = vec![(dirs.config_dir.as_path(), "config")];
    if !dirs.personas_dir.starts_with(&dirs.config_dir) {
        trees.push((dirs.personas_dir.as_path(), "config/personas"));
    }
    trees.push((dirs.data_dir.as_path(), "data"));
    trees.push((dirs.persona_roots.as_path(), "personas"));
    trees
}

fn left_out(kind: &str, path: &Path) -> NotIncluded {
    NotIncluded {
        kind: kind.to_owned(),
        path: path.to_string_lossy().into_owned(),
    }
}

/// The persona folders the owner pointed outside `persona_roots`: they may be whole projects, so
/// they are named, not copied. A definition that cannot be read is named too, since its folder is
/// unknown. Read without [`crate::personas::Roster::load`], which writes the built-in definitions
/// that are absent.
fn outside_roots(dirs: &AssistantDirs) -> Vec<NotIncluded> {
    let entries = match fs::read_dir(&dirs.personas_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Vec::new(),
        Err(_) => return vec![left_out("definition", &dirs.personas_dir)],
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|extension| extension == "md"))
        .collect();
    files.sort();
    let mut out = Vec::new();
    for file in files {
        let stem = file
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("");
        let persona = Persona::conversational(stem)
            .map_or_else(|| Persona::custom(stem), Ok)
            .ok();
        let definition = persona.and_then(|persona| {
            let text = fs::read_to_string(&file).ok()?;
            crate::personas::parse_definition(&persona, &file, &text).ok()
        });
        match definition.map(|definition| definition.root) {
            Some(Some(root)) if !root.starts_with(&dirs.persona_roots) => {
                out.push(left_out("persona_root", &root));
            }
            Some(_) => {}
            None => out.push(left_out("definition", &file)),
        }
    }
    out
}

/// The links under `path`, which a backup does not follow; the same names are passed over as
/// in the copy. A folder that cannot be read is left to the copy to report.
fn links_under(path: &Path, copies: &Path, out: &mut Vec<NotIncluded>) {
    let Ok(entries) = fs::read_dir(path) else {
        return;
    };
    let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if is_skipped(&name) || entry.path() == copies {
            continue;
        }
        if file_type.is_symlink() {
            out.push(left_out("link", &entry.path()));
        } else if file_type.is_dir() && !name.ends_with(".instances") {
            links_under(&entry.path(), copies, out);
        }
    }
}

/// What a backup of `dirs` written now would leave out.
pub fn not_included(dirs: &AssistantDirs) -> Vec<NotIncluded> {
    let mut out = outside_roots(dirs);
    for (source, _) in copied_trees(dirs) {
        links_under(
            source,
            &dirs.data_dir.join(crate::extensions::HANDOVER),
            &mut out,
        );
    }
    out
}

/// What the backup in `directory` left out, as its manifest records it.
pub fn recorded_not_included(directory: &Path) -> Vec<NotIncluded> {
    fs::read(directory.join(MANIFEST_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Manifest>(&bytes).ok())
        .map(|manifest| manifest.not_included)
        .unwrap_or_default()
}

fn write_backup(
    dirs: &AssistantDirs,
    target: &Path,
    now: OffsetDateTime,
    automatic: Option<Automatic>,
) -> anyhow::Result<BackupReport> {
    let mut writer = Writer {
        files: BTreeMap::new(),
        databases: 0,
        links: Vec::new(),
        key_file: crate::vault::key_file_path(&dirs.config_dir),
        dirs: dirs.clone(),
    };
    // The engine's record of an extension's version and the data that version wrote are one: no
    // extension commits while both are copied.
    let held = crate::extensions::hold(dirs)?;
    for (source, place) in copied_trees(dirs) {
        writer.copy_tree(source, &target.join(place), place)?;
    }
    drop(held);
    let mut not_included = outside_roots(dirs);
    not_included.append(&mut writer.links);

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
        not_included: not_included.clone(),
    };
    let manifest = Manifest {
        assistant_version: env!("CARGO_PKG_VERSION").to_owned(),
        engine_schema_version,
        created_at: now.format(&Rfc3339)?,
        live: true,
        note: LIVE_NOTE.to_owned(),
        source_home: recorded_source_home(dirs),
        persona_roots: Some(recorded_path(&dirs.persona_roots)),
        not_included,
        automatic,
        files,
    };
    let manifest_text = serde_json::to_vec_pretty(&manifest)?;
    write_private_file(&target.join(MANIFEST_FILE), &manifest_text)?;
    Ok(report)
}

struct Writer {
    files: BTreeMap<String, ManifestFile>,
    databases: usize,
    /// The links met and not followed.
    links: Vec<NotIncluded>,
    /// The vault key file, never copied into a backup (when it is misplaced inside the home).
    key_file: Option<PathBuf>,
    /// The home being copied.
    dirs: AssistantDirs,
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
            let child_relative = format!("{relative}/{name_str}");
            let child_destination = destination.join(&name);
            if let Err(error) = self.copy_entry(&entry, &child_destination, child_relative) {
                // A temporary file listed and gone before its copy is nothing to keep.
                let gone = fs::symlink_metadata(entry.path())
                    .is_err_and(|error| error.kind() == io::ErrorKind::NotFound);
                if !gone {
                    return Err(error);
                }
                let _ = fs::remove_file(&child_destination);
            }
        }
        Ok(())
    }

    fn copy_entry(
        &mut self,
        entry: &fs::DirEntry,
        destination: &Path,
        relative: String,
    ) -> anyhow::Result<()> {
        let file_type = entry
            .file_type()
            .with_context(|| format!("inspect {}", entry.path().display()))?;
        // Copies of the owner's files made for one call of a tool. This folder alone: an extension
        // may bear its name, and its data was once left out with it (review of 2026-12-23).
        if relative == format!("data/{}", crate::extensions::HANDOVER) {
            return Ok(());
        }
        // Both tell of this home alone: a restored one has its own mark and no backup yet.
        if [crate::auto_backup::STATE_FILE, crate::restored::MARK_FILE]
            .iter()
            .any(|own| relative == format!("data/{own}"))
        {
            return Ok(());
        }
        if file_type.is_symlink() {
            self.links.push(left_out("link", &entry.path()));
        } else if file_type.is_dir() {
            if !entry.file_name().to_string_lossy().ends_with(".instances") {
                self.copy_tree(&entry.path(), destination, &relative)?;
            }
        } else if file_type.is_file() {
            if self
                .key_file
                .as_deref()
                .is_some_and(|key| same_path(&entry.path(), key))
            {
                return Ok(());
            }
            if has_sqlite_header(&entry.path())? {
                if crate::extensions::owns(&self.dirs, &entry.path()) {
                    copy_extension_data(&entry.path(), destination)?;
                } else {
                    copy_sqlite(&entry.path(), destination)?;
                }
                self.databases += 1;
            } else {
                copy_file(&entry.path(), destination)?;
            }
            self.record(destination, relative)?;
        }
        // Sockets, pipes and devices are never copied.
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

/// The copy is private, and keeps only the owner's right to run it: a restore gives a file the
/// mode of its copy, and a persona's scripts must still run.
fn copy_file(source: &Path, destination: &Path) -> anyhow::Result<()> {
    ensure_parent(destination)?;
    let mut input = File::open(source).with_context(|| format!("open {}", source.display()))?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        options.mode(0o600);
        0o600 | (input.metadata()?.permissions().mode() & 0o100)
    };
    #[cfg(not(unix))]
    let mode = 0o600;
    let mut output = options
        .open(destination)
        .with_context(|| format!("create {}", destination.display()))?;
    io::copy(&mut input, &mut output)
        .with_context(|| format!("copy {} to {}", source.display(), destination.display()))?;
    output.sync_all()?;
    set_file_mode(destination, mode)?;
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

/// A database an extension wrote, page by page: `VACUUM INTO` may renumber the rows its program
/// kept.
fn copy_extension_data(source: &Path, destination: &Path) -> anyhow::Result<()> {
    ensure_parent(destination)?;
    crate::extensions::copy_data(source, destination)
        .map_err(anyhow::Error::msg)
        .with_context(|| format!("copy {}", source.display()))?;
    File::open(destination)?.sync_all()?;
    set_file_mode(destination, 0o600)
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
        dirs.data_dir = root.path().join("share/bosco");
        assert_eq!(
            page_backups_dir(&dirs),
            root.path().join("share/bosco-backups")
        );
    }
}
