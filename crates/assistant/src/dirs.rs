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

/// The folder name of the assistant's per-user directories. On Linux: `~/.config/bosco`, which holds
/// the service's variables and credentials and the vault's key, and the default configuration in its
/// `config`; `~/.local/share/bosco` for the default data.
pub const APP_NAME: &str = "bosco";

/// The optional file, in the configuration directory, that moves the persona folders.
pub const SETTINGS_FILE: &str = "bosco.json";

/// The conversation database, in the data directory.
pub const HISTORY_DB: &str = "assistant.db";

#[derive(Debug, thiserror::Error)]
pub enum DirsError {
    #[error("cannot resolve the user's directories; pass --home")]
    NoHome,
    #[error("Bosco's directories must be absolute: {0}")]
    Relative(PathBuf),
    #[error("{path} overlaps WithNav's own directory {withnav}; choose another --home")]
    WithNavOverlap { path: PathBuf, withnav: PathBuf },
    #[error("{path} is ambiguous ({reason}); give a plain absolute path without '..'")]
    Ambiguous { path: PathBuf, reason: String },
    #[error("invalid {path}: {reason}")]
    Settings { path: PathBuf, reason: String },
    #[error("cannot create {path}: {source}")]
    Create {
        path: PathBuf,
        source: std::io::Error,
    },
}

/// The largest automatic-task concurrent or hourly bound: settings and persona definitions
/// accept integers from 1 to this value.
pub(crate) const AUTO_TASK_BOUND_MAX: usize = 100;

/// The limits on automatic task starts, from `bosco.json`'s optional `auto_tasks` object.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AutoTaskSettings {
    /// Automatic tasks running at once per persona.
    pub per_persona: usize,
    /// Automatic tasks running at once across all personas.
    pub total: usize,
    /// Automatic starts per persona in one UTC hour.
    pub per_hour: usize,
}

impl Default for AutoTaskSettings {
    fn default() -> Self {
        Self {
            per_persona: 1,
            total: 4,
            per_hour: 6,
        }
    }
}

/// The assistant's configuration and data directories, where its personas are defined and
/// where each of them works.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssistantDirs {
    /// `models.json`, `auth.json`, `config.json`, `bosco.json`, `secrets.json`.
    pub config_dir: PathBuf,
    /// The conversation databases, secrets, permission rules, captures and logs.
    pub data_dir: PathBuf,
    /// The working folder of the tool-less profile's sessions (`ask`, mail extraction), never a
    /// persona's.
    pub workspace: PathBuf,
    /// The persona definitions (`<id>.md`) and each persona's shipped skills
    /// (`<id>/.agents/skills`): configuration, which no persona session works in.
    pub personas_dir: PathBuf,
    /// Where a persona works when its definition names no `root`: `<persona_roots>/<id>`.
    pub persona_roots: PathBuf,
    /// Automatic task bounds read once from `bosco.json`, or their defaults.
    pub auto_tasks: AutoTaskSettings,
    /// Whoever reaches the web host is the owner: `bosco.json` says so, or the flag of `serve`.
    pub authentication_off: bool,
}

/// Automatic task bounds read from the optional `auto_tasks` object of `bosco.json`,
/// defaulting each key when absent; any other key or value refuses the start.
fn auto_task_settings(
    value: Option<serde_json::Value>,
    invalid: &impl Fn(String) -> DirsError,
) -> Result<AutoTaskSettings, DirsError> {
    parse_auto_tasks(value).map_err(invalid)
}

/// [`auto_task_settings`] without the file's error type, for the settings route.
pub(crate) fn parse_auto_tasks(
    value: Option<serde_json::Value>,
) -> Result<AutoTaskSettings, String> {
    const KEYS: [&str; 3] = ["per_persona", "total", "per_hour"];
    let defaults = AutoTaskSettings::default();
    let Some(value) = value else {
        return Ok(defaults);
    };
    let serde_json::Value::Object(map) = value else {
        return Err(format!(
            "auto_tasks must be an object with {}",
            KEYS.join(", ")
        ));
    };
    for key in map.keys() {
        if !KEYS.contains(&key.as_str()) {
            return Err(format!(
                "auto_tasks: unknown field {key:?}; the fields are {}",
                KEYS.join(", ")
            ));
        }
    }
    let bound = |key: &str, default: usize| -> Result<usize, String> {
        let Some(value) = map.get(key) else {
            return Ok(default);
        };
        let message =
            || format!("auto_tasks.{key} must be an integer from 1 to {AUTO_TASK_BOUND_MAX}");
        match value.as_u64() {
            Some(value @ 1..=100) => usize::try_from(value).map_err(|_| message()),
            _ => Err(message()),
        }
    };
    Ok(AutoTaskSettings {
        per_persona: bound("per_persona", defaults.per_persona)?,
        total: bound("total", defaults.total)?,
        per_hour: bound("per_hour", defaults.per_hour)?,
    })
}

