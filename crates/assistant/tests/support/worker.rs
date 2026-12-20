//! Test-only N1 worker lookup: the built worker is found from the test executable's own build
//! folder and reached through [`HostTransform::at`]. Production
//! [`HostTransform::next_to_exe`](assistant::n1::HostTransform::next_to_exe) accepts only the
//! sibling beside the `assistant` executable.

use std::path::PathBuf;

use assistant::n1::HostTransform;

const WORKER_BIN: &str = "assistant-n1-worker";

/// The built `assistant-n1-worker` above the running test executable.
pub fn test_worker() -> HostTransform {
    let exe = std::env::current_exe().expect("the test executable path");
    let mut dir: PathBuf = exe
        .parent()
        .expect("the test executable has a folder")
        .to_path_buf();
    loop {
        let candidate = dir.join(WORKER_BIN);
        if candidate.is_file() {
            return HostTransform::at(candidate);
        }
        if !dir.pop() {
            panic!(
                "the built {WORKER_BIN} was not found above {}",
                exe.display()
            );
        }
    }
}
