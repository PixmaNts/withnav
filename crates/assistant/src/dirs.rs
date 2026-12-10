//! Where the assistant keeps its configuration and its data, apart from WithNav's.
//!
//! Every path the shared session service writes under (the conversation database, secrets,
//! permission rules and validations, flow captures, logs) comes from [`AssistantDirs`], passed
//! explicitly: nothing here reads or sets a process-wide variable, and a directory that overlaps
//! WithNav's own configuration or data is refused, so the two products never share a database or
//! a credential file.

use std::path::{Path, PathBuf};

use withnav_harness::agent::instructions::RulesRoots;
use withnav_harness::session::SessionConfig;

/// The folder name of the assistant's per-user directories (`~/.config/withnav-assistant`,
/// `~/.local/share/withnav-assistant` on Linux).
pub const APP_NAME: &str = "withnav-assistant";

/// The conversation database, in the data directory.
pub const HISTORY_DB: &str = "assistant.db";

#[derive(Debug, thiserror::Error)]
pub enum DirsError {
    #[error("cannot resolve the user's directories; pass --home")]
    NoHome,
    #[error("the assistant's directories must be absolute: {0}")]
    Relative(PathBuf),
    #[error("{path} overlaps WithNav's own directory {withnav}; choose another --home")]
    WithNavOverlap { path: PathBuf, withnav: PathBuf },
    #[error("{path} is ambiguous ({reason}); give a plain absolute path without '..'")]
    Ambiguous { path: PathBuf, reason: String },
    #[error("cannot create {path}: {source}")]
    Create {
        path: PathBuf,
        source: std::io::Error,
    },
}

/// The assistant's configuration and data directories, and the folder its sessions work in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssistantDirs {
    /// `models.json`, `auth.json`, `config.json`.
    pub config_dir: PathBuf,
    /// The conversation database, secrets, permission rules, captures and logs.
    pub data_dir: PathBuf,
    /// The working folder of every session: the assistant's own, never a project checkout.
    pub workspace: PathBuf,
}

impl AssistantDirs {
    /// Everything under one folder: `<home>/config`, `<home>/data` and `<home>/data/workspace`.
    pub fn under(home: &Path) -> Result<Self, DirsError> {
        if !home.is_absolute() {
            return Err(DirsError::Relative(home.to_path_buf()));
        }
        let data_dir = home.join("data");
        Ok(Self {
            config_dir: home.join("config"),
            workspace: data_dir.join("workspace"),
            data_dir,
        })
    }

    /// The current user's directories for [`APP_NAME`].
    pub fn user() -> Result<Self, DirsError> {
        let dirs = directories::ProjectDirs::from("", "", APP_NAME).ok_or(DirsError::NoHome)?;
        let data_dir = dirs.data_dir().to_path_buf();
        Ok(Self {
            config_dir: dirs.config_dir().to_path_buf(),
            workspace: data_dir.join("workspace"),
            data_dir,
        })
    }

    /// Refuses a directory equal to, inside or containing one of `withnav`'s.
    ///
    /// The comparison is made on the paths as written and on their resolved form: the longest
    /// existing ancestor is canonicalized (following every symlink in it) and the missing rest
    /// appended. A path with a `..` component, or whose existing part cannot be resolved, is
    /// refused rather than guessed at, since a symlinked ancestor followed by `..` can name a
    /// directory a lexical comparison does not see. This keeps the two products' files apart
    /// on an ordinary file system; it is not a sandbox: a bind mount, a hard link or a symlink
    /// created after this check is not detected.
    pub fn check_apart_from(&self, withnav: &[PathBuf]) -> Result<(), DirsError> {
        let mut theirs = Vec::with_capacity(withnav.len() * 2);
        for other in withnav {
            theirs.push((other.clone(), other.clone()));
            theirs.push((resolve(other)?, other.clone()));
        }
        for path in [&self.config_dir, &self.data_dir, &self.workspace] {
            let resolved = resolve(path)?;
            for ours in [path, &resolved] {
                for (other, named) in &theirs {
                    if ours.starts_with(other) || other.starts_with(ours) {
                        return Err(DirsError::WithNavOverlap {
                            path: path.clone(),
                            withnav: named.clone(),
                        });
                    }
                }
            }
        }
        Ok(())
    }

