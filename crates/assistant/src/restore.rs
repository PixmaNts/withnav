//! `assistant restore <dir> --home <new home>`: restore a backup into a fresh home.
//!
//! The manifest is checked before anything is written: every listed file must match its
//! recorded size and SHA-256, and an engine schema newer than this binary can migrate is
//! refused. `assistant.json`'s `personas_dir` and `persona_roots` overrides are dropped from
//! the restored file because the backup already holds those trees at the new home's default
//! `config/personas` and `personas` locations. Directories are created 0700 and secret files
//! and databases 0600. No browser stays signed in.

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, bail};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde::Serialize;

use crate::backup::{MANIFEST_FILE, Manifest, digest_file, set_dir_mode, set_file_mode};
use crate::dirs::{AssistantDirs, create_private};

/// What `assistant restore <dir> --home <new home>` restored.
#[derive(Debug, Serialize)]
pub struct RestoreReport {
    pub home: PathBuf,
    pub files: usize,
    pub rewritten_rules: usize,
    pub unchanged_project_rules: usize,
    /// The workflow runs the backup holds unfinished, which the first start stops.
    pub unfinished_runs: u64,
}

struct VerifiedFile {
    relative: String,
    relative_path: PathBuf,
    backup_path: PathBuf,
    mode: u32,
    replacement: Option<Vec<u8>>,
}

/// Restores the backup at `backup_dir` into `home`, which must be absent or an empty directory.
pub fn restore(backup_dir: &Path, home: &Path) -> anyhow::Result<RestoreReport> {
    let home_existed = check_home(home)?;
    let backup_absolute = std::path::absolute(backup_dir)?;
    let home_absolute = std::path::absolute(home)?;
    if home_absolute.starts_with(&backup_absolute) {
        bail!(
            "home {} must be outside the backup directory {}",
            home.display(),
            backup_dir.display()
        );
    }
    AssistantDirs::under(&home_absolute)?.check_apart_from_withnav()?;
    check_backup_tree(backup_dir)?;

    let manifest_path = backup_dir.join(MANIFEST_FILE);
    let manifest_bytes = fs::read(&manifest_path)
        .with_context(|| format!("read backup manifest {}", manifest_path.display()))?;
    let manifest: Manifest = serde_json::from_slice(&manifest_bytes)
        .with_context(|| format!("parse backup manifest {}", manifest_path.display()))?;
    let latest = assistant_engine::latest_schema_version();
    if let Some(version) = manifest.engine_schema_version
        && version > latest
    {
        bail!(
            "backup manifest engine schema version {version} is newer than this binary's latest \
             schema version {latest}; upgrade assistant before restoring"
        );
    }

    let files = verify_files(backup_dir, &manifest)?;
    let count = files.len();
    ensure_home(home, home_existed)?;
    // Marked first: a home that holds restored data is never without its mark.
    let rules = crate::restored::mark(&home.join("data"), backup_dir, &manifest.created_at)
        .and_then(|()| write_files(home, files))
        .and_then(|()| sign_browsers_out(home))
        .and_then(|()| move_conversations(home, &manifest))
        .and_then(|()| rewrite_project_rules(home, &manifest));
    let (rewritten_rules, unchanged_project_rules) = match rules {
        Ok(rules) => rules,
        Err(error) => {
            let _ = fs::remove_dir_all(home);
            if home_existed {
                let _ = fs::create_dir(home);
                let _ = set_dir_mode(home, 0o700);
            }
            return Err(error);
        }
    };
    Ok(RestoreReport {
        home: home.to_path_buf(),
        files: count,
        rewritten_rules,
        unchanged_project_rules,
        unfinished_runs: unfinished_runs(home),
    })
}

/// Removes every browser session and pending link of the restored home: the backup still holds
/// those of the browsers disconnected since it was made. The rest of that database is kept.
fn sign_browsers_out(home: &Path) -> anyhow::Result<()> {
    let path = home.join("data").join("browser.db");
    if path.is_file() {
        crate::pairing::PairingStore::open(&path)
            .and_then(|mut store| store.clear())
            .context("sign the browsers of the backup out")?;
    }
    Ok(())
}

