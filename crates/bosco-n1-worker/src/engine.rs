//! Running one program under Monty with every ambient capability removed.
//!
//! Monty's defaults are a *hosted* sandbox: the clock reads the process clock and
//! an unseeded `random` draws OS entropy. Neither is acceptable here, because a
//! transform must compute the same bytes on a replay as it did live. The policy
//! below requests every one of those capabilities from a host instead, and this
//! worker never installs a host — so each of them raises `NotImplementedError`
//! inside the sandbox. That is a positive proof of absence: the tests call the
//! clock and the entropy source and require the refusal.

use monty::MontyRun;
use monty_types::{
    CompileOptions, DateTimeSource, ExcType, MontyException, OsPolicy, PrintWriter, ProcessTime,
    RandomStart, ResourceLimits, ResourceTracker, SandboxTimeZone, SleepMode,
};

use crate::{
    convert,
    protocol::{ErrorCode, Limits, MAX_PROGRAM_BYTES, Reply, Task},
};

/// Longest error text carried in a reply. A sandbox exception message can quote
/// the program's own data; the reply is bounded so one failure cannot become the
/// output breach it was reporting.
const MAX_MESSAGE_BYTES: usize = 1_024;

/// The OS policy of every N1 run.
///
/// * `datetime: CallHost` — `time.time()`, `datetime.now()` and `date.today()`
///   have no instant to read and raise instead of consulting the process clock.
/// * `sleep: CallHost` — `time.sleep()` cannot park the worker past its deadline.
/// * `process_time: Zero` — `time.process_time()` reports a constant, so it
///   cannot be used to observe elapsed time either.
/// * `random_start: CallHost` — an unseeded generator asks the host for entropy
///   and fails; an explicitly seeded one stays deterministic and usable.
/// * `timezone: utc()` — no host zone leaks into `datetime.now().astimezone()`
///   or `%Z` formatting.
#[must_use]
pub fn sandbox_policy() -> OsPolicy {
    OsPolicy {
        datetime: DateTimeSource::CallHost,
        sleep: SleepMode::CallHost,
        process_time: ProcessTime::Zero,
        random_start: RandomStart::CallHost,
        timezone: SandboxTimeZone::utc(),
    }
}

/// Runs `task.program` with `task.source` bound to the name `source`, and returns
/// the program's final expression as a reply.
///
/// The caller has already applied the OS limits: this function assumes the
/// process it runs in is already bounded by `RLIMIT_CPU`, `RLIMIT_AS` and the
/// allocator's hard limit.
#[must_use]
pub fn run(task: &Task, limits: Limits) -> Reply {
    if task.program.len() > MAX_PROGRAM_BYTES {
        return Reply::fail(
            ErrorCode::InvalidTask,
            format!(
                "program is {} bytes, above the {MAX_PROGRAM_BYTES}-byte limit",
                task.program.len()
            ),
        );
    }
    let source = match convert::json_to_monty(&task.source) {
        Ok(source) => source,
        Err(message) => return Reply::fail(ErrorCode::InvalidTask, message),
    };
    let mut runner = match MontyRun::new(
        task.program.clone(),
        "transform.py",
        vec!["source".to_owned()],
        CompileOptions::default(),
    ) {
        Ok(runner) => runner.with_os_policy(sandbox_policy()),
        Err(error) => return sandbox_failure(&error),
    };

    let resource_limits = ResourceLimits {
        max_feed_duration: Some(limits.cpu_duration()),
        max_turn_duration: Some(limits.cpu_duration()),
        max_memory: usize::try_from(limits.memory_bytes).ok(),
        ..ResourceLimits::default()
    };
    let outcome = runner.run(
        vec![source],
        ResourceTracker::new(resource_limits),
        // Prints are discarded, not forwarded: stdout carries one JSON reply and
        // nothing else. A program that floods print() therefore cannot spend the
        // output budget on it; its result must still fit.
        PrintWriter::Disabled,
    );
    match outcome {
        Ok(value) => match convert::monty_to_json(&value) {
            Ok(result) => Reply::result(result),
            Err(message) => Reply::fail(ErrorCode::SandboxError, truncate(message)),
        },
        Err(error) => sandbox_failure(&error),
    }
}

/// Maps a Monty exception onto the protocol's stable codes.
///
/// `MemoryError` and `TimeoutError` are how Monty reports its own resource
/// breaches, so they keep their own codes even though they arrive as Python
/// exceptions. Everything else — syntax errors, refused capabilities, ordinary
/// exceptions — is a sandbox error.
fn sandbox_failure(error: &MontyException) -> Reply {
    let code = match error.exc_type() {
        ExcType::MemoryError => ErrorCode::MemoryLimit,
        ExcType::TimeoutError => ErrorCode::TimeLimit,
        _ => ErrorCode::SandboxError,
    };
    Reply::fail(code, truncate(error.to_string()))
}

/// Trims a message to [`MAX_MESSAGE_BYTES`] on a character boundary. Tracebacks
/// and exception texts are the worker's own; keeping them short keeps the reply
/// readable and bounded without changing which code the caller branches on.
fn truncate(mut message: String) -> String {
    if message.len() <= MAX_MESSAGE_BYTES {
        return message;
    }
    let mut end = MAX_MESSAGE_BYTES;
    while end > 0 && !message.is_char_boundary(end) {
        end -= 1;
    }
    message.truncate(end);
    message.push('…');
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_program(program: &str) -> Reply {
        let task = Task {
            source: serde_json::json!({"a": 1}),
            program: program.to_owned(),
            limits: Limits::default(),
        };
        run(&task, task.limits)
    }

    #[test]
    fn a_transform_sees_its_source_and_returns_its_final_expression() {
        let reply = run_program("source['b'] = source['a'] + 1\nsource");
        assert_eq!(reply, Reply::result(serde_json::json!({"a": 1, "b": 2})));
    }

    #[test]
    fn the_clock_is_not_available() {
        let reply = run_program("import time\ntime.time()");
        assert_eq!(reply.error_code(), Some(ErrorCode::SandboxError));
        assert!(
            reply
                .error
                .expect("error body")
                .message
                .contains("NotImplementedError")
        );
    }

    #[test]
    fn entropy_is_not_available() {
        let reply = run_program("import random\nrandom.random()");
        assert_eq!(reply.error_code(), Some(ErrorCode::SandboxError));
        assert!(
            reply
                .error
                .expect("error body")
                .message
                .contains("NotImplementedError")
        );
    }

    #[test]
    fn a_seeded_generator_stays_available_and_deterministic() {
        let first = run_program("import random\nrandom.seed(7)\nrandom.randint(0, 1000)");
        let second = run_program("import random\nrandom.seed(7)\nrandom.randint(0, 1000)");
        assert!(first.ok);
        assert_eq!(first, second);
    }

    #[test]
    fn a_syntax_error_is_a_sandbox_error() {
        let reply = run_program("def broken(:\n  1");
        assert_eq!(reply.error_code(), Some(ErrorCode::SandboxError));
    }

    #[test]
    fn an_oversized_program_is_refused_before_parsing() {
        let reply = run_program(&"1\n".repeat(MAX_PROGRAM_BYTES));
        assert_eq!(reply.error_code(), Some(ErrorCode::InvalidTask));
    }

    #[test]
    fn messages_stay_within_the_reply_budget() {
        let long = "é".repeat(MAX_MESSAGE_BYTES);
        let trimmed = truncate(long);
        assert!(trimmed.len() <= MAX_MESSAGE_BYTES + '…'.len_utf8());
        assert!(trimmed.ends_with('…'));
    }
}
