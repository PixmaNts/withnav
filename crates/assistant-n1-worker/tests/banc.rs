//! The N1 worker's proof bench: one test per promise the crate makes.
//!
//! Everything here runs the real worker binary in its own process, exactly as the
//! engine will. Nothing is simulated: a limit that the kernel has to enforce is
//! enforced by the kernel, and an isolation claim is only a claim once a program
//! has tried to break it and been refused.

use std::{
    path::Path,
    time::{Duration, Instant},
};

use assistant_n1_worker::{
    ErrorCode, Limits, Reply, Task,
    protocol::DEFAULT_OUTPUT_BYTES,
    supervisor::{Supervisor, interpret, process_is_alive, run_command},
};
use serde_json::{Value, json};

fn worker() -> Supervisor {
    Supervisor::new(env!("CARGO_BIN_EXE_bosco-n1-worker"))
}

fn task(source: Value, program: &str) -> Task {
    Task {
        source,
        program: program.to_owned(),
        limits: Limits::default(),
    }
}

fn run(source: Value, program: &str) -> Reply {
    worker()
        .run(&task(source, program))
        .expect("the worker binary must spawn")
}

fn error_message(reply: &Reply) -> String {
    reply
        .error
        .as_ref()
        .map(|failure| failure.message.clone())
        .unwrap_or_default()
}

// --- transformations -------------------------------------------------------

#[test]
fn walks_a_list_and_maps_each_item() {
    let reply = run(
        json!({"items": [1, 2, 3]}),
        "doubled = []\nfor item in source['items']:\n    doubled.append(item * 2)\ndoubled",
    );
    assert_eq!(reply, Reply::result(json!([2, 4, 6])));
}

#[test]
fn a_program_ending_in_none_succeeds_with_a_null_result() {
    let reply = run(json!(null), "None");
    assert!(reply.ok, "{reply:?}");
    assert_eq!(reply.result, Some(Value::Null));
    assert_eq!(reply, Reply::result(Value::Null));
}

#[test]
fn extracts_fields_from_a_nested_record() {
    let program = "\
invoice = source['invoice']
{'number': invoice['number'], 'total': invoice['total'] * 100, 'currency': invoice['currency']}";
    let reply = run(
        json!({"invoice": {"number": "F-2026-1", "total": 12.5, "currency": "EUR"}}),
        program,
    );
    assert_eq!(
        reply,
        Reply::result(json!({"number": "F-2026-1", "total": 1250.0, "currency": "EUR"}))
    );
}

#[test]
fn builds_an_object_from_a_list_of_rows() {
    let program = "\
totals = {}
for row in source['rows']:
    label = row['category']
    if label in totals:
        totals[label] = totals[label] + row['amount']
    else:
        totals[label] = row['amount']
totals";
    let reply = run(
        json!({"rows": [
            {"category": "a", "amount": 3},
            {"category": "b", "amount": 4},
            {"category": "a", "amount": 5},
        ]}),
        program,
    );
    assert_eq!(reply, Reply::result(json!({"a": 8, "b": 4})));
}

#[test]
fn a_handled_error_returns_a_value_and_an_uncaught_one_returns_a_coded_failure() {
    let handled = run(
        json!({"text": "not a number"}),
        "try:\n    total = int(source['text'])\nexcept ValueError:\n    total = 0\ntotal",
    );
    assert_eq!(handled, Reply::result(json!(0)));

    let uncaught = run(json!({"text": "not a number"}), "int(source['text'])");
    assert_eq!(uncaught.error_code(), Some(ErrorCode::SandboxError));
    assert!(
        error_message(&uncaught).contains("ValueError"),
        "{}",
        error_message(&uncaught)
    );
}

#[test]
fn a_syntax_error_is_refused_before_anything_runs() {
    let reply = run(json!(null), "def broken(:\n  1");
    assert_eq!(reply.error_code(), Some(ErrorCode::SandboxError));
}

// --- capabilities the sandbox does not have --------------------------------