/// The unfinished runs of the restored home; 0 without an engine database or its run table.
fn unfinished_runs(home: &Path) -> u64 {
    Connection::open_with_flags(
        home.join("data/engine.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .and_then(|connection| {
        connection.query_row(
            "SELECT count(*) FROM run WHERE state IN ('held','queued','running','waiting')",
            [],
            |row| row.get::<_, i64>(0),
        )
    })
    .ok()
    .and_then(|count| u64::try_from(count).ok())
    .unwrap_or(0)
}

/// Rewrites every `scope='project'` rule under the recorded source persona roots or source home
/// to the same relative path under the restored home's corresponding location, in one
/// transaction. Rules outside the recorded paths are left untouched and counted.
fn rewrite_project_rules(home: &Path, manifest: &Manifest) -> anyhow::Result<(usize, usize)> {
    let db_path = home.join("data").join("withnav.db");
    if !db_path.is_file() {
        return Ok((0, 0));
    }
    let mut connection = Connection::open(&db_path)
        .with_context(|| format!("open permission database {}", db_path.display()))?;
    connection.busy_timeout(std::time::Duration::from_secs(5))?;
    let has_table: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='permission_rules')",
            [],
            |row| row.get(0),
        )
        .unwrap_or(false);
    if !has_table {
        return Ok((0, 0));
    }
    let new_home = fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    let source_home = manifest.source_home.as_deref().map(Path::new);
    let persona_roots = manifest.persona_roots.as_deref().map(Path::new);
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let rows: Vec<(i64, String)> = {
        let mut statement = transaction.prepare(
            "SELECT id, scope_value FROM permission_rules WHERE scope='project' ORDER BY id",
        )?;
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?
    };
    let mut rewritten = 0;
    let mut unchanged = 0;
    for (id, value) in rows {
        let Some(mapped) = map_project_path(&value, source_home, persona_roots, &new_home) else {
            unchanged += 1;
            continue;
        };
        let mapped = mapped.to_str().ok_or_else(|| {
            anyhow::anyhow!(
                "restored permission path is not valid UTF-8: {}",
                mapped.display()
            )
        })?;
        transaction.execute(
            "UPDATE permission_rules SET scope_value=?1 WHERE id=?2",
            params![mapped, id],
        )?;
        rewritten += 1;
    }
    transaction.commit()?;
    Ok((rewritten, unchanged))
}

/// Attaches the restored conversations to their persona's folder in the new home. A conversation
/// is listed by the folder it was held in, so one left on the old path would be kept but never
/// shown. What is outside the recorded paths is left as it is, and so is the history itself.
fn move_conversations(home: &Path, manifest: &Manifest) -> anyhow::Result<()> {
    let folder = home.join("data").join("personas");
    if !folder.is_dir() {
        return Ok(());
    }
    let new_home = fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    let source_home = manifest.source_home.as_deref().map(Path::new);
    let persona_roots = manifest.persona_roots.as_deref().map(Path::new);
    for entry in fs::read_dir(&folder)? {
        let path = entry?.path();
        if !path.is_file() || path.extension().is_none_or(|extension| extension != "db") {
            continue;
        }
        let mut connection = Connection::open(&path)
            .with_context(|| format!("open conversation database {}", path.display()))?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for (table, column) in [("sessions", "workspace"), ("hidden_workspaces", "path")] {
            let exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                [table],
                |row| row.get(0),
            )?;
            if !exists {
                continue;
            }
            let recorded: Vec<String> = transaction
                .prepare(&format!("SELECT DISTINCT {column} FROM {table}"))?
                .query_map([], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            for old in recorded {
                let mapped = map_project_path(&old, source_home, persona_roots, &new_home);
                let Some(new) = mapped.as_deref().and_then(Path::to_str) else {
                    continue;
                };
                transaction.execute(
                    &format!("UPDATE {table} SET {column}=?1 WHERE {column}=?2"),
                    params![new, old],
                )?;
            }
        }
        transaction.commit()?;
    }
    Ok(())
}