impl AssistantDirs {
    /// Everything under one folder: `<home>/config` (its definitions in `config/personas`),
    /// `<home>/data` and the personas' working folders in `<home>/personas`.
    pub fn under(home: &Path) -> Result<Self, DirsError> {
        if !home.is_absolute() {
            return Err(DirsError::Relative(home.to_path_buf()));
        }
        let config_dir = home.join("config");
        let data_dir = home.join("data");
        Ok(Self {
            personas_dir: config_dir.join("personas"),
            persona_roots: home.join("personas"),
            workspace: data_dir.join("workspace"),
            config_dir,
            data_dir,
            auto_tasks: AutoTaskSettings::default(),
            authentication_off: false,
        })
    }

    /// The current user's directories for [`APP_NAME`], the definitions in
    /// `<config>/personas` and the working folders in `~/.bosco`. The configuration is one folder
    /// down, because backups copy it whole and the vault's key, beside it, must stay out of them.
    pub fn user() -> Result<Self, DirsError> {
        let dirs = directories::ProjectDirs::from("", "", APP_NAME).ok_or(DirsError::NoHome)?;
        let home = directories::BaseDirs::new().ok_or(DirsError::NoHome)?;
        let config_dir = dirs.config_dir().join("config");
        let data_dir = dirs.data_dir().to_path_buf();
        Ok(Self {
            personas_dir: config_dir.join("personas"),
            persona_roots: home.home_dir().join(".bosco"),
            workspace: data_dir.join("workspace"),
            config_dir,
            data_dir,
            auto_tasks: AutoTaskSettings::default(),
            authentication_off: false,
        })
    }

