//! The host's N1 transform worker: the boundary between the engine's `transform` step and the
//! supervised worker binary (`bosco-n1-worker`), one process per run. The engine never links
//! the worker crate, so Monty never runs in the engine's process; and this crate never falls back
//! to an in-process interpreter or to CPython when the binary is absent.

use std::path::{Path, PathBuf};
use std::time::Instant;

use bosco_engine::ports::transform::{
    TransformError, TransformReply, TransformRequest, TransformRunner,
};
use bosco_n1_worker::call::{Call, Work, converse};
use bosco_n1_worker::protocol::MAX_REQUEST_BYTES;
use bosco_n1_worker::{ErrorCode, Limits};

/// The binary name the worker is installed under, next to the `bosco` executable.
const WORKER_BIN: &str = "bosco-n1-worker";

/// The refusal when the executable's own path cannot be read: no worker is looked for in
/// an ancestor folder, the working directory or `PATH`.
const UNLOCATED: &str = "the N1 worker binary cannot be located beside the bosco executable: the executable's own path is unavailable";

/// A worker at a path the host chose.
#[derive(Clone, Debug)]
pub struct HostTransform {
    /// `None` when the executable's own folder cannot be known: nothing is run then.
    worker: Option<PathBuf>,
}

impl HostTransform {
    /// A worker at exactly `path`; resolution is the caller's, and an absent binary is reported by
    /// [`available`](Self::available), never replaced.
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self {
            worker: Some(path.into()),
        }
    }

    /// The worker installed beside the `bosco` executable, and only there. The worker is
    /// the confinement boundary for user programs: no ancestor folder, working directory,
    /// `PATH` entry or environment variable can choose another binary, and an absent sibling
    /// is reported by [`available`](Self::available) without searching anywhere else.
    pub fn next_to_exe() -> Self {
        match std::env::current_exe() {
            Ok(exe) => Self::beside(&exe),
            Err(_) => Self::unlocated(),
        }
    }

    /// The worker beside `exe`, in the executable's own folder.
    fn beside(exe: &Path) -> Self {
        match exe.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            Some(dir) => Self::at(dir.join(WORKER_BIN)),
            None => Self::unlocated(),
        }
    }

    fn unlocated() -> Self {
        Self { worker: None }
    }

    /// The worker's path when it is there, or why it is not.
    pub(crate) fn worker(&self) -> Result<PathBuf, String> {
        self.available()?;
        Ok(self.worker.clone().ok_or(UNLOCATED)?)
    }
}

impl TransformRunner for HostTransform {
    fn available(&self) -> Result<(), String> {
        let path = self.worker.as_ref().ok_or(UNLOCATED)?;
        match std::fs::metadata(path) {
            Ok(metadata) if metadata.is_file() => Ok(()),
            Ok(_) => Err(format!(
                "{} is not a file; install the N1 worker binary as a regular file next to `bosco`",
                path.display()
            )),
            Err(error) => Err(format!(
                "the N1 worker binary is missing from {} ({error}); install it next to `bosco`",
                path.display()
            )),
        }
    }

    fn run(&self, request: TransformRequest) -> TransformReply {
        let Some(worker) = &self.worker else {
            return TransformReply::Failed {
                code: TransformError::Unavailable,
                message: UNLOCATED.into(),
            };
        };
        let call = transform(request);
        let until = Instant::now() + call.limits.wall_deadline();
        // It is given nothing to ask with: a question would end it.
        match converse(worker, &call, until, |_| None) {
            Ok(spoken) => match spoken.result {
                Ok(value) => TransformReply::Result(value),
                Err(failure) => TransformReply::Failed {
                    code: map_error(failure.code),
                    message: failure.message,
                },
            },
            // The binary disappeared since `available` last held: no spawn is possible, and no
            // in-process substitute stands in. Any other spawn error is a broken worker.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => TransformReply::Failed {
                code: TransformError::Unavailable,
                message: error.to_string(),
            },
            Err(error) => TransformReply::Failed {
                code: TransformError::WorkerCrashed,
                message: error.to_string(),
            },
        }
    }
}

/// The built worker located from the test executable's own build folder. Test code uses this
/// instead of [`HostTransform::next_to_exe`], whose production lookup only accepts the sibling
/// beside the `bosco` executable.
#[cfg(test)]
pub(crate) fn test_worker() -> HostTransform {
    let exe = std::env::current_exe().expect("the test executable path");
    let mut dir = exe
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

/// What the worker is sent for a workflow's calculation.
fn transform(request: TransformRequest) -> Call {
    Call {
        program: request.program,
        work: Work::Transform {
            source: request.source,
        },
        limits: Limits {
            cpu_ms: request.cpu_ms,
            memory_bytes: request.memory_bytes,
            output_bytes: request.output_bytes,
        },
    }
}

/// Whether the worker takes a request of this size: its program and its data together.
pub(crate) fn fits(request: &TransformRequest) -> bool {
    serde_json::to_vec(&transform(request.clone()))
        .is_ok_and(|bytes| bytes.len() <= MAX_REQUEST_BYTES)
}

fn map_error(code: ErrorCode) -> TransformError {
    match code {
        ErrorCode::InvalidTask => TransformError::InvalidTask,
        ErrorCode::SandboxError => TransformError::SandboxError,
        ErrorCode::TimeLimit => TransformError::TimeLimit,
        ErrorCode::MemoryLimit => TransformError::MemoryLimit,
        ErrorCode::OutputLimit => TransformError::OutputLimit,
        ErrorCode::WorkerCrashed => TransformError::WorkerCrashed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Given an executable relocated to a temp folder with a worker in an ancestor folder
    // When the worker beside the executable is resolved
    // Then only the sibling path is considered: an ancestor worker is not used and the
    //   missing sibling is named; a sibling worker is used
    #[test]
    fn the_worker_is_only_looked_for_beside_the_executable() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let bin = root.join("relocated/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let exe = bin.join("bosco");
        std::fs::write(&exe, "").unwrap();
        std::fs::write(root.join(WORKER_BIN), "").unwrap();
        let beside = HostTransform::beside(&exe);
        let Err(error) = beside.available() else {
            panic!("an ancestor worker was used");
        };
        let sibling = bin.join(WORKER_BIN);
        assert!(error.contains(&sibling.display().to_string()), "{error}");
        std::fs::write(&sibling, "").unwrap();
        assert!(HostTransform::beside(&exe).available().is_ok());
    }

    // Given an executable whose own path cannot be known
    // When the worker beside it is resolved
    // Then it fails closed: no worker is available and no transform runs
    #[test]
    fn a_worker_without_the_executable_path_fails_closed() {
        let unlocated = HostTransform::unlocated();
        assert!(unlocated.available().is_err());
        let reply = unlocated.run(TransformRequest {
            source: serde_json::json!({}),
            program: "1".into(),
            cpu_ms: 100,
            memory_bytes: 1024 * 1024,
            output_bytes: 1024,
        });
        assert!(matches!(
            reply,
            TransformReply::Failed {
                code: TransformError::Unavailable,
                ..
            }
        ));
    }
}