#[test]
fn the_clock_cannot_be_read() {
    for program in [
        "import time\ntime.time()",
        "import time\ntime.monotonic()",
        "from datetime import datetime\ndatetime.now()",
        "from datetime import date\ndate.today()",
    ] {
        let reply = run(json!(null), program);
        assert_eq!(
            reply.error_code(),
            Some(ErrorCode::SandboxError),
            "{program}"
        );
        assert!(
            error_message(&reply).contains("NotImplementedError"),
            "{program} answered {}",
            error_message(&reply)
        );
    }
}

#[test]
fn process_time_reports_a_constant_and_cannot_witness_elapsed_time() {
    // `ProcessTime::Zero` is a deliberate choice: a program may call the function,
    // but it learns nothing about how long it has been running.
    let program =
        "total = 0\nfor i in range(1000):\n    total = total + i\nimport time\ntime.process_time()";
    let first = run(json!(null), program);
    let second = run(json!(null), program);
    assert_eq!(
        first,
        Reply::result(json!(0.0)),
        "{}",
        error_message(&first)
    );
    assert_eq!(first, second);
}

#[test]
fn an_unseeded_random_has_no_entropy() {
    for program in ["import random\nrandom.random()", "import os\nos.urandom(8)"] {
        let reply = run(json!(null), program);
        assert_eq!(
            reply.error_code(),
            Some(ErrorCode::SandboxError),
            "{program}"
        );
        assert!(
            error_message(&reply).contains("NotImplementedError"),
            "{program}"
        );
    }
}

#[test]
fn an_explicitly_seeded_generator_still_works_and_is_stable() {
    let program = "import random\nrandom.seed(11)\n[random.randint(0, 100) for _ in range(3)]";
    let first = run(json!(null), program);
    let second = run(json!(null), program);
    assert!(first.ok, "{}", error_message(&first));
    assert_eq!(first, second);
}

#[test]
fn a_file_cannot_be_read() {
    let reply = run(json!(null), "open('/etc/passwd').read()");
    assert_eq!(reply.error_code(), Some(ErrorCode::SandboxError));
    assert!(
        error_message(&reply).contains("NotImplementedError"),
        "{}",
        error_message(&reply)
    );
}

#[test]
fn a_socket_or_a_process_cannot_be_opened() {
    for program in [
        "import socket\nsocket.socket()",
        "import subprocess\nsubprocess.run(['/bin/true'])",
        "import os\nos.system('true')",
    ] {
        let reply = run(json!(null), program);
        assert_eq!(
            reply.error_code(),
            Some(ErrorCode::SandboxError),
            "{program}"
        );
        // Each attempt is refused for a reason of its own: a missing module for
        // `socket`/`subprocess`, a missing attribute or an unimplemented host call
        // for the rest. What matters is that none of them reaches the host.
        assert_eq!(
            reply.error_code(),
            Some(ErrorCode::SandboxError),
            "{program}"
        );
        assert!(
            error_message(&reply).contains("ModuleNotFoundError")
                || error_message(&reply).contains("NotImplementedError")
                || error_message(&reply).contains("AttributeError"),
            "{program} answered {}",
            error_message(&reply)
        );
    }
}

#[test]
fn the_environment_cannot_be_read() {
    let reply = run(json!(null), "import os\nos.environ");
    assert_eq!(reply.error_code(), Some(ErrorCode::SandboxError));
    assert!(
        error_message(&reply).contains("NotImplementedError"),
        "{}",
        error_message(&reply)
    );
}

#[test]
fn prints_do_not_reach_stdout() {
    let (reply, outcome) = worker()
        .run_observed(&task(json!(null), "print('noise-on-stdout')\n1"))
        .expect("the worker must spawn");
    assert_eq!(reply, Reply::result(json!(1)));
    let stdout = String::from_utf8_lossy(&outcome.stdout);
    assert!(
        !stdout.contains("noise-on-stdout"),
        "stdout carried a print: {stdout}"
    );
}

// --- limits ----------------------------------------------------------------

#[test]
fn an_infinite_loop_is_killed_with_a_time_limit() {
    let started = Instant::now();
    let (reply, outcome) = worker()
        .run_observed(&task(json!(null), "while True:\n    pass"))
        .expect("the worker must spawn");
    let elapsed = started.elapsed();
    assert_eq!(
        reply.error_code(),
        Some(ErrorCode::TimeLimit),
        "{}",
        error_message(&reply)
    );
    assert!(elapsed < Duration::from_secs(10), "took {elapsed:?}");
    assert!(
        !process_is_alive(outcome.pid),
        "the parent left the child unreaped"
    );
    eprintln!(
        "infinite loop: {elapsed:?} wall, worker saw {:?}",
        outcome.elapsed
    );
}