    /// These directories with the persona folders `<config>/bosco.json` sets, when it
    /// exists: `{"personas_dir": "<absolute path>", "persona_roots": "<absolute path>"}`, both
    /// optional, beside `auto_tasks`, `timezone`, `backups`, `memory`, `public_access` and `authentication`, no
    /// other field. An
    /// unreadable or invalid file refuses the start.
    pub fn configured(mut self) -> Result<Self, DirsError> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Settings {
            personas_dir: Option<PathBuf>,
            persona_roots: Option<PathBuf>,
            auto_tasks: Option<serde_json::Value>,
            timezone: Option<serde_json::Value>,
            backups: Option<serde_json::Value>,
            memory: Option<serde_json::Value>,
            public_access: Option<serde_json::Value>,
            /// A `null` is a value like another, to be refused, not an absent key.
            #[serde(default, deserialize_with = "written")]
            authentication: Option<serde_json::Value>,
        }
        fn written<'de, D: serde::Deserializer<'de>>(
            value: D,
        ) -> Result<Option<serde_json::Value>, D::Error> {
            serde::Deserialize::deserialize(value).map(Some)
        }
        let path = self.config_dir.join(SETTINGS_FILE);
        let invalid = |reason: String| DirsError::Settings {
            path: path.clone(),
            reason,
        };
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(self),
            Err(error) => return Err(invalid(error.to_string())),
        };
        // A derived reader also takes a list, whose last item would turn authentication off unnamed.
        if !text.trim_start().starts_with('{') {
            return Err(invalid("the file must be a JSON object".to_owned()));
        }
        let settings: Settings = serde_json::from_str(&text).map_err(|e| invalid(e.to_string()))?;
        self.auto_tasks = auto_task_settings(settings.auto_tasks, &invalid)?;
        // Checked here so a hand edit is refused at start; the server reads the value itself.
        crate::settings::time_zone_of(settings.timezone.as_ref()).map_err(&invalid)?;
        crate::settings::backups_of(settings.backups.as_ref()).map_err(&invalid)?;
        crate::settings::memory_of(settings.memory.as_ref()).map_err(&invalid)?;
        // Read by `serve` alone, which can be told to use other values: a wrong address must not
        // stop the command that repairs it.
        let _ = settings.public_access;
        self.authentication_off =
            crate::settings::authentication_off(settings.authentication.as_ref())
                .map_err(&invalid)?;
        for (field, value, slot) in [
            (
                "personas_dir",
                settings.personas_dir,
                &mut self.personas_dir,
            ),
            (
                "persona_roots",
                settings.persona_roots,
                &mut self.persona_roots,
            ),
        ] {
            if let Some(value) = value {
                if !value.is_absolute()
                    || value
                        .components()
                        .any(|c| c == std::path::Component::ParentDir)
                {
                    return Err(invalid(format!(
                        "{field} must be an absolute path without '..'"
                    )));
                }
                // A backup copies these folders whole.
                let resolved = resolve(&value)?;
                for secret in service_secrets() {
                    let real = resolve(&secret)?;
                    if [(&value, &secret), (&resolved, &real)]
                        .iter()
                        .any(|(ours, secret)| secret.starts_with(ours) || ours.starts_with(secret))
                    {
                        return Err(invalid(format!(
                            "{field} must not hold the service's secrets, such as {}",
                            secret.display()
                        )));
                    }
                }
                *slot = value;
            }
        }
        Ok(self)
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
        for path in [
            &self.config_dir,
            &self.data_dir,
            &self.workspace,
            &self.personas_dir,
            &self.persona_roots,
        ] {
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
        self.check_apart_from(&withnav_dirs())
    }

    /// Why `root` cannot be a persona's working folder, if it cannot: it is equal to, inside or
    /// containing the configuration, data or definitions folder, one of `withnav`'s directories
    /// or one of `others` (the other personas' roots), or it lies, as written or resolved,
    /// under a folder holding a `.git` entry, where the harness's discovery would climb into
    /// the checkout's own files. Compared as written and resolved, as
    /// [`Self::check_apart_from`] does.
    pub fn root_refusal(
        &self,
        root: &Path,
        others: &[&Path],
        withnav: &[PathBuf],
    ) -> Result<Option<String>, DirsError> {
        self.root_refusal_below(root, others, withnav, None)
    }

    /// [`Self::root_refusal`] looking for a `.git` entry only in folders inside `boundary`, when
    /// given: a test's temporary folder may itself lie in a checkout it does not control.
    pub(crate) fn root_refusal_below(
        &self,
        root: &Path,
        others: &[&Path],
        withnav: &[PathBuf],
        boundary: Option<&Path>,
    ) -> Result<Option<String>, DirsError> {
        let resolved = resolve(root)?;
        let mut taken: Vec<(PathBuf, String)> = Vec::new();
        for (path, what) in [
            (&self.config_dir, "Bosco's configuration"),
            (&self.data_dir, "Bosco's data"),
            (&self.personas_dir, "the persona definitions"),
        ] {
            taken.push((path.clone(), format!("{what} {}", path.display())));
        }
        for path in withnav {
            taken.push((path.clone(), format!("WithNav's {}", path.display())));
        }
        for path in others {
            taken.push((
                path.to_path_buf(),
                format!("another persona's root {}", path.display()),
            ));
        }
        for (path, named) in taken {
            let theirs = [resolve(&path)?, path];
            for ours in [root, resolved.as_path()] {
                if theirs
                    .iter()
                    .any(|other| ours.starts_with(other) || other.starts_with(ours))
                {
                    return Ok(Some(format!("it overlaps {named}")));
                }
            }
        }
        // Sessions run in the root as written and the harness's discovery climbs that path, so
        // both the written and the resolved ancestors are searched.
        for path in [root, resolved.as_path()] {
            if let Some(checkout) = path
                .ancestors()
                .take_while(|dir| boundary.is_none_or(|b| dir.starts_with(b)))
                .find(|dir| std::fs::symlink_metadata(dir.join(".git")).is_ok())
            {
                return Ok(Some(format!(
                    "{} holds a .git entry, which session discovery treats as a checkout root",
                    checkout.display()
                )));
            }
        }
        Ok(None)
    }

    /// Creates the configuration, data, workspace and definitions directories, private to the
    /// user on Unix. The personas' roots are created once their definitions are checked.
    pub fn create(&self) -> Result<(), DirsError> {
        for path in [
            &self.config_dir,
            &self.data_dir,
            &self.workspace,
            &self.personas_dir,
        ] {
            create_private(path)?;
        }
        Ok(())
    }

    pub fn history_db(&self) -> PathBuf {
        self.data_dir.join(HISTORY_DB)
    }

    /// The engine's database: definitions, events, runs, tasks and cards.
    pub fn engine_db(&self) -> PathBuf {
        self.data_dir.join("engine.db")
    }

    /// Paired browser sessions and pending pairing codes, apart from the engine's data.
    pub fn browser_db(&self) -> PathBuf {
        self.data_dir.join("browser.db")
    }

    /// Present only in a home `bosco seed-demo` made for demonstration data; the engine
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

