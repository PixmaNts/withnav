//! The host's N1 transform worker: the boundary between the engine's `transform` step and the
//! supervised worker binary (`assistant-n1-worker`), one process per run. The engine never links
//! the worker crate, so Monty never runs in the engine's process; and this crate never falls back
//! to an in-process interpreter or to CPython when the binary is absent.

use std::path::{Path, PathBuf};

use assistant_engine::ports::transform::{
    TransformError, TransformReply, TransformRequest, TransformRunner,
};
use assistant_n1_worker::{ErrorCode, Limits, Reply, Task, supervisor::Supervisor};

/// The binary name the worker is installed under, next to the `assistant` executable.
const WORKER_BIN: &str = "assistant-n1-worker";

/// A worker at a path the host chose.
#[derive(Clone, Debug)]
pub struct HostTransform {
    supervisor: Supervisor,
}

impl HostTransform {
    /// A worker at exactly `path`; resolution is the caller's, and an absent binary is reported by
    /// [`available`](Self::available), never replaced.
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self {
            supervisor: Supervisor::new(path),
        }
    }

    /// The worker installed next to the `assistant` executable. In a release install both sit in
    /// the same directory, so the executable's own directory is probed first. Test binaries live
    /// at varying depths under a target directory (`target/debug/deps/<test>-<hash>` or
    /// `target/debug/build/<crate>/<hash>/out/`), so every ancestor is probed for the binary and
    /// for a repository's `.scratch/target/debug` or `target/debug` build folder; the closest
    /// worker found wins. None means [`available`](Self::available) reports the executable's own
    /// directory, which is where the binary is expected to be installed.
    pub fn next_to_exe() -> Self {
        let exe = std::env::current_exe().ok();
        let cwd = std::env::current_dir().ok();
        let mut probes: Vec<PathBuf> = Vec::new();
        for anchor in exe
            .as_deref()
            .and_then(Path::parent)
            .into_iter()
            .chain(cwd.as_deref().into_iter().flat_map(Path::ancestors))
        {
            for dir in anchor.ancestors() {
                probes.push(dir.join(WORKER_BIN));
                probes.push(dir.join(".scratch/target/debug").join(WORKER_BIN));
                probes.push(dir.join("target/debug").join(WORKER_BIN));
            }
        }
        if let Some(found) = probes.iter().find(|candidate| candidate.is_file()) {
            return Self::at(found);
        }
        Self::at(
            exe.as_deref()
                .and_then(Path::parent)
                .map(|dir| dir.join(WORKER_BIN))
                .unwrap_or_else(|| PathBuf::from(WORKER_BIN)),
        )
    }
}

impl TransformRunner for HostTransform {
    fn available(&self) -> Result<(), String> {
        let path = self.supervisor.worker();
        match std::fs::metadata(path) {
            Ok(metadata) if metadata.is_file() => Ok(()),
            Ok(_) => Err(format!(
                "{} is not a file; install the N1 worker binary as a regular file next to `assistant`",
                path.display()
            )),
            Err(error) => Err(format!(
                "the N1 worker binary is missing from {} ({error}); install it next to `assistant`",
                path.display()
            )),
        }
    }

    fn run(&self, request: TransformRequest) -> TransformReply {
        let task = Task {
            source: request.source,
            program: request.program,
            limits: Limits {
                cpu_ms: request.cpu_ms,
                memory_bytes: request.memory_bytes,
                output_bytes: request.output_bytes,
            },
        };
        match self.supervisor.run(&task) {
            Ok(reply) => map_reply(reply),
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

fn map_reply(reply: Reply) -> TransformReply {
    match (reply.ok, reply.result, reply.error) {
        (true, Some(result), None) => TransformReply::Result(result),
        (false, None, Some(failure)) => TransformReply::Failed {
            code: map_error(failure.code),
            message: failure.message,
        },
        // The supervisor already refuses inconsistent replies; this guard is for a host that
        // bypassed it.
        _ => TransformReply::Failed {
            code: TransformError::WorkerCrashed,
            message: "the worker sent an inconsistent reply".into(),
        },
    }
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
