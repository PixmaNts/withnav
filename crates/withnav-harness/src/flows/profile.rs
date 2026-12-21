//! What a host product supplies to the flow store and runtime: the catalogue its flows are
//! validated against, the built-in flows it ships, the inputs read from a workspace file, and
//! whether a legacy pipeline is converted at startup.
//!
//! The store and the runtime read everything host-specific from the profile they were built with,
//! so a second product can run its own catalogue without inheriting WithNav's editor triggers,
//! built-ins or intent file. [`FlowProfile::withnav`] keeps every WithNav choice and is what
//! [`super::store::FlowStore::new`] and [`super::host::Host::new`] use. The compiled-in protected
//! check is not part of the profile: it always comes from the binary's own permission flow.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use instinct_flow::{Catalogue, Definition, InputValue};
use serde_json::json;

/// The built-in flows of a host, with their templates, parsed fresh on each call.
pub type Builtins = fn() -> Vec<(Definition, BTreeMap<String, String>)>;

/// An input whose value is the trimmed text of one regular file under the workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceFileInput {
    /// The catalogue input it fills, e.g. `intent.record`.
    pub name: String,
    /// The file, relative to the workspace root.
    pub path: PathBuf,
}

impl WorkspaceFileInput {
    pub fn new(name: impl Into<String>, path: impl Into<PathBuf>) -> Self {
        Self {
            name: name.into(),
            path: path.into(),
        }
    }

    /// Blocking file I/O. `None` when the file is absent, not a regular file (a link is
    /// refused), larger than an input may be, or unreadable. A file the permission floor
    /// treats as sensitive is returned marked redacted, so captures never keep its text.
    pub fn read(&self, workspace: &Path) -> Option<InputValue> {
        // `join` replaces the workspace with an absolute path and keeps `..`: a profile naming
        // either would read a file outside the workspace into a flow input.
        if !self
            .path
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            return None;
        }
        let path = workspace.join(&self.path);
        let metadata = std::fs::symlink_metadata(&path).ok()?;
        if !metadata.is_file() || metadata.len() > instinct_flow::catalogue::MAX_INPUT_BYTES as u64
        {
            return None;
        }
        let sensitive = crate::permission::floor::sensitive_read(&path)
            || std::fs::canonicalize(&path)
                .is_ok_and(|p| crate::permission::floor::sensitive_read(&p));
        let text = std::fs::read_to_string(&path).ok()?;
        Some(InputValue {
            value: Some(json!(text.trim())),
            cut: false,
            redacted: sensitive,
        })
    }
}

/// A host's flow configuration. Cheap to share behind an `Arc`.
#[derive(Debug)]
pub struct FlowProfile {
    pub catalogue: Catalogue,
    pub builtins: Builtins,
    /// Inputs read from workspace files when a flow selects them.
    pub files: Arc<[WorkspaceFileInput]>,
    /// Convert a legacy `pipeline.toml` (workspace and `<config>/navigator`) to flows once.
    pub legacy_pipeline: bool,
}

static WITHNAV: LazyLock<Arc<FlowProfile>> = LazyLock::new(|| {
    Arc::new(FlowProfile {
        catalogue: super::catalogue::catalogue(),
        builtins: super::builtin::all_definitions,
        // The navigator's working memory: the raw text its intent reader parses.
        files: Arc::from([WorkspaceFileInput::new(
            "intent.record",
            ".withnav/intent.md",
        )]),
        legacy_pipeline: true,
    })
});

impl FlowProfile {
    /// WithNav's profile, shared: its catalogue, editor and permission built-ins, the intent
    /// record and the legacy pipeline conversion.
    pub fn withnav() -> Arc<Self> {
        Arc::clone(&WITHNAV)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn withnav_keeps_its_catalogue_builtins_and_intent() {
        let profile = FlowProfile::withnav();
        assert_eq!(profile.catalogue, super::super::catalogue::catalogue());
        let names = |defs: Vec<(Definition, BTreeMap<String, String>)>| {
            defs.into_iter()
                .map(|(d, _)| d.flow.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names((profile.builtins)()),
            names(super::super::builtin::all_definitions())
        );
        assert_eq!(
            &*profile.files,
            [WorkspaceFileInput::new(
                "intent.record",
                ".withnav/intent.md"
            )]
        );
        assert!(profile.legacy_pipeline);
    }

    #[test]
    fn a_workspace_file_input_never_leaves_the_workspace() {
        let root = tempfile::tempdir().unwrap();
        let workspace = root.path().join("ws");
        std::fs::create_dir(&workspace).unwrap();
        std::fs::write(root.path().join("outside.md"), "secret").unwrap();
        let absolute = root.path().join("outside.md");
        for path in [
            absolute.as_path(),
            Path::new("../outside.md"),
            Path::new(""),
        ] {
            assert!(
                WorkspaceFileInput::new("notes.text", path)
                    .read(&workspace)
                    .is_none(),
                "{}",
                path.display()
            );
        }
    }

    #[test]
    fn a_workspace_file_input_refuses_links_and_trims() {
        let dir = tempfile::tempdir().unwrap();
        let input = WorkspaceFileInput::new("notes.text", "notes.md");
        assert!(input.read(dir.path()).is_none());
        std::fs::write(dir.path().join("notes.md"), "\n  hello \n").unwrap();
        let value = input.read(dir.path()).unwrap();
        assert_eq!(value.value, Some(json!("hello")));
        assert!(!value.redacted);
        #[cfg(unix)]
        {
            std::fs::rename(dir.path().join("notes.md"), dir.path().join("real.md")).unwrap();
            std::os::unix::fs::symlink(dir.path().join("real.md"), dir.path().join("notes.md"))
                .unwrap();
            assert!(input.read(dir.path()).is_none());
        }
    }
}