/// The application names the assistant had before [`APP_NAME`]: their per-user folders may
/// still hold an earlier configuration, database or model key on this machine.
pub const EARLIER_APP_NAMES: [&str; 3] =
    ["assistant", "withnav-assistant", "withnav-assistant-poc"];

/// `~/.config/bosco`, where the service's variables, credentials and vault key are, whatever the
/// home. `None` without a user's home directory.
fn service_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", APP_NAME).map(|dirs| dirs.config_dir().to_path_buf())
}

/// What [`service_dir`] holds that no backup may copy and no persona may read.
fn service_secrets() -> Vec<PathBuf> {
    let names = [
        crate::service::ENV_FILE,
        crate::service::CREDENTIALS_DIR,
        crate::vault::DEFAULT_KEY_FILE,
    ];
    service_dir().map_or_else(Vec::new, |dir| names.map(|name| dir.join(name)).to_vec())
}

impl AssistantDirs {
    /// The folders no persona's file tool may touch: the assistant's configuration, its persona
    /// definitions (wherever `bosco.json` puts them), its data and the tool-less profile's
    /// workspace, `withnav`'s directories, and the per-user folders of [`APP_NAME`], where the
    /// vault's key and the service's variables are whatever the home, and of
    /// [`EARLIER_APP_NAMES`]. One that holds the personas' folders is left out: a home may be
    /// there, and its own configuration, its data and the service's secrets are listed apart.
    pub fn protected(&self, withnav: &[PathBuf]) -> Vec<PathBuf> {
        let mut dirs = vec![
            self.config_dir.clone(),
            self.personas_dir.clone(),
            self.data_dir.clone(),
            self.workspace.clone(),
        ];
        dirs.extend(withnav.iter().cloned());
        dirs.extend(service_secrets());
        for name in [APP_NAME].iter().chain(&EARLIER_APP_NAMES) {
            if let Some(user) = directories::ProjectDirs::from("", "", name) {
                dirs.extend(
                    [user.config_dir(), user.data_dir()]
                        .into_iter()
                        .filter(|folder| !self.persona_roots.starts_with(folder))
                        .map(Path::to_path_buf),
                );
            }
        }
        dirs
    }
}

