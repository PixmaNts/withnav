//! What is being written: `data/app-drafts/<id>/` with `files/`, the data of its trials and
//! their record ([`super::trial`]) and `proposed-<digest>.sqlite` (the trials' data as a proposal
//! showed it). Nothing here is in service.

use super::why;
use std::fs;
use std::path::{Path, PathBuf};

use super::files::erase;
use crate::BoscoDirs;
use bosco_core::app::{Files, TESTS, file_refusal};

pub(super) fn root(dirs: &BoscoDirs) -> PathBuf {
    dirs.data_dir.join("app-drafts")
}

pub(super) fn dir(dirs: &BoscoDirs, id: &str) -> PathBuf {
    root(dirs).join(id)
}

/// The data a draft is tried on.
pub(super) fn data(dirs: &BoscoDirs, id: &str) -> PathBuf {
    dir(dirs, id).join("trial.sqlite")
}

/// The data of the trials frozen for a proposal, named by its digest, which the proposal carries.
pub(super) fn proposed(dirs: &BoscoDirs, id: &str, digest: &str) -> PathBuf {
    dir(dirs, id).join(format!("proposed-{digest}.sqlite"))
}

/// The files of an app in the folder `at`; what is not one of them is left out.
pub(super) fn read(at: &Path) -> std::io::Result<Files> {
    let mut out = Files::new();
    for (prefix, dir) in [("", at.to_owned()), (TESTS, at.join("tests"))] {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        for entry in entries {
            let entry = entry?;
            let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
            if file_refusal(&name).is_none() && entry.file_type()?.is_file() {
                out.insert(name, fs::read_to_string(entry.path())?);
            }
        }
    }
    Ok(out)
}

/// Replaces the files in the folder `at` by `files`, written whole beside it first.
pub(super) fn write(at: &Path, files: &Files) -> Result<(), String> {
    let words = |error: std::io::Error| format!("the draft was not written: {error}");
    let staged = at.with_extension("new");
    let _ = fs::remove_dir_all(&staged);
    crate::dirs::create_private(&staged.join("tests")).map_err(super::why)?;
    for (name, text) in files {
        fs::write(staged.join(name), text).map_err(words)?;
    }
    let _ = fs::remove_dir_all(at);
    fs::rename(&staged, at).map_err(words)
}

/// Forgets a draft once a version is approved: left there, it would bring back in the next change
/// what the owner just took out, and its old trial would hide his new rows (seen on 2026-12-23).
pub(super) fn forget(dirs: &BoscoDirs, id: &str) {
    let _ = fs::remove_dir_all(dir(dirs, id));
}

/// Freezes the trials' data for a proposal to come; its digest. An older proposal keeps its own until this
/// one is there ([`thaw`]).
pub(super) fn freeze(dirs: &BoscoDirs, id: &str) -> Result<String, String> {
    let staged = dir(dirs, id).join("proposed.new");
    super::files::copy(&data(dirs, id), &staged)?;
    let digest = super::files::digest(&staged)?;
    let to = proposed(dirs, id, &digest);
    fs::rename(&staged, to).map_err(why)?;
    Ok(digest)
}

/// Forgets the data frozen for the proposals that `digest`'s replaced.
pub(super) fn thaw(dirs: &BoscoDirs, id: &str, digest: Option<&str>) {
    let kept = digest.map(|digest| proposed(dirs, id, digest));
    for entry in fs::read_dir(dir(dirs, id)).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("proposed-") && Some(entry.path()) != kept {
            erase(&entry.path());
        }
    }
}

/// The folders of checks that a stop left behind.
pub(super) fn forget_checks(dirs: &BoscoDirs) {
    for entry in fs::read_dir(root(dirs)).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with(".check-") {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}