fn map_project_path(
    value: &str,
    source_home: Option<&Path>,
    persona_roots: Option<&Path>,
    new_home: &Path,
) -> Option<PathBuf> {
    let value = Path::new(value);
    if let Some(base) = persona_roots
        && let Ok(relative) = value.strip_prefix(base)
    {
        return Some(new_home.join("personas").join(relative));
    }
    if let Some(base) = source_home
        && let Ok(relative) = value.strip_prefix(base)
    {
        return Some(new_home.join(relative));
    }
    None
}

/// Refuses a backup tree that is a symlink or holds a symlink anywhere, before reading any
/// file or writing anything.
fn check_backup_tree(root: &Path) -> anyhow::Result<()> {
    let metadata = fs::symlink_metadata(root)
        .with_context(|| format!("inspect backup directory {}", root.display()))?;
    if metadata.file_type().is_symlink() {
        bail!("backup directory {} is a symlink", root.display());
    }
    if !metadata.is_dir() {
        bail!("backup {} is not a directory", root.display());
    }
    check_tree_entries(root)
}

fn check_tree_entries(directory: &Path) -> anyhow::Result<()> {
    let entries = fs::read_dir(directory)
        .with_context(|| format!("read backup directory {}", directory.display()))?;
    for entry in entries {
        let entry =
            entry.with_context(|| format!("read backup directory {}", directory.display()))?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)
            .with_context(|| format!("inspect backup entry {}", path.display()))?;
        if metadata.file_type().is_symlink() {
            bail!("backup contains a symlink: {}", path.display());
        }
        if metadata.is_dir() {
            check_tree_entries(&path)?;
        } else if !metadata.is_file() {
            bail!("backup entry {} is not a regular file", path.display());
        }
    }
    Ok(())
}

/// Walks every component of `relative` under `backup_dir` with `symlink_metadata`, refusing a
/// symlink anywhere and requiring directories along the way and a regular file at the end.
fn checked_backup_file(
    backup_dir: &Path,
    relative: &Path,
    display: &str,
) -> anyhow::Result<PathBuf> {
    let mut current = backup_dir.to_path_buf();
    let components: Vec<_> = relative.components().collect();
    for (index, component) in components.iter().enumerate() {
        let Component::Normal(name) = component else {
            bail!("backup manifest lists an unsafe path: {display}");
        };
        current.push(name);
        let metadata = fs::symlink_metadata(&current)
            .with_context(|| format!("backup file {display} is missing"))?;
        if metadata.file_type().is_symlink() {
            bail!(
                "backup path {display} contains a symlink: {}",
                current.display()
            );
        }
        if index + 1 == components.len() {
            if !metadata.is_file() {
                bail!("backup file {display} is not a regular file");
            }
        } else if !metadata.is_dir() {
            bail!(
                "backup path {display} is not a directory: {}",
                current.display()
            );
        }
    }
    Ok(current)
}

/// Returns whether `home` already existed as an empty directory.
fn check_home(home: &Path) -> anyhow::Result<bool> {
    match fs::symlink_metadata(home) {
        Ok(metadata) => {
            if !metadata.is_dir() {
                bail!("home {} exists and is not a directory", home.display());
            }
            if fs::read_dir(home)
                .with_context(|| format!("read home {}", home.display()))?
                .next()
                .is_some()
            {
                bail!(
                    "home {} exists and is not empty; choose a new home",
                    home.display()
                );
            }
            Ok(true)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("check home {}", home.display())),
    }
}

fn ensure_home(home: &Path, existed: bool) -> anyhow::Result<()> {
    if !existed {
        if let Some(parent) = home.parent().filter(|p| !p.as_os_str().is_empty()) {
            create_private(parent)?;
        }
        fs::create_dir(home).with_context(|| format!("create home {}", home.display()))?;
    }
    set_dir_mode(home, 0o700)?;
    Ok(())
}

