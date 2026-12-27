//! What is being written: `data/extension-drafts/<id>/` with `files/`, the data of its trials and
//! their record ([`super::trial`]) and `proposed-<digest>.sqlite` (the trials' data as a proposal showed
//! it). Nothing here is in service.

use std::fs;
use std::path::{Path, PathBuf};

use super::files::erase;
use super::proposal::{InboxAnswer, InboxRequest};
use crate::AssistantDirs;
use assistant_core::extension::{Files, TESTS, file_refusal};

pub(super) fn root(dirs: &AssistantDirs) -> PathBuf {
    dirs.data_dir.join("extension-drafts")
}

pub(super) fn dir(dirs: &AssistantDirs, id: &str) -> PathBuf {
    root(dirs).join(id)
}

/// The data a draft is tried on.
pub(super) fn data(dirs: &AssistantDirs, id: &str) -> PathBuf {
    dir(dirs, id).join("trial.sqlite")
}

/// The data of the trials frozen for a proposal, named by its digest, which the proposal carries.
pub(super) fn proposed(dirs: &AssistantDirs, id: &str, digest: &str) -> PathBuf {
    dir(dirs, id).join(format!("proposed-{digest}.sqlite"))
}

/// The files of an extension in the folder `at`; what is not one of them is left out.
pub(crate) fn read(at: &Path) -> std::io::Result<Files> {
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
            // `persona.md` is read so that the check can refuse it in words.
            let known = file_refusal(&name).is_none() || name == "persona.md";
            if known && entry.file_type()?.is_file() {
                out.insert(name, fs::read_to_string(entry.path())?);
            }
        }
    }
    Ok(out)
}

/// Where [`write`] sets the old files aside while the new ones take their name.
fn aside(at: &Path) -> PathBuf {
    at.with_extension("old")
}

/// The folder to read the files of `at` from: the one set aside, when a stop left no other.
pub(super) fn standing(at: PathBuf) -> PathBuf {
    let old = aside(&at);
    if !at.exists() && old.exists() {
        old
    } else {
        at
    }
}

/// Replaces the files in the folder `at` by `files`, all or none.
pub(super) fn write(at: &Path, files: &Files) -> Result<(), String> {
    let words = |error: &dyn std::fmt::Display| format!("the draft was not written: {error}");
    let staged = at.with_extension("new");
    let _ = fs::remove_dir_all(&staged);
    crate::dirs::create_private(&staged.join("tests")).map_err(|error| words(&error))?;
    for (name, text) in files {
        fs::write(staged.join(name), text).map_err(|error| words(&error))?;
    }
    put(&staged, at).map_err(|error| words(&error))
}

/// Gives the folder `staged` the name `at`; what had it stays aside until then.
fn put(staged: &Path, at: &Path) -> std::io::Result<()> {
    let old = aside(at);
    if at.exists() {
        let _ = fs::remove_dir_all(&old);
        fs::rename(at, &old)?;
    }
    fs::rename(staged, at)?;
    let _ = fs::remove_dir_all(&old);
    Ok(())
}

/// Forgets a draft once a version is approved: left there, it would bring back in the next change
/// what the owner just took out, and its old trial would hide his new rows (seen on 2026-12-23).
pub(super) fn forget(dirs: &AssistantDirs, id: &str) {
    let _ = fs::remove_dir_all(dir(dirs, id));
}

/// Freezes the trials' data for a proposal to come; its digest. An older proposal keeps its own until this
/// one is there ([`thaw`]).
pub(super) fn freeze(dirs: &AssistantDirs, id: &str) -> Result<String, String> {
    let staged = dir(dirs, id).join("proposed.new");
    super::files::copy(&data(dirs, id), &staged)?;
    let digest = super::files::digest(&staged)?;
    let to = proposed(dirs, id, &digest);
    fs::rename(&staged, to).map_err(|error| error.to_string())?;
    Ok(digest)
}

