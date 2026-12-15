//! The host's N1 transform worker, reached through one boundary rather than by a dependency: the
//! engine sends a sandboxed program and its projected data to a supervised process, and reads back
//! the result or a closed vocabulary of failures. The worker crate itself (`assistant-n1-worker`)
//! lives only in the host, so Monty never runs in the engine's process.
//!
//! The engine calls [`TransformRunner::run`] from a [`tokio::task::spawn_blocking`] task, because
//! the supervisor spawns a child process, blocks on its stdout and kills it on a breach; none of
//! that belongs on an async runtime thread. An absent worker is never replaced by an in-process
//! interpreter: that is the one fallback that would silently run arbitrary text in the engine.

use serde_json::Value;

/// One transform to run: the JSON value bound to `source` in the sandbox, the program whose final
/// expression is the result, and the budgets the worker applies as OS limits.
#[derive(Clone, Debug, PartialEq)]
pub struct TransformRequest {
    pub source: Value,
    pub program: String,
    pub cpu_ms: u64,
    pub memory_bytes: u64,
    pub output_bytes: u64,
}

/// Why a transform did not produce a result. Each maps to a stable failure code the run's path
/// carries under `failure`; none carries a message to the owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransformError {
    /// The request the worker would not accept (malformed program, bad limits).
    InvalidTask,
    /// The sandboxed program raised, or the parser refused it.
    SandboxError,
    /// The computation budget was exhausted.
    TimeLimit,
    /// The memory ceiling was reached.
    MemoryLimit,
    /// The reply exceeded the output ceiling.
    OutputLimit,
    /// The worker process itself failed: it crashed, exited non-zero, or wrote nothing usable.
    WorkerCrashed,
    /// No worker can run now: the binary is absent, or the host gave no runner.
    Unavailable,
}

/// The outcome of one transform: a JSON result, or a failure with a bounded message the engine
/// logs but never exposes on the run's path.
#[derive(Clone, Debug, PartialEq)]
pub enum TransformReply {
    Result(Value),
    Failed {
        code: TransformError,
        message: String,
    },
}

/// A worker the host reaches at a path it chose. `available` is read while a definition is
/// proposed and approved, so it never waits on anything; `run` may block and is called from
/// `spawn_blocking`.
pub trait TransformRunner: Send + Sync {
    /// Whether a transform can run now: the worker binary exists and is executable. The reason
    /// names the path, which is the host's own local configuration, never secret data.
    fn available(&self) -> Result<(), String>;
    /// Run one transform. Blocking: the caller (`spawn_blocking`) owns the thread budget.
    fn run(&self, request: TransformRequest) -> TransformReply;
}

/// The run's stable failure code for `error`.
pub fn failure_code(error: TransformError) -> &'static str {
    match error {
        TransformError::InvalidTask => "transform_invalid_task",
        TransformError::SandboxError => "transform_error",
        TransformError::TimeLimit => "transform_time_limit",
        TransformError::MemoryLimit => "transform_memory_limit",
        TransformError::OutputLimit => "transform_output_limit",
        TransformError::WorkerCrashed => "transform_worker_crashed",
        TransformError::Unavailable => "transform_unavailable",
    }
}
