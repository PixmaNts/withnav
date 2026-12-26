//! Wire types for one N1 transform request and its reply.
//!
//! The worker is spawned per task, so the protocol is one JSON document in and one JSON document
//! out. Every field is explicit and unknown fields are refused: a caller that invents a field must
//! hear about it rather than have it silently ignored.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Default computation budget: one second of Monty execution.
pub const DEFAULT_CPU_MS: u64 = 1_000;

/// Default memory ceiling: 64 MiB of address space for the worker process.
pub const DEFAULT_MEMORY_BYTES: u64 = 64 * 1024 * 1024;

/// Default reply ceiling: 1 MiB of serialized reply on stdout.
pub const DEFAULT_OUTPUT_BYTES: u64 = 1024 * 1024;

/// Highest computation budget a caller may ask for. The deployment promise is one
/// second; a larger request is a bug upstream, not a tuning knob, so it is refused
/// rather than quietly granted.
pub const MAX_CPU_MS: u64 = 10_000;

/// Highest address space a caller may ask for.
pub const MAX_MEMORY_BYTES: u64 = 256 * 1024 * 1024;

/// Highest reply ceiling a caller may ask for.
pub const MAX_OUTPUT_BYTES: u64 = 8 * 1024 * 1024;

/// Largest request document the worker accepts on stdin.
///
/// A request is the caller's own data, not sandboxed code, but an unbounded read would let a
/// broken caller exhaust the worker's memory before any limit is in place.
pub const MAX_REQUEST_BYTES: usize = 1024 * 1024;

/// Largest program text accepted, in bytes.
///
/// Parsing and compiling happen before the first Monty checkpoint, so the time budget cannot
/// interrupt them; a small source cap is what keeps that window bounded.
pub const MAX_PROGRAM_BYTES: usize = 64 * 1024;

/// One transform to run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    /// The value bound to `source` in the sandbox.
    pub source: Value,
    /// The program to run. Its final expression is the result.
    pub program: String,
    /// Budgets for this run.
    #[serde(default)]
    pub limits: Limits,
}

/// Budgets for one run, in the units the OS and the interpreter use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    /// Computation budget in milliseconds. Also rounds up to the whole-second `RLIMIT_CPU`.
    pub cpu_ms: u64,
    /// Address-space ceiling in bytes, applied as `RLIMIT_AS` before the program runs.
    pub memory_bytes: u64,
    /// Reply ceiling in bytes, enforced by the supervising parent while it reads stdout.
    pub output_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            cpu_ms: DEFAULT_CPU_MS,
            memory_bytes: DEFAULT_MEMORY_BYTES,
            output_bytes: DEFAULT_OUTPUT_BYTES,
        }
    }
}

impl Limits {
    /// Wall-clock deadline for the parent, which kills the worker when this passes.
    ///
    /// The interpreter's own budget only advances at checkpoints inside the VM, so a run stuck in
    /// compiled code (a pathological regex match) never reaches one. The parent deadline is the
    /// only bound that survives that. The constant covers process start and Monty's parse and
    /// compile step, which the interpreter's budget does not charge.
    #[must_use]
    pub fn wall_deadline(&self) -> std::time::Duration {
        std::time::Duration::from_millis(self.cpu_ms.saturating_add(PARENT_GRACE_MS))
    }

    /// Monty's execution budget.
    #[must_use]
    pub fn cpu_duration(&self) -> std::time::Duration {
        std::time::Duration::from_millis(self.cpu_ms)
    }

    /// The whole seconds `RLIMIT_CPU` can express for this budget, at least one.
    #[must_use]
    pub fn cpu_seconds(&self) -> u64 {
        self.cpu_ms.div_ceil(1_000).max(1)
    }

    /// Rejects a limit of zero (nothing would be allowed) and anything above the
    /// documented ceiling. The worker refuses such a task instead of clamping it, so
    /// a caller never believes it received a bound it did not get.
    ///
    /// # Errors
    /// The name of the offending field and the range it may take.
    pub fn validated(&self) -> Result<Self, String> {
        if self.cpu_ms == 0 || self.cpu_ms > MAX_CPU_MS {
            return Err(format!(
                "cpu_ms must be 1..={MAX_CPU_MS}, got {}",
                self.cpu_ms
            ));
        }
        if self.memory_bytes == 0 || self.memory_bytes > MAX_MEMORY_BYTES {
            return Err(format!(
                "memory_bytes must be 1..={MAX_MEMORY_BYTES}, got {}",
                self.memory_bytes
            ));
        }
        if self.output_bytes == 0 || self.output_bytes > MAX_OUTPUT_BYTES {
            return Err(format!(
                "output_bytes must be 1..={MAX_OUTPUT_BYTES}, got {}",
                self.output_bytes
            ));
        }
        Ok(*self)
    }
}

/// Extra wall time the parent allows over the computation budget: worker start, parse, compile.
pub const PARENT_GRACE_MS: u64 = 3_000;

/// Why a reply is not a result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// The request itself was malformed: bad JSON, unknown field, empty program, zero limit.
    InvalidTask,
    /// Sandboxed code raised, or the parser refused the program.
    SandboxError,
    /// The computation budget was exhausted; the worker was killed or reported it.
    TimeLimit,
    /// The memory ceiling was reached; the worker was killed or raised `MemoryError`.
    MemoryLimit,
    /// The serialized reply exceeded the output ceiling.
    OutputLimit,
    /// The worker process itself failed: it crashed, exited non-zero, or wrote
    /// nothing usable. A worker that cannot establish its own limits exits
    /// non-zero instead of answering, so this is the code a caller sees then.
    WorkerCrashed,
}

impl ErrorCode {
    /// Stable wire spelling, for logs that outlive this crate's enum.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InvalidTask => "invalid_task",
            Self::SandboxError => "sandbox_error",
            Self::TimeLimit => "time_limit",
            Self::MemoryLimit => "memory_limit",
            Self::OutputLimit => "output_limit",
            Self::WorkerCrashed => "worker_crashed",
        }
    }
}

/// The failure half of a reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Failure {
    pub code: ErrorCode,
    pub message: String,
}

/// One reply document.
///
/// Exactly one of `result` and `error` is set; `ok` says which, so a caller can branch before
/// reading either.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub ok: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_result"
    )]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<Failure>,
}

/// Reads `result` so that a present `null` is `Some(Value::Null)` and only an absent key is
/// `None`; a program whose last expression is `None` did succeed.
fn present_result<'de, D>(deserializer: D) -> Result<Option<Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Value::deserialize(deserializer).map(Some)
}

impl Reply {
    /// A successful reply carrying the program's JSON result.
    #[must_use]
    pub fn result(value: Value) -> Self {
        Self {
            ok: true,
            result: Some(value),
            error: None,
        }
    }

    /// A failed reply.
    #[must_use]
    pub fn fail(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            result: None,
            error: Some(Failure {
                code,
                message: message.into(),
            }),
        }
    }

    /// The error code of a failed reply.
    #[must_use]
    pub fn error_code(&self) -> Option<ErrorCode> {
        self.error.as_ref().map(|failure| failure.code)
    }
}
