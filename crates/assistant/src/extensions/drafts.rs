//! What is being written: `data/extension-drafts/<id>/` with `files/`, `trial.sqlite` (the data of
//! the trials), `trial.json` (what Bosco knows of them), `blank.sqlite` (trials without anything of
//! the owner's) and `proposed-<digest>.sqlite` (the trials' data as a card showed it). Nothing here is in service.

use std::fs;
use std::path::{Path, PathBuf};

use assistant_core::extension::{Files, TESTS, file_refusal};
use serde::{Deserialize, Serialize};

use super::files::erase;
use super::proposal::{InboxAnswer, InboxRequest};
use crate::AssistantDirs;

pub(super) fn root(dirs: &AssistantDirs) -> PathBuf {
    dirs.data_dir.join("extension-drafts")
}

pub(super) fn dir(dirs: &AssistantDirs, id: &str) -> PathBuf {
    root(dirs).join(id)
}

/// The data of the trials frozen for a card, named by its digest, which the card carries.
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

/// What Bosco knows of the trials of a draft.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct Trial {
    /// A tool was called with values the model typed: the data is not all the owner's.
    #[serde(default)]
    pub made_up: bool,
    /// It holds the owner's data: a copy of what he has, or what a file he gave left there. Such a
    /// trial reaches only what he already approved.
    pub his: bool,
    /// The blank tables hold what a call read behind a secret, from an MCP tool or from a machine:
    /// they are then treated as his until they are begun again (2026-12-23).
    #[serde(default)]
    pub blank_his: bool,
    #[serde(default)]
    pub allowed: Allowed,
    /// The MCP tools that may act he let the trials use, with their declaration that day.
    #[serde(default)]
    pub acts: std::collections::BTreeMap<String, String>,
    /// The tools he let the trials hand his files to, with their declaration that day.
    #[serde(default)]
    pub files: std::collections::BTreeMap<String, String>,
    /// The Coordinator read what a tool made of one of his files: the trials' data counts as his,
    /// however often it is begun again.
    #[serde(default)]
    pub looked: bool,
    /// How each rendez-vous was tried.
    #[serde(default)]
    pub rehearsed: std::collections::BTreeMap<String, Rehearsed>,
}

/// The trials of one rendez-vous of a draft.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct Rehearsed {
    pub runs: u32,
    pub calls: u32,
    /// The files of the last one ([`digest_of`]), and what came of it.
    pub of: String,
    pub came: String,
}

/// The requests to a model the trials of one extension may make in a day.
pub(super) const TRIAL_CALLS: u32 = 10;

/// Counts one request of a trial of `id` on the day `day`; `false` once the day's are made. Kept
/// beside the drafts, so that beginning a trial again, or forgetting the draft, gives no more. The
/// caller holds the draft.
pub(super) fn count_call(dirs: &AssistantDirs, id: &str, day: &str) -> Result<bool, String> {
    let at = root(dirs).join(format!(".calls-{id}.json"));
    // Only a count never begun starts at nothing: a damaged one would give the day again.
    let unreadable = || {
        "Le compte des appels des essais de cette extension est illisible : Bosco n’appelle pas de modèle pour un essai.".to_owned()
    };
    let mut days: std::collections::BTreeMap<String, u32> = match fs::read(&at) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| unreadable())?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Default::default(),
        Err(_) => return Err(unreadable()),
    };
    let made = days.entry(day.to_owned()).or_default();
    if *made >= TRIAL_CALLS {
        return Ok(false);
    }
    *made += 1;
    crate::dirs::create_private(&root(dirs)).map_err(|error| error.to_string())?;
    let bytes = serde_json::to_vec(&days).map_err(|error| error.to_string())?;
    crate::private_file::write_atomically(&at, &bytes).map_err(|error| error.to_string())?;
    Ok(true)
}