    /// [`Self::check_apart_from`] WithNav's configured directories on this machine.
    pub fn check_apart_from_withnav(&self) -> Result<(), DirsError> {
        let withnav: Vec<PathBuf> = [
            withnav_harness::provider::dirs::config_dir(),
            withnav_harness::provider::dirs::data_dir(),
        ]
        .into_iter()
        .flatten()
        .collect();
        self.check_apart_from(&withnav)
    }

    /// Creates the three directories, private to the user on Unix.
    pub fn create(&self) -> Result<(), DirsError> {
        for path in [&self.config_dir, &self.data_dir, &self.workspace] {
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            builder.create(path).map_err(|source| DirsError::Create {
                path: path.clone(),
                source,
            })?;
        }
        Ok(())
    }

    pub fn history_db(&self) -> PathBuf {
        self.data_dir.join(HISTORY_DB)
    }

    /// The work store: mail, cursors, source health, digests (`store` module).
    pub fn work_db(&self) -> PathBuf {
        self.data_dir.join(crate::store::WORK_DB)
    }

    /// The engine's database: definitions, events, runs, tasks and cards.
    pub fn engine_db(&self) -> PathBuf {
        self.data_dir.join("engine.db")
    }

    /// Paired browser sessions and pending pairing codes, apart from the engine's data.
    pub fn browser_db(&self) -> PathBuf {
        self.data_dir.join("browser.db")
    }

    /// Present only in a home `assistant seed-demo` made for demonstration data; the engine
    /// refuses demonstration writes without it.
    pub fn demo_marker(&self) -> PathBuf {
        assistant_engine::demo::marker(&self.engine_db())
    }

    /// The model catalogue: always the assistant's own, never one found in a workspace.
    pub fn models_path(&self) -> PathBuf {
        self.config_dir.join("models.json")
    }

    /// The session service's configuration. No home directory is given for local rules and
    /// skills: the user's global instruction files are WithNav's and coding agents', not the
    /// assistant's.
    pub fn session_config(&self) -> SessionConfig {
        SessionConfig {
            models_path: Some(self.models_path()),
            config_dir: self.config_dir.clone(),
            history_db: self.history_db(),
            data_dir: self.data_dir.clone(),
            rules_roots: RulesRoots { home: None },
        }
    }
}

