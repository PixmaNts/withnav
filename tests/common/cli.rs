//! `nav run` as a test starts it: the real binary, in an isolated home.

use std::ops::Deref;
use std::path::Path;
use std::process::{Command, Output};

use super::owner::OwnerGuard;

/// Settings that give the `build` agent the mock model.
pub const BUILD: &str = r#"{"agents":{"build":{"model":"mock/mock-model"}}}"#;
/// The same for `plan` too.
pub const BUILD_AND_PLAN: &str =
    r#"{"agents":{"build":{"model":"mock/mock-model"},"plan":{"model":"mock/mock-model"}}}"#;

/// What a run printed and how it ended. Dropping it stops the owner the run may have left, which it
/// finds under the run's root: drop it before the temporary directory.
#[derive(Debug)]
pub struct Ran {
    output: Output,
    _owner: OwnerGuard,
}

impl Deref for Ran {
    type Target = Output;
    fn deref(&self) -> &Output {
        &self.output
    }
}

/// `nav run` on `ws` with the settings `config`, the models file `models` and the arguments
/// `extra`.
pub fn run_withnav(root: &Path, ws: &Path, models: &Path, config: &str, extra: &[&str]) -> Ran {
    std::fs::create_dir_all(root.join("config/withnav")).unwrap();
    std::fs::write(root.join("config/withnav/config.json"), config).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_nav"));
    super::isolate(&mut command, root);
    let output = command
        .args(["run", "--workspace"])
        .arg(ws)
        .arg("--models")
        .arg(models)
        .args(extra)
        .env("WITHNAV_TEST_KEY", "test-key")
        .env("HOME", root.join("home"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .output()
        .expect("run the binary");
    Ran {
        output,
        _owner: OwnerGuard::new(&root.join("data/withnav")),
    }
}