#[test]
fn an_excessive_allocation_is_stopped_by_the_memory_ceiling() {
    let reply = run(json!(null), "x = [0] * 100000000\nlen(x)");
    assert_eq!(
        reply.error_code(),
        Some(ErrorCode::MemoryLimit),
        "{}",
        error_message(&reply)
    );
}

#[test]
fn an_oversized_reply_is_refused_while_being_read() {
    let started = Instant::now();
    let (reply, outcome) = worker()
        .run_observed(&task(json!(null), "'x' * 2000000"))
        .expect("the worker must spawn");
    assert_eq!(
        reply.error_code(),
        Some(ErrorCode::OutputLimit),
        "{}",
        error_message(&reply)
    );
    assert!(
        outcome.output_overflow,
        "the reporter must be the read ceiling"
    );
    assert!(
        outcome.stdout.len() <= usize::try_from(DEFAULT_OUTPUT_BYTES).expect("fits"),
        "the parent kept {} bytes",
        outcome.stdout.len()
    );
    eprintln!(
        "oversized reply: {:?} wall, {} bytes offered",
        started.elapsed(),
        outcome.stdout_bytes
    );
}

#[test]
fn a_reply_under_a_smaller_ceiling_is_refused_too() {
    let mut limited = task(json!(null), "{'padding': 'x' * 500}");
    limited.limits.output_bytes = 100;
    let reply = worker().run(&limited).expect("the worker must spawn");
    assert_eq!(
        reply.error_code(),
        Some(ErrorCode::OutputLimit),
        "{}",
        error_message(&reply)
    );
}

#[test]
fn the_worker_survives_a_cpu_limit_that_the_kernel_has_to_apply() {
    // One second of CPU with a Monty budget of the same length: whichever fires,
    // the run must end in a time limit rather than in an unbounded process.
    let mut limited = task(json!(null), "while True:\n    pass");
    limited.limits.cpu_ms = 1_000;
    let (reply, outcome) = worker()
        .run_observed(&limited)
        .expect("the worker must spawn");
    assert_eq!(
        reply.error_code(),
        Some(ErrorCode::TimeLimit),
        "{}",
        error_message(&reply)
    );
    assert!(outcome.elapsed < Duration::from_secs(10));
    assert!(!process_is_alive(outcome.pid));
}

// --- the parent survives everything ---------------------------------------

#[test]
fn the_parent_kills_a_child_that_never_answers_and_reaps_it() {
    let started = Instant::now();
    let outcome = run_command(
        Path::new("/bin/sh"),
        &["-c", "exec sleep 30"],
        b"",
        Duration::from_millis(300),
        DEFAULT_OUTPUT_BYTES as usize,
    )
    .expect("sh must spawn");
    assert!(outcome.timed_out, "the deadline must be what ended it");
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "took {:?}",
        started.elapsed()
    );
    assert!(!process_is_alive(outcome.pid), "the child was not reaped");
    assert_eq!(interpret(&outcome).error_code(), Some(ErrorCode::TimeLimit));
}

#[test]
fn the_parent_refuses_a_child_that_writes_too_much_and_keeps_reading() {
    let outcome = run_command(
        Path::new("/bin/sh"),
        &["-c", "head -c 4000000 /dev/zero"],
        b"",
        Duration::from_secs(10),
        10_000,
    )
    .expect("sh must spawn");
    assert!(
        outcome.output_overflow,
        "4 MB against a 10 kB ceiling must overflow"
    );
    assert!(
        outcome.stdout.len() <= 10_000,
        "the parent kept {} bytes",
        outcome.stdout.len()
    );
    assert_eq!(
        interpret(&outcome).error_code(),
        Some(ErrorCode::OutputLimit)
    );
}