fn verify_files(backup_dir: &Path, manifest: &Manifest) -> anyhow::Result<Vec<VerifiedFile>> {
    let mut seen = BTreeSet::new();
    let mut verified = Vec::with_capacity(manifest.files.len());
    for entry in &manifest.files {
        let relative_path = validate_relative(&entry.path)?;
        if !seen.insert(entry.path.clone()) {
            bail!("backup manifest lists {} more than once", entry.path);
        }
        let backup_path = checked_backup_file(backup_dir, &relative_path, &entry.path)?;
        let (size, sha256) = digest_file(&backup_path)
            .with_context(|| format!("read backup file {}", entry.path))?;
        if size != entry.size || sha256 != entry.sha256 {
            bail!(
                "sha256 mismatch for {} in backup; the file changed after the backup was taken",
                entry.path
            );
        }
        let replacement = if entry.path == "config/assistant.json" {
            settings_without_overrides(&backup_path)?
        } else {
            None
        };
        let mode = if is_private(&entry.path) {
            0o600
        } else {
            backup_mode(&backup_path)?
        };
        // Another home's mark, left there by a release that copied it.
        if entry.path == crate::restored::MARK_IN_BACKUP {
            continue;
        }
        verified.push(VerifiedFile {
            relative: entry.path.clone(),
            relative_path,
            backup_path,
            mode,
            replacement,
        });
    }
    Ok(verified)
}

fn validate_relative(text: &str) -> anyhow::Result<PathBuf> {
    if text.is_empty() {
        bail!("backup manifest lists an empty path");
    }
    let path = Path::new(text);
    if path.is_absolute() {
        bail!("backup manifest lists an absolute path: {text}");
    }
    let mut relative = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(name) => relative.push(name),
            _ => bail!("backup manifest lists an unsafe path: {text}"),
        }
    }
    if relative.as_os_str().is_empty() {
        bail!("backup manifest lists an empty path");
    }
    Ok(relative)
}

fn settings_without_overrides(backup_path: &Path) -> anyhow::Result<Option<Vec<u8>>> {
    let bytes = fs::read(backup_path).context("read config/assistant.json in backup")?;
    let mut value: serde_json::Value =
        serde_json::from_slice(&bytes).context("parse config/assistant.json in backup")?;
    let Some(object) = value.as_object_mut() else {
        return Ok(None);
    };
    let moved = object.remove("personas_dir").is_some();
    let rooted = object.remove("persona_roots").is_some();
    if !moved && !rooted {
        return Ok(None);
    }
    let mut rewritten = serde_json::to_vec_pretty(&value)?;
    rewritten.push(b'\n');
    Ok(Some(rewritten))
}

fn is_private(relative: &str) -> bool {
    matches!(
        relative,
        "config/auth.json"
            | "config/secrets.json"
            | "config/secrets.vault"
            | "config/telegram.json"
            | "data/credentials/secrets.json"
    ) || (relative.starts_with("data/") && relative.ends_with(".db"))
}

fn write_files(home: &Path, files: Vec<VerifiedFile>) -> anyhow::Result<()> {
    for file in files {
        let destination = home.join(&file.relative_path);
        if !destination.starts_with(home) {
            bail!("restored path {} escapes the new home", file.relative);
        }
        if let Some(parent) = destination.parent().filter(|p| !p.as_os_str().is_empty()) {
            create_private(parent)?;
        }
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut output = options
            .open(&destination)
            .with_context(|| format!("create {}", destination.display()))?;
        match &file.replacement {
            Some(bytes) => output.write_all(bytes)?,
            None => {
                let mut input = File::open(&file.backup_path)
                    .with_context(|| format!("open backup file {}", file.relative))?;
                io::copy(&mut input, &mut output)
                    .with_context(|| format!("restore {}", file.relative))?;
            }
        }
        output.sync_all()?;
        drop(output);
        set_file_mode(&destination, file.mode)?;
    }
    Ok(())
}

#[cfg(unix)]
fn backup_mode(path: &Path) -> anyhow::Result<u32> {
    use std::os::unix::fs::PermissionsExt;
    let metadata = fs::metadata(path).with_context(|| format!("inspect {}", path.display()))?;
    Ok(metadata.permissions().mode() & 0o777)
}

#[cfg(not(unix))]
fn backup_mode(_path: &Path) -> anyhow::Result<u32> {
    Ok(0)
}
