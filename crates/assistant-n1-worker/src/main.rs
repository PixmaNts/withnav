//! One N1 transform per process: one JSON task on stdin, one JSON reply on stdout. With `call`,
//! one function of an extension, which asks its host for what it needs ([`call`]); with `probe`,
//! what the kernel refuses such a process.
//!
//! The process is deliberately short-lived and stateless. It reads a task, bounds
//! itself with `setrlimit`, arms the allocator's ceiling, runs the program under a
//! Monty policy with no clock and no entropy, writes the reply, exits. Nothing
//! survives to a next task: no state, no cached module, no allocation.
//!
//! stdout carries the reply and nothing else. A reason the worker could not run —
//! a limit the kernel refused, a panic — goes to stderr, and the process exits
//! non-zero, so the parent reports a crashed worker rather than a task failure.

use std::{
    io::{self, Write},
    process::ExitCode,
};

use assistant_n1_worker::{
    ErrorCode, call, deny, engine, limits,
    protocol::{Limits, MAX_REQUEST_BYTES, Reply, Task},
    supervisor::{RequestError, check_limits, read_request},
};

/// Monty's allocator. Installing it is what makes `ResourceLimits::max_memory` more
/// than a stored number, and what turns a refusal from the kernel into the
/// dedicated out-of-memory exit status instead of an abort indistinguishable from a
/// crash.
#[global_allocator]
static ALLOCATOR: monty_alloc::LimitedAllocator = monty_alloc::LimitedAllocator;

/// Exit status for a failure of the worker itself, as opposed to a task failure,
/// which is a JSON reply and exit zero.
const EXIT_INTERNAL: u8 = 70;

fn main() -> ExitCode {
    let mode = std::env::args().nth(1);
    let served = match mode.as_deref() {
        None => serve(),
        Some("call") => serve_call(),
        Some("probe") => {
            deny::everything();
            serde_json::to_string(&deny::probe())
                .map(|held| println!("{held}"))
                .map_err(|error| error.to_string())
        }
        Some(other) => Err(format!("unknown mode {other}")),
    };
    match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!("bosco-n1-worker: {reason}");
            ExitCode::from(EXIT_INTERNAL)
        }
    }
}

/// Runs one call of an extension's function, bounded before a line of it is parsed.
fn serve_call() -> Result<(), String> {
    let mut stdin = io::BufReader::new(io::stdin());
    let call = call::read_call(&mut stdin)?;
    // The process parses, compiles and copies answers beside the program's own two seconds.
    limits::apply(Limits {
        cpu_ms: call.limits.cpu_ms.saturating_mul(4),
        ..call.limits
    })?;
    arm_allocator(call.limits)?;
    deny::everything();
    call::serve(&call, &mut stdin, &mut io::stdout().lock())
}

/// Runs one task. An `Err` means the sandbox never started or the reply could not
/// be produced: an internal failure, never a task outcome.
fn serve() -> Result<(), String> {
    let request = match read_request(&mut io::stdin().lock()) {
        Ok(request) => request,
        Err(RequestError::TooLarge) => {
            return write_reply(&Reply::fail(
                ErrorCode::InvalidTask,
                format!("request is larger than the {MAX_REQUEST_BYTES}-byte limit"),
            ));
        }
        Err(RequestError::Io(error)) => return Err(format!("reading stdin failed: {error}")),
    };
    let task: Task = match serde_json::from_slice(&request) {
        Ok(task) => task,
        Err(error) => {
            // A malformed request is the caller's failure, so it is reported
            // through the protocol, with a code, rather than as a bare exit status.
            return write_reply(&Reply::fail(
                ErrorCode::InvalidTask,
                format!("request is not a task: {error}"),
            ));
        }
    };
    let task_limits = match check_limits(&task) {
        Ok(limits) => limits,
        Err(reply) => return write_reply(&reply),
    };

    // Bounds first, program second. The interpreter's own budget only advances at
    // its checkpoints, so the process has to be bounded before any sandboxed code
    // can run.
    limits::apply(task_limits)?;
    arm_allocator(task_limits)?;
    deny::everything();

    write_reply(&engine::run(&task, task_limits))
}

/// Arms the allocator's hard ceiling above the interpreter's soft limit, leaving
/// room for the exception machinery that reports the breach.
///
/// The baseline the allocator records is sampled here, after the request has been
/// parsed, so the request already in memory counts as the worker's cost rather than
/// as the transform's budget.
fn arm_allocator(task_limits: Limits) -> Result<(), String> {
    let budget = monty_types::memory_limit_with_headroom(
        usize::try_from(task_limits.memory_bytes).ok(),
        false,
    );
    monty_alloc::set_hard_limit(budget)
        .map_err(|reason| format!("the allocator ceiling could not be armed: {reason}"))
}

/// Writes the one reply document to stdout and flushes it.
///
/// A broken pipe is not an internal failure: it is how a worker that outlived its
/// deadline ends once the parent has killed it.
fn write_reply(reply: &Reply) -> Result<(), String> {
    let document = serde_json::to_vec(reply)
        .map_err(|error| format!("the reply is not serializable: {error}"))?;
    let mut stdout = io::stdout().lock();
    match stdout.write_all(&document).and_then(|()| stdout.flush()) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(error) => Err(format!("writing the reply failed: {error}")),
    }
}
