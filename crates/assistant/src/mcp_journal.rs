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

/// A secret a save creates, known by the time it writes it: one stored by anyone else under the
/// name is left alone.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Created {
    pub name: String,
    pub set_at: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct Journal {
    pub secret: Option<Created>,
    pub changes: Vec<Change>,
}

impl Journal {
    /// Records the save before its next write.
    pub(crate) fn record(&self, config_dir: &Path) -> std::io::Result<()> {
        let bytes = serde_json::to_vec(self).map_err(std::io::Error::other)?;
        crate::persona_editor::write_atomically(&config_dir.join(FILE), &bytes)
    }

    /// Records, then creates the secret `name`: `false`, with nothing stored, when the name is
    /// taken.
    pub(crate) fn store_secret(
        &mut self,
        config_dir: &Path,
        name: &str,
        value: &str,
    ) -> std::io::Result<bool> {
        // To the nanosecond: what tells this write from any other of the name.
        let set_at = time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .map_err(std::io::Error::other)?;
        self.secret = Some(Created {
            name: name.to_owned(),
            set_at: set_at.clone(),
        });
        self.record(config_dir)?;
        let created = crate::secrets::create(config_dir, name, value, &set_at)
            .map_err(std::io::Error::other)?;
        if !created {
            self.secret = None;
            self.record(config_dir)?;
        }
        Ok(created)
    }

    /// The save is whole: nothing is to be taken back. When that cannot be written down, the
    /// save is taken back now, as the next start would.
    pub(crate) fn finish(&self, config_dir: &Path) -> std::io::Result<()> {
        if let Err(error) = std::fs::remove_file(config_dir.join(FILE)) {
            self.take_back(config_dir)?;
            return Err(error);
        }
        Ok(())
    }

    /// Undoes what was written of this save. A file the owner changed since is left as it is.
    fn take_back(&self, config_dir: &Path) -> std::io::Result<()> {
        for change in self.changes.iter().rev() {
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
        // Kept for the next try when the vault cannot be written now.
        if let Some(secret) = &self.secret {
            crate::secrets::remove_set_at(config_dir, &secret.name, &secret.set_at)
                .map_err(std::io::Error::other)?;
        }
        Ok(())
    }
}

/// Takes back the save a journal on disk describes, when there is one.
pub(crate) fn undo(config_dir: &Path) -> std::io::Result<()> {
    let bytes = match std::fs::read(config_dir.join(FILE)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let journal: Journal = serde_json::from_slice(&bytes).map_err(std::io::Error::other)?;
    journal.take_back(config_dir)?;
    std::fs::remove_file(config_dir.join(FILE))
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
        let mut journal = Journal {
            secret: None,
            changes: vec![
                change(&new, None),
                change(&old, Some("before")),
                change(&edited, Some("before")),
            ],
        };
        assert!(journal.store_secret(dir.path(), "mcp_x", "value").unwrap());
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

    fn saving(dir: &Path) -> (Journal, PathBuf) {
        let file = dir.join("persona-mcp.json");
        let journal = Journal {
            secret: None,
            changes: vec![Change {
                file: file.clone(),
                before: None,
                after: "after".to_owned(),
            }],
        };
        (journal, file)
    }

    // Given a form's save cut between its secret and its declaration, or after both
    // When it is taken back
    // Then neither is left
    #[test]
    fn a_secret_and_its_declaration_go_together() {
        let dir = tempfile::tempdir().unwrap();
        let _key = crate::vault::install_test_key(dir.path());
        for written in [false, true] {
            let (mut journal, file) = saving(dir.path());
            assert!(journal.store_secret(dir.path(), "mcp_x", "value").unwrap());
            if written {
                std::fs::write(&file, "after").unwrap();
            }
            undo(dir.path()).unwrap();
            assert!(!file.exists());
            assert!(crate::secrets::list(dir.path()).unwrap().is_empty());
        }
    }

    // Given a secret of the name stored by someone else, before or after the save's own
    // When the save creates its secret, or is taken back
    // Then that secret is neither overwritten nor removed
    #[test]
    fn a_save_touches_only_the_secret_it_created() {
        let dir = tempfile::tempdir().unwrap();
        let _key = crate::vault::install_test_key(dir.path());
        let value = || crate::secrets::get(dir.path(), "mcp_x").unwrap();
        crate::secrets::set(dir.path(), "mcp_x", "theirs").unwrap();
        let (mut journal, _) = saving(dir.path());
        assert!(!journal.store_secret(dir.path(), "mcp_x", "ours").unwrap());
        undo(dir.path()).unwrap();
        assert_eq!(value().as_deref(), Some("theirs"));

        crate::secrets::remove(dir.path(), "mcp_x").unwrap();
        let (mut journal, _) = saving(dir.path());
        assert!(journal.store_secret(dir.path(), "mcp_x", "ours").unwrap());
        std::thread::sleep(std::time::Duration::from_millis(5));
        crate::secrets::set(dir.path(), "mcp_x", "theirs").unwrap();
        undo(dir.path()).unwrap();
        assert_eq!(value().as_deref(), Some("theirs"));
    }

    // Given a save whose journal cannot be closed
    // When it finishes
    // Then it says so and everything it wrote is taken back
    #[test]
    fn a_save_that_cannot_be_closed_is_taken_back() {
        let dir = tempfile::tempdir().unwrap();
        let _key = crate::vault::install_test_key(dir.path());
        let (mut journal, file) = saving(dir.path());
        assert!(journal.store_secret(dir.path(), "mcp_x", "value").unwrap());
        std::fs::write(&file, "after").unwrap();
        std::fs::remove_file(dir.path().join(FILE)).unwrap();
        assert!(journal.finish(dir.path()).is_err());
        assert!(!file.exists());
        assert!(crate::secrets::list(dir.path()).unwrap().is_empty());
    }
}
