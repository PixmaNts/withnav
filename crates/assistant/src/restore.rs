//! `bosco restore <dir> --home <new home>`: restore a backup into a fresh home.
//!
//! The manifest is checked before anything is written: every listed file must match its
//! recorded size and SHA-256, and an engine schema newer than this binary can migrate is
//! refused. `bosco.json`'s `personas_dir` and `persona_roots` overrides are dropped from
//! the restored file because the backup already holds those trees at the new home's default
//! `config/personas` and `personas` locations. Directories are created 0700, and files 0600, or 0700
//! for those their owner may run. No browser stays signed in.

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, bail};
use assistant_engine::unfinished_run_states;
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use withnav_harness::permission::store::PermissionStore;
use withnav_harness::session::store::HistoryStore;
use withnav_harness::tools::path_key;

use crate::backup::{MANIFEST_FILE, Manifest, digest_file, set_dir_mode, set_file_mode};
use crate::dirs::{AssistantDirs, create_private};

/// What `bosco restore <dir> --home <new home>` restored.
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
    let read = assistant_engine::SCHEMA_VERSION;
    if let Some(version) = manifest.engine_schema_version
        && version != read
    {
        bail!(
            "backup manifest engine schema version {version} is not this binary's {read}; restore \
             it with Bosco {}, which wrote it",
            manifest.assistant_version
        );
    }

    let files = verify_files(backup_dir, &manifest)?;
    let count = files.len();
    ensure_home(home, home_existed)?;
    // Marked first: a home that holds restored data is never without its mark.
    let rules = crate::restored::mark(&home.join("data"), backup_dir, &manifest.created_at)
        .and_then(|()| write_files(home, files))
        .and_then(|()| crate::restored::sign_browsers_out(&home.join("data/browser.db")))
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

/// The unfinished runs of the restored home; 0 without an engine database or its run table.
fn unfinished_runs(home: &Path) -> u64 {
    Connection::open_with_flags(
        home.join("data/engine.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .and_then(|connection| {
        let states = unfinished_run_states().collect::<Vec<_>>().join("','");
        connection.query_row(
            &format!("SELECT count(*) FROM run WHERE state IN ('{states}')"),
            [],
            |row| row.get::<_, i64>(0),
        )
    })
    .ok()
    .and_then(|count| u64::try_from(count).ok())
    .unwrap_or(0)
}

/// Points the permission rules bound to a folder of the recorded persona roots or source home
/// at the same relative path of the restored home. Rules outside the recorded paths are left
/// untouched and counted.
fn rewrite_project_rules(home: &Path, manifest: &Manifest) -> anyhow::Result<(usize, usize)> {
    let data = home.join("data");
    PermissionStore::relocate_workspaces(&data, moved_into(home, manifest))
        .with_context(|| format!("rewrite the permission rules in {}", data.display()))
}

/// Attaches the restored conversations to their persona's folder in the new home. A conversation
/// is listed by the folder it was held in, so one left on the old path would be kept but never
/// shown. What is outside the recorded paths is left as it is, and so is the history itself.
fn move_conversations(home: &Path, manifest: &Manifest) -> anyhow::Result<()> {
    let folder = home.join("data").join("personas");
    if !folder.is_dir() {
        return Ok(());
    }
    let moved = moved_into(home, manifest);
    for entry in fs::read_dir(&folder)? {
        let path = entry?.path();
        if !path.is_file() || path.extension().is_none_or(|extension| extension != "db") {
            continue;
        }
        HistoryStore::relocate_workspaces(&path, &moved)
            .map_err(anyhow::Error::msg)
            .with_context(|| format!("move the conversations of {}", path.display()))?;
    }
    Ok(())
}

/// Where a folder the source home recorded is in the restored one.
fn moved_into(home: &Path, manifest: &Manifest) -> impl Fn(&Path) -> Option<PathBuf> {
    let new_home = fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    let source_home = manifest.source_home.as_deref().map(PathBuf::from);
    let persona_roots = manifest.persona_roots.as_deref().map(PathBuf::from);
    move |value| {
        map_project_path(
            value,
            source_home.as_deref(),
            persona_roots.as_deref(),
            &new_home,
        )
    }
}

fn map_project_path(
    value: &Path,
    source_home: Option<&Path>,
    persona_roots: Option<&Path>,
    new_home: &Path,
) -> Option<PathBuf> {
    // A rule may hold the folder as its path key, which Windows writes unlike the manifest.
    let under = |base: &Path| {
        value
            .strip_prefix(base)
            .or_else(|_| value.strip_prefix(path_key(base)))
            .ok()
    };
    if let Some(relative) = persona_roots.and_then(under) {
        return Some(new_home.join("personas").join(relative));
    }
    source_home
        .and_then(under)
        .map(|relative| new_home.join(relative))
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
        let replacement = if entry.path == "config/bosco.json" {
            settings_without_overrides(&backup_path)?
        } else {
            None
        };
        let mode = backup_mode(&backup_path)?;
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
    let bytes = fs::read(backup_path).context("read config/bosco.json in backup")?;
    let mut value: serde_json::Value =
        serde_json::from_slice(&bytes).context("parse config/bosco.json in backup")?;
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
    // Whatever a disk or an archive made of the backup's modes, a restored file is its owner's
    // alone and Bosco can write it.
    Ok(0o600 | (metadata.permissions().mode() & 0o100))
}

#[cfg(not(unix))]
fn backup_mode(_path: &Path) -> anyhow::Result<u32> {
    Ok(0)
}

#[cfg(test)]
mod page_states {
    use super::unfinished_run_states;

    // Given the lists of unfinished run states the page writes, which no code can share with
    //   the engine's
    // When each is compared with the engine's
    // Then they name the same states
    #[test]
    fn the_pages_unfinished_runs_are_the_engines() {
        let mut engine: Vec<&str> = unfinished_run_states().collect();
        engine.sort_unstable();
        for page in [
            include_str!("../web/src/engine/workflows.tsx"),
            include_str!("../web/src/engine/run-cancel.tsx"),
        ] {
            let (_, list) = page
                .split_once("const UNFINISHED = [")
                .expect("the page's list");
            let (list, _) = list.split_once(']').expect("the end of the list");
            let mut listed: Vec<&str> = list
                .split(',')
                .map(|word| word.trim().trim_matches('"'))
                .collect();
            listed.sort_unstable();
            assert_eq!(listed, engine);
        }
    }
}