/// `path` with its longest existing ancestor canonicalized and the missing components appended.
/// Refuses a relative path, a `..` component, and an existing part that cannot be resolved
/// (permission denied, a dangling or looping symlink): none of them can be compared safely.
fn resolve(path: &Path) -> Result<PathBuf, DirsError> {
    use std::path::Component;
    if !path.is_absolute() {
        return Err(DirsError::Relative(path.to_path_buf()));
    }
    let ambiguous = |reason: String| DirsError::Ambiguous {
        path: path.to_path_buf(),
        reason,
    };
    if path.components().any(|c| c == Component::ParentDir) {
        return Err(ambiguous("it contains '..'".into()));
    }
    let mut existing = path;
    let mut missing = Vec::new();
    loop {
        match std::fs::symlink_metadata(existing) {
            Ok(_) => break,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let (Some(parent), Some(name)) = (existing.parent(), existing.file_name()) else {
                    return Err(ambiguous("no part of it exists".into()));
                };
                missing.push(name.to_owned());
                existing = parent;
            }
            Err(error) => return Err(ambiguous(format!("{}: {error}", existing.display()))),
        }
    }
    let mut resolved = std::fs::canonicalize(existing)
        .map_err(|error| ambiguous(format!("{}: {error}", existing.display())))?;
    resolved.extend(missing.iter().rev());
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake user's WithNav directories, created under a temporary root.
    fn fake_withnav() -> (tempfile::TempDir, PathBuf, [PathBuf; 2]) {
        let root = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(root.path()).unwrap();
        let withnav = [
            base.join("home/.config/withnav"),
            base.join("home/.local/share/withnav"),
        ];
        for dir in &withnav {
            std::fs::create_dir_all(dir).unwrap();
        }
        (root, base, withnav)
    }

    fn refused(home: &Path, withnav: &[PathBuf]) -> DirsError {
        AssistantDirs::under(home)
            .unwrap()
            .check_apart_from(withnav)
            .expect_err(&home.display().to_string())
    }

    // Given a symlink whose target is WithNav's data directory or one of its ancestors
    // When the assistant's home goes through it
    // Then the overlap is seen on the resolved path and refused
    #[cfg(unix)]
    #[test]
    fn a_symlinked_ancestor_cannot_alias_withnavs_directories() {
        let (_root, base, withnav) = fake_withnav();
        std::os::unix::fs::symlink(base.join("home/.local/share"), base.join("share-link"))
            .unwrap();
        std::os::unix::fs::symlink(&withnav[1], base.join("withnav-link")).unwrap();
        for home in [
            base.join("share-link/withnav/assistant"),
            base.join("withnav-link"),
        ] {
            assert!(
                matches!(refused(&home, &withnav), DirsError::WithNavOverlap { .. }),
                "{}",
                home.display()
            );
        }
        // An existing data folder that is itself a symlink into WithNav's data.
        let home = base.join("assistant");
        std::fs::create_dir_all(&home).unwrap();
        std::os::unix::fs::symlink(&withnav[1], home.join("data")).unwrap();
        assert!(matches!(
            refused(&home, &withnav),
            DirsError::WithNavOverlap { .. }
        ));
        // WithNav's own directory reached through a symlink: the assistant's real path is
        // inside the symlink's target.
        let real = base.join("real-config");
        std::fs::create_dir_all(&real).unwrap();
        std::os::unix::fs::symlink(&real, base.join("home/.config/withnav-alias")).unwrap();
        let aliased = [base.join("home/.config/withnav-alias")];
        assert!(matches!(
            refused(&real.join("assistant"), &aliased),
            DirsError::WithNavOverlap { .. }
        ));
    }

    // Given a home written with '..'
    // When it would reach WithNav's data, or even when it would not
    // Then it is refused as ambiguous rather than compared lexically
    #[test]
    fn a_parent_traversal_is_refused() {
        let (_root, base, withnav) = fake_withnav();
        for home in [
            base.join("home/elsewhere/../.local/share/withnav/assistant"),
            base.join("home/.local/share/withnav-assistant/../withnav"),
            base.join("apart/../also-apart"),
        ] {
            assert!(
                matches!(refused(&home, &withnav), DirsError::Ambiguous { .. }),
                "{}",
                home.display()
            );
            assert!(!home.join("data").exists());
        }
    }

    // Given a plain home apart from WithNav, existing or not
    // When it is checked and created
    // Then it is accepted and every directory made for it is private to the user
    #[test]
    fn a_plain_home_apart_is_accepted_and_private() {
        let (_root, base, withnav) = fake_withnav();
        let dirs = AssistantDirs::under(&base.join("home/.local/share/withnav-assistant")).unwrap();
        dirs.check_apart_from(&withnav).unwrap();
        dirs.create().unwrap();
        dirs.check_apart_from(&withnav).unwrap();
        #[cfg(unix)]
        for path in [&dirs.config_dir, &dirs.data_dir, &dirs.workspace] {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "{}", path.display());
        }
    }

    #[test]
    fn a_home_holds_config_data_and_workspace() {
        let home = std::env::temp_dir().join("assistant-home");
        let dirs = AssistantDirs::under(&home).unwrap();
        assert_eq!(dirs.config_dir, home.join("config"));
        assert_eq!(dirs.data_dir, home.join("data"));
        assert_eq!(dirs.workspace, home.join("data").join("workspace"));
        let config = dirs.session_config();
        assert_eq!(config.history_db, home.join("data").join(HISTORY_DB));
        assert_eq!(
            config.models_path,
            Some(home.join("config").join("models.json"))
        );
        assert!(config.rules_roots.home.is_none());
        assert!(AssistantDirs::under(Path::new("relative")).is_err());
    }

    #[test]
    fn a_directory_overlapping_withnavs_is_refused() {
        let root = std::env::temp_dir().join("overlap");
        let withnav = [
            root.join(".config/withnav"),
            root.join(".local/share/withnav"),
            root.join("shared/data/withnav"),
        ];
        // Inside WithNav's config, equal to its data's parent layout, and containing a WithNav
        // directory in the assistant's own data folder.
        for home in [
            root.join(".config/withnav/assistant"),
            root.join(".local/share/withnav"),
            root.join("shared"),
        ] {
            let dirs = AssistantDirs::under(&home).unwrap();
            assert!(
                matches!(
                    dirs.check_apart_from(&withnav),
                    Err(DirsError::WithNavOverlap { .. })
                ),
                "{}",
                home.display()
            );
        }
        let apart = AssistantDirs::under(&root.join(".local/share/withnav-assistant")).unwrap();
        apart.check_apart_from(&withnav).unwrap();
    }
}