/// Names one set of files: a rendez-vous tried on other files says nothing of these.
pub(super) fn digest_of(files: &Files) -> String {
    use sha2::Digest;
    let mut all = sha2::Sha256::new();
    for (name, text) in files {
        all.update(format!("{name}\0{}\0{text}", text.len()));
    }
    hex::encode(all.finalize())
}

/// Where the owner let the trials go before any approval.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct Allowed(Vec<Pair>);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Pair {
    origin: String,
    #[serde(default)]
    secret: Option<String>,
}

impl Allowed {
    pub(super) fn add(&mut self, origin: &str, secret: Option<&str>) {
        let pair = Pair {
            origin: origin.to_owned(),
            secret: secret.map(str::to_owned),
        };
        if !self.0.contains(&pair) {
            self.0.push(pair);
        }
    }

    pub(super) fn origins(&self) -> Vec<String> {
        self.0.iter().map(|pair| pair.origin.clone()).collect()
    }

    pub(super) fn secret(&self, origin: &str, secret: &str) -> bool {
        self.0
            .iter()
            .any(|pair| pair.origin == origin && pair.secret.as_deref() == Some(secret))
    }
}

/// The tables of the trials that hold nothing of his.
pub(super) const BLANK: &str = "blank.sqlite";

/// Marks the data of one kind of trial of `id` as the owner's: a call of it read something private
/// and may keep it, for a later call to send to a new address.
pub(super) fn mark_private(dirs: &AssistantDirs, id: &str, blank: bool) -> Result<(), String> {
    let mut state = trial(dirs, id);
    let held = if blank {
        &mut state.blank_his
    } else {
        &mut state.his
    };
    if std::mem::replace(held, true) {
        return Ok(());
    }
    keep_trial(dirs, id, &state)
}

pub(super) fn trial(dirs: &AssistantDirs, id: &str) -> Trial {
    let dir = dir(dirs, id);
    fs::read(dir.join("trial.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_else(|| Trial {
            his: dir.join("trial.sqlite").try_exists().unwrap_or(true),
            // Fresh blank tables get their record as they are made: without a readable one, those
            // there may hold private rows (observed 2026-12-23: a lost record freed them).
            blank_his: dir.join(BLANK).try_exists().unwrap_or(true),
            ..Trial::default()
        })
}

/// The same, for the trial that runs on the tables at `data`: blank ones are his by their own mark.
pub(super) fn trial_on(dirs: &AssistantDirs, id: &str, data: &Path) -> Trial {
    let mut trial = trial(dirs, id);
    if data.ends_with(BLANK) {
        trial.his = trial.blank_his;
    }
    trial
}

pub(super) fn keep_trial(dirs: &AssistantDirs, id: &str, trial: &Trial) -> Result<(), String> {
    let dir = dir(dirs, id);
    crate::dirs::create_private(&dir).map_err(|error| error.to_string())?;
    let bytes = serde_json::to_vec(trial).map_err(|error| error.to_string())?;
    crate::private_file::write_atomically(&dir.join("trial.json"), &bytes)
        .map_err(|error| error.to_string())
}

/// Forgets a draft once a version is approved: left there, it would bring back in the next change
/// what the owner just took out, and its old trial would hide his new rows (seen on 2026-12-23).
pub(super) fn forget(dirs: &AssistantDirs, id: &str) {
    let _ = fs::remove_dir_all(dir(dirs, id));
}

/// Freezes the trials' data for a card to come; its digest. An older card keeps its own until this
/// one is there ([`thaw`]).
pub(super) fn freeze(dirs: &AssistantDirs, id: &str) -> Result<String, String> {
    let staged = dir(dirs, id).join("proposed.new");
    super::files::copy(&dir(dirs, id).join("trial.sqlite"), &staged)?;
    let digest = super::files::digest(&staged)?;
    let to = proposed(dirs, id, &digest);
    fs::rename(&staged, to).map_err(|error| error.to_string())?;
    Ok(digest)
}

/// Forgets the data frozen for the cards that `digest`'s replaced.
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
