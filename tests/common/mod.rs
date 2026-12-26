//! Test support shared by the integration tests. Each `tests/*.rs` file is
//! its own crate and pulls this in with `mod common;`, so a helper one file
//! does not use is dead code there: hence the crate-level allow.

#![allow(dead_code)]

mod python;
#[allow(unused_imports)]
pub use python::python;

pub mod cli;

pub mod deadline;

pub mod goal;

pub mod long;

pub mod lsp;

pub mod mcp;

pub mod uri;

pub mod owner;

pub mod navigator;
pub mod secrets;
pub mod server;
pub mod sse;
pub mod talk;
pub mod watchdog;

/// Explicit roots keep subprocesses away from real Known Folders on Windows.
pub fn isolate(command: &mut std::process::Command, root: &std::path::Path) {
    let config = root.join("config/withnav");
    let data = root.join("data/withnav");
    // Without a private runtime directory `nav lsp` publishes no discovery file and `nav tui`
    // joins no editor's server: a test never touches the developer's own runtime directory.
    command
        .env_remove("WITHNAV_CONFIG_DIR")
        .env_remove("WITHNAV_DATA_DIR")
        .env_remove("XDG_RUNTIME_DIR");
    // A background owner this command starts inherits the test runner's pid, so the next
    // test run can stop it if this one is killed before its guard runs.
    command.env(owner::RUNNER_PID_ENV, std::process::id().to_string());
    owner::sweep_orphans();
    command
        .env("WITHNAV_CONFIG_DIR", &config)
        .env("WITHNAV_DATA_DIR", &data);
    #[cfg(windows)]
    {
        assert!(config.starts_with(root));
        assert!(data.starts_with(root));
    }
}

/// An isolated canonical root with empty workspace and home directories.
pub struct TestEnv {
    _tmp: tempfile::TempDir,
    pub root: std::path::PathBuf,
    pub ws: std::path::PathBuf,
    pub home: std::path::PathBuf,
}

impl Default for TestEnv {
    fn default() -> Self {
        Self::new()
    }
}

impl TestEnv {
    pub fn new() -> Self {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(tmp.path()).expect("canonical root");
        let ws = root.join("ws");
        let home = root.join("home");
        std::fs::create_dir_all(&ws).expect("workspace dir");
        std::fs::create_dir_all(&home).expect("home dir");
        Self {
            _tmp: tmp,
            root,
            ws,
            home,
        }
    }
}

/// Writes a file a running fixture reads, whole or not at all: `fs::write` empties it first, and a
/// fixture that reads it at that moment stops.
pub fn replace_file(path: &std::path::Path, text: &str) {
    let next = path.with_extension("next");
    std::fs::write(&next, text).unwrap();
    std::fs::rename(&next, path).unwrap();
}
