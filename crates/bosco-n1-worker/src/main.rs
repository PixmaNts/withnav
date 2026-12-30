//! One program per process: with `transform` for a workflow's calculation or `call` for a function
//! of an app, it reads its request on stdin and answers on stdout ([`call`]); with `probe`, it says what the kernel refuses such a process.
//!
//! The process is deliberately short-lived and stateless: no state, no cached module and no
//! allocation survives to a next program.
//!
//! stdout carries the protocol and nothing else. A reason the worker could not run (a limit the
//! kernel refused, a panic) goes to stderr, and the process exits non-zero, so the parent reports
//! a crashed worker rather than a failure of the program.

use std::io;
use std::process::ExitCode;

use bosco_n1_worker::call::{self, Call, Work};
use bosco_n1_worker::{Limits, deny, limits};

/// Monty's allocator. Installing it is what makes `ResourceLimits::max_memory` more
/// than a stored number, and what turns a refusal from the kernel into the
/// dedicated out-of-memory exit status instead of an abort indistinguishable from a
/// crash.
#[global_allocator]
static ALLOCATOR: monty_alloc::LimitedAllocator = monty_alloc::LimitedAllocator;

/// Exit status for a failure of the worker itself, as opposed to a failure of the program,
/// which is an answer and exit zero.
const EXIT_INTERNAL: u8 = 70;

fn main() -> ExitCode {
    let mode = std::env::args().nth(1);
    let served = match mode.as_deref() {
        Some(mode @ ("call" | "transform")) => call::serve(
            mode == "transform",
            &mut io::BufReader::new(io::stdin()),
            &mut io::stdout().lock(),
            confine,
        ),
        Some("probe") => {
            deny::everything();
            serde_json::to_string(&deny::probe())
                .map(|held| println!("{held}"))
                .map_err(|error| error.to_string())
        }
        other => Err(format!("unknown mode {other:?}")),
    };
    match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!("bosco-n1-worker: {reason}");
            ExitCode::from(EXIT_INTERNAL)
        }
    }
}

/// Bounds the process before a line of the program is parsed: the interpreter's own budget only
/// advances at its checkpoints. An `Err` means nothing ran.
fn confine(call: &Call) -> Result<(), String> {
    let room = match call.work {
        Work::Transform { .. } => 1,
        // The process also copies answers beside the program's own two seconds.
        Work::Function { .. } => 4,
    };
    limits::apply(Limits {
        cpu_ms: call.limits.cpu_ms.saturating_mul(room),
        ..call.limits
    })?;
    arm_allocator(call.limits)?;
    deny::everything();
    Ok(())
}

/// Arms the allocator's hard ceiling above the interpreter's soft limit, leaving
/// room for the exception machinery that reports the breach.
///
/// The baseline the allocator records is sampled here, after the request has been
/// parsed, so the request already in memory counts as the worker's cost rather than
/// as the program's budget.
fn arm_allocator(limits: Limits) -> Result<(), String> {
    let budget =
        monty_types::memory_limit_with_headroom(usize::try_from(limits.memory_bytes).ok(), false);
    monty_alloc::set_hard_limit(budget)
        .map_err(|reason| format!("the allocator ceiling could not be armed: {reason}"))
}
