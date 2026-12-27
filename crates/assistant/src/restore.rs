//! `bosco restore <dir> --home <new home>`: restore a backup into a fresh home.
//!
//! The trees of the backup are copied, directories 0700 and files 0600, or 0700 for those their
//! owner may run. A backup of another database schema is refused. `bosco.json`'s `personas_dir`
//! and `persona_roots` overrides are dropped, the backup holding those trees at the new home's
//! default places. Permission rules and conversations follow their folders. No browser stays
//! signed in, and the first start repeats nothing ([`crate::restored`]).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use assistant_engine::unfinished_run_states;
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use withnav_harness::permission::store::PermissionStore;
use withnav_harness::session::store::HistoryStore;
use withnav_harness::tools::path_key;

use crate::backup::{MANIFEST_FILE, Manifest, copy_file, set_dir_mode, written_by};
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

/// Restores the backup at `backup_dir` into `home`, which must be absent or an empty directory.
pub fn restore(backup_dir: &Path, home: &Path) -> anyhow::Result<RestoreReport> {
    let home_existed = check_home(home)?;
    AssistantDirs::under(&std::path::absolute(home)?)?.check_apart_from_withnav()?;
    let manifest = read_manifest(backup_dir)?;
    ensure_home(home, home_existed)?;
    let filled = fill(backup_dir, home, &manifest);
    let (files, (rewritten_rules, unchanged_project_rules)) = match filled {
        Ok(filled) => filled,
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
        files,
        rewritten_rules,
        unchanged_project_rules,
        unfinished_runs: unfinished_runs(home),
    })
}

/// Fills the new home from the backup: how many files it copied, and how many permission rules
/// followed their folder or did not.
fn fill(
    backup_dir: &Path,
    home: &Path,
    manifest: &Manifest,
) -> anyhow::Result<(usize, (usize, usize))> {
    // Marked first: a home that holds restored data is never without its mark.
    crate::restored::mark(&home.join("data"), &manifest.created_at)?;
    let mut copied = Copied::default();
    for tree in ["config", "data", "personas"] {
        copy_tree(&backup_dir.join(tree), &home.join(tree), &mut copied)?;
    }
    // A backup copied by hand to another disk may have been cut off.
    if copied.bytes < manifest.bytes {
        bail!(
            "the backup is incomplete: {} of its {} bytes are there",
            copied.bytes,
            manifest.bytes
        );
    }
    drop_folder_overrides(&home.join("config").join(crate::dirs::SETTINGS_FILE))?;
    crate::restored::sign_browsers_out(&home.join("data/browser.db"))?;
    move_conversations(home, manifest)?;
    Ok((copied.files, rewrite_project_rules(home, manifest)?))
}

/// The manifest of a complete backup this binary reads.
fn read_manifest(backup_dir: &Path) -> anyhow::Result<Manifest> {
    let path = backup_dir.join(MANIFEST_FILE);
    let bytes =
        fs::read(&path).with_context(|| format!("read backup manifest {}", path.display()))?;
    let manifest: Manifest = match serde_json::from_slice(&bytes) {
        Ok(manifest) => manifest,
        Err(error) => match written_by(&bytes) {
            Some(version) => bail!(
                "this backup was made by another version of Bosco ({version}): restore it with \
                 the one that wrote it"
            ),
            None => {
                return Err(error)
                    .with_context(|| format!("parse backup manifest {}", path.display()));
            }
        },
    };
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
    Ok(manifest)
}

#[derive(Default)]
struct Copied {
    files: usize,
    bytes: u64,
}

/// Copies the files of the tree `source`, when there is one; a link put in the backup by hand is
/// not followed.
fn copy_tree(source: &Path, destination: &Path, copied: &mut Copied) -> anyhow::Result<()> {
    let read = || format!("read backup directory {}", source.display());
    let entries = match fs::read_dir(source) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error).with_context(read),
    };
    for entry in entries {
        let entry = entry.with_context(read)?;
        let destination = destination.join(entry.file_name());
        let kind = entry.file_type().with_context(read)?;
        if kind.is_dir() {
            copy_tree(&entry.path(), &destination, copied)?;
        } else if kind.is_file() {
            copied.bytes += copy_file(&entry.path(), &destination)?;
            copied.files += 1;
        }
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
    let persona_roots = PathBuf::from(&manifest.persona_roots);
    move |value| map_project_path(value, source_home.as_deref(), &persona_roots, &new_home)
}

fn map_project_path(
    value: &Path,
    source_home: Option<&Path>,
    persona_roots: &Path,
    new_home: &Path,
) -> Option<PathBuf> {
    // A rule may hold the folder as its path key, which Windows writes unlike the manifest.
    let under = |base: &Path| {
        value
            .strip_prefix(base)
            .or_else(|_| value.strip_prefix(path_key(base)))
            .ok()
    };
    if let Some(relative) = under(persona_roots) {
        return Some(new_home.join("personas").join(relative));
    }
    source_home
        .and_then(under)
        .map(|relative| new_home.join(relative))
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

fn drop_folder_overrides(settings: &Path) -> anyhow::Result<()> {
    let bytes = match fs::read(settings) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error).context("read config/bosco.json in backup"),
    };
    let mut value: serde_json::Value =
        serde_json::from_slice(&bytes).context("parse config/bosco.json in backup")?;
    let Some(object) = value.as_object_mut() else {
        return Ok(());
    };
    let moved = object.remove("personas_dir").is_some();
    let rooted = object.remove("persona_roots").is_some();
    if moved || rooted {
        let mut rewritten = serde_json::to_vec_pretty(&value)?;
        rewritten.push(b'\n');
        crate::private_file::write_private(settings, &rewritten).map_err(anyhow::Error::msg)?;
    }
    Ok(())
}

#[cfg(test)]
mod page_states {
    use super::unfinished_run_states;

    // Given the unfinished run states the page writes, which no code can share with the engine's
    // When they are compared with the engine's
    // Then they name the same states
    #[test]
    fn the_pages_unfinished_runs_are_the_engines() {
        let mut engine: Vec<&str> = unfinished_run_states().collect();
        engine.sort_unstable();
        let (_, words) = include_str!("../web/src/engine/run-states.ts")
            .split_once("const UNFINISHED: Record<string, string> = {")
            .expect("the page's list");
        let (words, _) = words.split_once('}').expect("the end of the list");
        let mut listed: Vec<&str> = words
            .split(',')
            .filter_map(|entry| entry.split_once(':'))
            .map(|(state, _)| state.trim())
            .collect();
        listed.sort_unstable();
        assert_eq!(listed, engine);
    }
}