/// Forgets the data frozen for the proposals that `digest`'s replaced.
pub(super) fn thaw(dirs: &AssistantDirs, id: &str, digest: Option<&str>) {
    let kept = digest.map(|digest| proposed(dirs, id, digest));
    for entry in fs::read_dir(dir(dirs, id)).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("proposed-") && Some(entry.path()) != kept {
            erase(&entry.path());
        }
    }
}

/// The folders of checks that a stop left behind.
pub(super) fn forget_checks(dirs: &AssistantDirs) {
    for entry in fs::read_dir(root(dirs)).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with(".check-") {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

pub(super) const REQUEST: &str = "request.json";
const ANSWER: &str = "answer.json";

/// The id an extension's own manifest gives it.
pub(super) fn id_in(files: &Files) -> Result<String, String> {
    let text = files
        .get(assistant_core::extension::MANIFEST)
        .ok_or("extension.toml is missing")?;
    let table: toml::Table = text
        .parse()
        .map_err(|error: toml::de::Error| format!("extension.toml: {error}"))?;
    table
        .get("id")
        .and_then(toml::Value::as_str)
        .filter(|id| assistant_core::extension::valid_id(id))
        .map(str::to_owned)
        .ok_or_else(|| {
            "extension.toml: id is 2 to 40 lowercase letters, digits or dashes".to_owned()
        })
}

/// Leaves a request in the inbox; its folder. It is complete once it has its name.
pub(super) fn ask(
    dirs: &AssistantDirs,
    request: &InboxRequest,
    files: &Files,
) -> Result<PathBuf, String> {
    let words = |error: &dyn std::fmt::Display| format!("the request was not written: {error}");
    let inbox = root(dirs).join(INBOX);
    let staged = root(dirs).join(format!(".check-{}", super::token()));
    crate::dirs::create_private(&staged).map_err(|error| words(&error))?;
    crate::dirs::create_private(&inbox).map_err(|error| words(&error))?;
    write(&staged.join("files"), files)?;
    let bytes = serde_json::to_vec(request).map_err(|error| words(&error))?;
    fs::write(staged.join(REQUEST), bytes).map_err(|error| words(&error))?;
    let folder = inbox.join(super::token());
    fs::rename(&staged, &folder).map_err(|error| words(&error))?;
    Ok(folder)
}

const INBOX: &str = ".inbox";

/// The requests nobody answered yet, oldest first.
pub(super) fn inbox(dirs: &AssistantDirs) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = fs::read_dir(root(dirs).join(INBOX))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.join(REQUEST).exists() && !path.join(ANSWER).exists())
        .collect();
    folders.sort();
    folders
}

pub(super) fn answered(folder: &Path, answer: &InboxAnswer) {
    let staged = folder.join("answer.new");
    let bytes = serde_json::to_vec(answer).unwrap_or_default();
    let kept = fs::write(&staged, bytes).and_then(|()| fs::rename(&staged, folder.join(ANSWER)));
    if let Err(error) = kept {
        // Left there, it would be proposed again every two seconds.
        tracing::warn!(%error, "an answer of the extensions' inbox was not written");
        let _ = fs::remove_dir_all(folder);
    }
}

/// The answer to the request in `folder`, which goes with it.
pub(super) fn take_answer(folder: &Path) -> Option<InboxAnswer> {
    let bytes = fs::read(folder.join(ANSWER)).ok()?;
    let answer = serde_json::from_slice(&bytes).ok()?;
    let _ = fs::remove_dir_all(folder);
    Some(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Given a draft, and a new one that cannot take its name
    // When the write fails there
    // Then the old one is still read, whole
    #[test]
    fn the_draft_stays_when_the_new_one_cannot_take_its_name() {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().join("files");
        let program = "def page():\n    return None\n".to_owned();
        let files = Files::from([("main.py".to_owned(), program)]);
        write(&at, &files).unwrap();
        assert!(put(&dir.path().join("missing"), &at).is_err());
        assert_eq!(read(&standing(at)).unwrap(), files);
    }
}