/// WithNav's configuration and data directories on this machine, as its overrides resolve them.
pub fn withnav_dirs() -> Vec<PathBuf> {
    [
        withnav_harness::provider::dirs::config_dir(),
        withnav_harness::provider::dirs::data_dir(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Creates `path` and its missing parents, private to the user on Unix.
pub(crate) fn create_private(path: &Path) -> Result<(), DirsError> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path).map_err(|source| DirsError::Create {
        path: path.to_path_buf(),
        source,
    })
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
    use serde_json::json;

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
            base.join("home/.local/share/bosco/../withnav"),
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
        let dirs = AssistantDirs::under(&base.join("home/.local/share/bosco")).unwrap();
        dirs.check_apart_from(&withnav).unwrap();
        dirs.create().unwrap();
        dirs.check_apart_from(&withnav).unwrap();
        #[cfg(unix)]
        for path in [
            &dirs.config_dir,
            &dirs.data_dir,
            &dirs.workspace,
            &dirs.personas_dir,
        ] {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "{}", path.display());
        }
    }

    // Given a home of its own, then one in a per-user folder of an earlier name
    // When the folders no persona may touch are listed
    // Then the per-user folders are there under the present name and the old ones, but the one that
    //   holds the personas' own folders
    #[test]
    fn personas_are_kept_out_of_the_folders_of_every_name() {
        let user = |name| directories::ProjectDirs::from("", "", name).unwrap();
        let apart = AssistantDirs::under(&std::env::temp_dir().join("my-home")).unwrap();
        let old_data = user("assistant").data_dir().to_path_buf();
        let inside = AssistantDirs::under(&old_data).unwrap();
        for name in ["bosco", "assistant", "withnav-assistant"] {
            let dirs = user(name);
            for folder in [dirs.config_dir(), dirs.data_dir()] {
                let folder = folder.to_path_buf();
                assert!(apart.protected(&[]).contains(&folder), "{folder:?}");
                assert_eq!(inside.protected(&[]).contains(&folder), folder != old_data);
            }
        }
        assert!(inside.protected(&[]).contains(&old_data.join("data")));
    }

    // Given the folder that holds the service's token, credentials and vault key
    // When the personas' folders are set to it, around it or among them, or a home is put there
    // Then the setting is refused, since a backup copies those folders whole; and no persona of
    //   such a home may touch those files
    #[test]
    fn the_services_secrets_stay_out_of_the_personas_folders() {
        let service = service_dir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let home = AssistantDirs::under(root.path()).unwrap();
        std::fs::create_dir_all(&home.config_dir).unwrap();
        for field in ["personas_dir", "persona_roots"] {
            for path in [
                service.clone(),
                service.parent().unwrap().to_path_buf(),
                service.join("credentials/mine"),
            ] {
                let settings = json!({field: path}).to_string();
                std::fs::write(home.config_dir.join(SETTINGS_FILE), settings).unwrap();
                let refused = home.clone().configured().unwrap_err().to_string();
                assert!(refused.contains(field), "{path:?}: {refused}");
            }
        }
        let protected = AssistantDirs::under(&service).unwrap().protected(&[]);
        for name in ["env", "credentials", "vault.key"] {
            assert!(protected.contains(&service.join(name)), "{name}");
        }
    }

    #[test]
    fn a_home_holds_config_data_and_workspace() {
        let home = std::env::temp_dir().join("assistant-home");
        let dirs = AssistantDirs::under(&home).unwrap();
        assert_eq!(dirs.config_dir, home.join("config"));
        assert_eq!(dirs.data_dir, home.join("data"));
        assert_eq!(dirs.workspace, home.join("data").join("workspace"));
        assert_eq!(dirs.personas_dir, home.join("config").join("personas"));
        assert_eq!(dirs.persona_roots, home.join("personas"));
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
        let apart = AssistantDirs::under(&root.join(".local/share/bosco")).unwrap();
        apart.check_apart_from(&withnav).unwrap();
    }

    // Given a bosco.json moving the definitions and the working folders, one with an
    //   unknown field, one with a relative path, and none
    // When the directories are configured
    // Then the valid file moves both, the invalid ones refuse naming the file, and no file
    //   keeps the defaults
    #[test]
    fn bosco_json_moves_the_persona_folders() {
        let root = tempfile::tempdir().unwrap();
        let dirs = AssistantDirs::under(&root.path().join("home")).unwrap();
        dirs.create().unwrap();
        assert_eq!(dirs.clone().configured().unwrap(), dirs);
        let file = dirs.config_dir.join(SETTINGS_FILE);
        let moved = root.path().join("elsewhere");
        std::fs::write(
            &file,
            json!({"personas_dir": moved.join("defs"), "persona_roots": moved.join("work")})
                .to_string(),
        )
        .unwrap();
        let configured = dirs.clone().configured().unwrap();
        assert_eq!(configured.personas_dir, moved.join("defs"));
        assert_eq!(configured.persona_roots, moved.join("work"));
        assert_eq!(configured.config_dir, dirs.config_dir);
        for bad in [
            json!({"personas_dir": moved, "roots": moved}),
            json!({"persona_roots": "relative/work"}),
            json!({"personas_dir": "/elsewhere/../config/personas"}),
            json!(["not an object"]),
        ] {
            std::fs::write(&file, bad.to_string()).unwrap();
            let error = dirs.clone().configured().unwrap_err().to_string();
            assert!(error.contains(SETTINGS_FILE), "{error}");
        }
    }

    // Given bosco.json with no auto_tasks, each bound set alone, and each bound with a
    //   non-integer or out-of-range value
    // When the directories are configured
    // Then absent keys keep their defaults, each set key is read, and each bad value refuses
    //   naming the file and the key
    #[test]
    fn bosco_json_auto_tasks_bounds_defaults_and_validation() {
        let root = tempfile::tempdir().unwrap();
        let dirs = AssistantDirs::under(&root.path().join("home")).unwrap();
        dirs.create().unwrap();
        assert_eq!(
            dirs.clone().configured().unwrap().auto_tasks,
            AutoTaskSettings::default()
        );
        let file = dirs.config_dir.join(SETTINGS_FILE);
        for (key, apply) in [
            (
                "per_persona",
                (|s: &mut AutoTaskSettings| s.per_persona = 7) as fn(&mut AutoTaskSettings),
            ),
            ("total", |s: &mut AutoTaskSettings| s.total = 7),
            ("per_hour", |s: &mut AutoTaskSettings| s.per_hour = 7),
        ] {
            let mut auto = serde_json::Map::new();
            auto.insert(key.to_owned(), json!(7));
            std::fs::write(&file, json!({"auto_tasks": auto}).to_string()).unwrap();
            let mut expected = AutoTaskSettings::default();
            apply(&mut expected);
            assert_eq!(
                dirs.clone().configured().unwrap().auto_tasks,
                expected,
                "{key}"
            );
        }
        for key in ["per_persona", "total", "per_hour"] {
            for bad in [json!(0), json!(101), json!("2"), json!(1.5), json!(null)] {
                let mut auto = serde_json::Map::new();
                auto.insert(key.to_owned(), bad.clone());
                std::fs::write(&file, json!({"auto_tasks": auto}).to_string()).unwrap();
                let error = dirs.clone().configured().unwrap_err().to_string();
                assert!(
                    error.contains(SETTINGS_FILE) && error.contains(key),
                    "{key} {bad}: {error}"
                );
            }
        }
    }

    // Given a bosco.json naming a time zone
    // When the directories are configured
    // Then a zone a schedule would accept starts, and any other value refuses naming the key
    #[test]
    fn bosco_json_timezone_is_checked_at_start() {
        let root = tempfile::tempdir().unwrap();
        let dirs = AssistantDirs::under(&root.path().join("home")).unwrap();
        dirs.create().unwrap();
        let file = dirs.config_dir.join(SETTINGS_FILE);
        std::fs::write(&file, r#"{"timezone":"Asia/Kolkata"}"#).unwrap();
        dirs.clone().configured().unwrap();
        for bad in ["\"US/Eastern\"", "\"\"", "7"] {
            std::fs::write(&file, format!(r#"{{"timezone":{bad}}}"#)).unwrap();
            let error = dirs.clone().configured().unwrap_err().to_string();
            assert!(
                error.contains(SETTINGS_FILE) && error.contains("timezone"),
                "{bad}: {error}"
            );
        }
    }

    // Given a home and the roots a persona could be given, including through links
    // When each is checked, the Git search bounded to the test's own folder
    // Then a root apart from everything is accepted, and one overlapping the configuration,
    //   the data, the definitions, WithNav, another root, or lying in a Git checkout as written
    //   or as resolved is refused
    #[cfg(unix)]
    #[test]
    fn a_root_must_stand_apart() {
        let (_root, base, withnav) = fake_withnav();
        let dirs = AssistantDirs::under(&base.join("assistant")).unwrap();
        dirs.create().unwrap();
        let other = base.join("roots/budget");
        let checkout = base.join("project");
        std::fs::create_dir_all(checkout.join(".git")).unwrap();
        std::fs::create_dir_all(base.join("notes")).unwrap();
        // Written inside the checkout, resolved outside it.
        std::os::unix::fs::symlink(base.join("notes"), checkout.join("link")).unwrap();
        // Written outside, resolved into the data folder or into the checkout.
        std::os::unix::fs::symlink(&dirs.data_dir, base.join("data-link")).unwrap();
        std::os::unix::fs::symlink(&checkout, base.join("project-link")).unwrap();
        let refusal = |root: PathBuf| {
            dirs.root_refusal_below(&root, &[other.as_path()], &withnav, Some(&base))
                .unwrap()
        };
        assert_eq!(refusal(base.join("roots/coordinator")), None);
        assert_eq!(refusal(dirs.persona_roots.join("ops")), None);
        assert_eq!(refusal(base.join("notes/budget")), None);
        for (root, said) in [
            (dirs.config_dir.join("notes"), "configuration"),
            (dirs.data_dir.clone(), "data"),
            (dirs.personas_dir.join("budget"), "configuration"),
            (base.join("assistant"), "configuration"),
            (withnav[0].join("x"), "WithNav"),
            (other.join("inner"), "another persona's root"),
            (base.join("roots"), "another persona's root"),
            (checkout.join("notes/budget"), ".git entry"),
            (checkout.join("link/budget"), ".git entry"),
            (base.join("data-link/budget"), "data"),
            (base.join("project-link/budget"), ".git entry"),
        ] {
            let why = refusal(root.clone()).unwrap_or_else(|| panic!("{}", root.display()));
            assert!(why.contains(said), "{}: {why}", root.display());
        }
    }
}