#[test]
fn the_parent_reports_a_child_that_exits_without_a_reply() {
    let outcome = run_command(
        Path::new("/bin/sh"),
        &["-c", "echo broken >&2; exit 7"],
        b"",
        Duration::from_secs(10),
        DEFAULT_OUTPUT_BYTES as usize,
    )
    .expect("sh must spawn");
    let reply = interpret(&outcome);
    assert_eq!(reply.error_code(), Some(ErrorCode::WorkerCrashed));
    assert!(
        error_message(&reply).contains("broken"),
        "{}",
        error_message(&reply)
    );
}

#[test]
fn a_run_that_breached_a_limit_does_not_poison_the_next_one() {
    let supervisor = worker();
    let killed = supervisor.run(&task(json!(null), "while True:\n    pass"));
    assert_eq!(
        killed.expect("spawns").error_code(),
        Some(ErrorCode::TimeLimit)
    );
    let healthy = supervisor.run(&task(json!({"a": 2}), "source['a'] + 1"));
    assert_eq!(healthy.expect("spawns"), Reply::result(json!(3)));
}

#[test]
fn the_parent_leaves_no_zombie_child_behind() {
    let supervisor = worker();
    for program in [
        "while True:\n    pass",
        "'x' * 2000000",
        "x = [0] * 100000000",
    ] {
        let _ = supervisor.run(&task(json!(null), program));
    }
    let me = std::process::id().to_string();
    let mut zombies = Vec::new();
    for entry in std::fs::read_dir("/proc").expect("/proc is readable") {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        let Some(close) = stat.rfind(')') else {
            continue;
        };
        let mut fields = stat[close + 1..].split_whitespace();
        if fields.next() == Some("Z") && fields.next() == Some(me.as_str()) {
            zombies.push(name.to_owned());
        }
    }
    assert!(zombies.is_empty(), "children left unreaped: {zombies:?}");
}

#[test]
fn an_unreadable_request_is_a_coded_failure_not_a_crash() {
    let supervisor = worker();
    let limits = Limits::default();
    for request in [
        &b"not json"[..],
        &b"{}"[..],
        &br#"{"program": "1", "source": null, "unknown": 1}"#[..],
    ] {
        let outcome = supervisor
            .run_request(request, limits)
            .expect("the worker must spawn");
        assert_eq!(
            interpret(&outcome).error_code(),
            Some(ErrorCode::InvalidTask),
            "request {request:?}"
        );
        assert!(
            outcome.exit.is_some_and(|status| status.success()),
            "a bad task must exit zero"
        );
    }
}

// --- determinism -----------------------------------------------------------

#[test]
fn the_same_task_produces_the_same_bytes_twice() {
    let request = serde_json::to_vec(&task(
        json!({"rows": [{"k": "b", "v": 2}, {"k": "a", "v": 1}], "label": "x"}),
        "out = {'label': source['label']}\nfor row in source['rows']:\n    out[row['k']] = row['v'] * 3\nout",
    ))
    .expect("serializable");
    let supervisor = worker();
    let limits = Limits::default();
    let first = supervisor
        .run_request(&request, limits)
        .expect("the worker must spawn");
    let second = supervisor
        .run_request(&request, limits)
        .expect("the worker must spawn");
    assert_eq!(
        first.stdout, second.stdout,
        "two runs of one task must agree byte for byte"
    );
    assert_eq!(
        interpret(&first),
        Reply::result(json!({"label": "x", "b": 6, "a": 3}))
    );
}

// --- the promised subset ---------------------------------------------------

#[test]
fn the_promised_module_set_is_the_interpreters_own() {
    // The README lists exactly these modules. Monty owns the list; this test fails
    // when an upgrade changes it, so the README cannot silently over-promise.
    let promised = [
        "annotationlib",
        "asyncio",
        "base64",
        "binascii",
        "bisect",
        "collections",
        "copy",
        "csv",
        "dataclasses",
        "datetime",
        "decimal",
        "fnmatch",
        "functools",
        "hashlib",
        "itertools",
        "json",
        "math",
        "os",
        "os.path",
        "pathlib",
        "posixpath",
        "random",
        "re",
        "statistics",
        "sys",
        "time",
        "tomllib",
        "typing",
        "unicodedata",
    ];
    assert_eq!(monty::builtin_module_names(), promised);
}
