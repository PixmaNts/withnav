//! What a sheet's save changes, written down before it changes it: a save that stops part way, by
//! a refusal or a crash, is taken back at once or at the next start. The journal holds the texts
//! of files that carry references only, and the new secret's name, never its value.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const FILE: &str = ".mcp-install.json";

/// One file as the save found it and as it leaves it.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Change {
    pub file: PathBuf,
    /// `None`: the file did not exist.
    pub before: Option<String>,
    pub after: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct Journal {
    /// A secret the save creates; no earlier one had this name.
    pub secret: Option<String>,
    pub changes: Vec<Change>,
}

impl Journal {
    /// Records the save before its next write.
    pub(crate) fn record(&self, config_dir: &Path) -> std::io::Result<()> {
        let bytes = serde_json::to_vec(self).map_err(std::io::Error::other)?;
        crate::persona_editor::write_atomically(&config_dir.join(FILE), &bytes)
    }

    /// The save is whole: nothing is to be taken back.
    pub(crate) fn commit(config_dir: &Path) -> std::io::Result<()> {
        std::fs::remove_file(config_dir.join(FILE))
    }
}

/// Takes back the save a journal describes, when there is one. A file the owner changed since is
/// left as it is.
pub(crate) fn undo(config_dir: &Path) -> std::io::Result<()> {
    let bytes = match std::fs::read(config_dir.join(FILE)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let journal: Journal = serde_json::from_slice(&bytes).map_err(std::io::Error::other)?;
    for change in journal.changes.iter().rev() {
        if !std::fs::read_to_string(&change.file).is_ok_and(|now| now == change.after) {
            continue;
        }
        match &change.before {
            Some(before) => {
                crate::persona_editor::write_atomically(&change.file, before.as_bytes())?;
            }
            None => std::fs::remove_file(&change.file)?,
        }
    }
    // Names are readable while the vault is locked: a secret never stored is not waited for.
    let stored = |name: &str| {
        crate::secrets::list(config_dir)
            .map(|secrets| secrets.iter().any(|secret| secret.name == name))
            .map_err(std::io::Error::other)
    };
    if let Some(name) = &journal.secret
        && stored(name)?
    {
        // Kept for the next try when the vault cannot be written now.
        crate::secrets::remove(config_dir, name).map_err(std::io::Error::other)?;
    }
    Journal::commit(config_dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Given a save cut after it stored the secret and wrote both files
    // When it is taken back, as the next start does
    // Then the files are as before, the new file is gone, the secret is gone and nothing is left
    //   to undo; a file the owner changed since is kept
    #[test]
    fn a_save_cut_in_the_middle_is_taken_back() {
        let dir = tempfile::tempdir().unwrap();
        let _key = crate::vault::install_test_key(dir.path());
        let (old, new, edited) = (
            dir.path().join("persona.md"),
            dir.path().join("persona-mcp.json"),
            dir.path().join("edited.md"),
        );
        let change = |file: &Path, before: Option<&str>| Change {
            file: file.to_path_buf(),
            before: before.map(str::to_owned),
            after: "after".to_owned(),
        };
        let journal = Journal {
            secret: Some("mcp_x".to_owned()),
            changes: vec![
                change(&new, None),
                change(&old, Some("before")),
                change(&edited, Some("before")),
            ],
        };
        journal.record(dir.path()).unwrap();
        crate::secrets::set(dir.path(), "mcp_x", "value").unwrap();
        for (file, text) in [(&new, "after"), (&old, "after"), (&edited, "by hand")] {
            std::fs::write(file, text).unwrap();
        }
        undo(dir.path()).unwrap();
        assert!(!new.exists());
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "before");
        assert_eq!(std::fs::read_to_string(&edited).unwrap(), "by hand");
        assert!(crate::secrets::list(dir.path()).unwrap().is_empty());
        assert!(!dir.path().join(FILE).exists());
        undo(dir.path()).unwrap();
    }
}
