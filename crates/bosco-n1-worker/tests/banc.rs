//! What a workflow's calculation is promised: one test per promise.
//!
//! Everything here runs the real worker binary in its own process, exactly as the
//! host does. Nothing is simulated: a limit that the kernel has to enforce is
//! enforced by the kernel, and an isolation claim is only a claim once a program
//! has tried to break it and been refused.

use std::{
    io::Write,
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use bosco_n1_worker::{
    ErrorCode, Failure, Limits,
    call::{Call, Spoken, Work, converse},
    protocol::{MAX_PROGRAM_BYTES, MAX_REQUEST_BYTES},
};
use serde_json::{Value, json};

const WORKER: &str = env!("CARGO_BIN_EXE_bosco-n1-worker");

fn spoken(source: Value, program: &str, limits: Limits) -> Spoken {
    let call = Call {
        program: program.to_owned(),
        work: Work::Transform { source },
        limits,
    };
    let until = Instant::now() + limits.wall_deadline();
    converse(Path::new(WORKER), &call, until, |ask| {
        panic!("a calculation asked for {ask:?}")
    })
    .expect("the worker binary must spawn")
}

fn run(source: Value, program: &str) -> Result<Value, Failure> {
    spoken(source, program, Limits::default()).result
}

/// The code and the message of a program that must fail.
fn failure(program: &str) -> (ErrorCode, String) {
    let failure = run(json!(null), program).expect_err(program);
    (failure.code, failure.message)
}

// --- transformations -------------------------------------------------------

#[test]
fn walks_a_list_and_maps_each_item() {
    let reply = run(
        json!({"items": [1, 2, 3]}),
        "doubled = []\nfor item in source['items']:\n    doubled.append(item * 2)\ndoubled",
    );
    assert_eq!(reply, Ok(json!([2, 4, 6])));
}

#[test]
fn a_program_ending_in_none_succeeds_with_a_null_result() {
    assert_eq!(run(json!(null), "None"), Ok(Value::Null));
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
        Ok(json!({"number": "F-2026-1", "total": 1250.0, "currency": "EUR"}))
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
    assert_eq!(reply, Ok(json!({"a": 8, "b": 4})));
}

#[test]
fn a_handled_error_returns_a_value_and_an_uncaught_one_returns_a_coded_failure() {
    let handled = run(
        json!({"text": "not a number"}),
        "try:\n    total = int(source['text'])\nexcept ValueError:\n    total = 0\ntotal",
    );
    assert_eq!(handled, Ok(json!(0)));

    let (code, message) = failure("int('not a number')");
    assert_eq!(code, ErrorCode::SandboxError);
    assert!(message.contains("ValueError"), "{message}");
}

#[test]
fn a_syntax_error_is_refused_before_anything_runs() {
    assert_eq!(failure("def broken(:\n  1").0, ErrorCode::SandboxError);
}

#[test]
fn a_long_failure_is_cut() {
    let (code, message) = failure("raise ValueError('é' * 100000)");
    assert_eq!(code, ErrorCode::SandboxError);
    assert!(message.ends_with('…'));
    assert!(message.len() <= 1_027, "{}", message.len());
}

// --- capabilities the sandbox does not have --------------------------------

/// Each of `programs` must be refused, with one of `reasons`.
fn refused(programs: &[&str], reasons: &[&str]) {
    for program in programs {
        let (code, message) = failure(program);
        assert_eq!(code, ErrorCode::SandboxError, "{program}");
        assert!(
            reasons.iter().any(|reason| message.contains(reason)),
            "{program} answered {message}"
        );
    }
}

#[test]
fn the_clock_cannot_be_read() {
    refused(
        &[
            "import time\ntime.time()",
            "import time\ntime.monotonic()",
            "from datetime import datetime\ndatetime.now()",
            "from datetime import date\ndate.today()",
        ],
        &["NotImplementedError"],
    );
}

#[test]
fn process_time_reports_a_constant_and_cannot_witness_elapsed_time() {
    // `ProcessTime::Zero` is a deliberate choice: a program may call the function,
    // but it learns nothing about how long it has been running.
    let program =
        "total = 0\nfor i in range(1000):\n    total = total + i\nimport time\ntime.process_time()";
    let first = run(json!(null), program);
    let second = run(json!(null), program);
    assert_eq!(first, Ok(json!(0.0)));
    assert_eq!(first, second);
}

#[test]
fn an_unseeded_random_has_no_entropy() {
    refused(
        &["import random\nrandom.random()", "import os\nos.urandom(8)"],
        &["NotImplementedError"],
    );
}

#[test]
fn an_explicitly_seeded_generator_still_works_and_is_stable() {
    let program = "import random\nrandom.seed(11)\n[random.randint(0, 100) for _ in range(3)]";
    let first = run(json!(null), program);
    let second = run(json!(null), program);
    assert!(first.is_ok(), "{first:?}");
    assert_eq!(first, second);
}

#[test]
fn a_file_or_the_environment_cannot_be_read() {
    refused(
        &["open('/etc/passwd').read()", "import os\nos.environ"],
        &["NotImplementedError"],
    );
}

#[test]
fn a_socket_or_a_process_cannot_be_opened() {
    // Each attempt is refused for a reason of its own: a missing module, a missing attribute or
    // an unimplemented host call. What matters is that none of them reaches the host.
    refused(
        &[
            "import socket\nsocket.socket()",
            "import subprocess\nsubprocess.run(['/bin/true'])",
            "import os\nos.system('true')",
        ],
        &[
            "ModuleNotFoundError",
            "NotImplementedError",
            "AttributeError",
        ],
    );
}

#[test]
fn the_functions_of_an_app_do_not_exist() {
    refused(
        &[
            "sql('SELECT 1')",
            "fetch('https://a.example')",
            "tool('x')",
            "send('POST', 'https://a.example')",
            "now()",
        ],
        &["NameError"],
    );
}

#[test]
fn prints_are_dropped_and_cost_nothing_of_the_answer() {
    let limits = Limits {
        output_bytes: 100,
        ..Limits::default()
    };
    let spoken = spoken(json!(null), "print('noise' * 10000)\n1", limits);
    assert_eq!(spoken.result, Ok(json!(1)));
    assert_eq!(spoken.prints, "");
}

// --- limits ----------------------------------------------------------------

#[test]
fn an_infinite_loop_is_killed_with_a_time_limit() {
    let started = Instant::now();
    assert_eq!(failure("while True:\n    pass").0, ErrorCode::TimeLimit);
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(10), "took {elapsed:?}");
}

#[test]
fn an_excessive_allocation_is_stopped_by_the_memory_ceiling() {
    assert_eq!(
        failure("x = [0] * 100000000\nlen(x)").0,
        ErrorCode::MemoryLimit
    );
}

// The budget is the whole of 64 MiB: a function of an app has half of its own.
#[test]
fn a_calculation_may_use_more_than_half_of_its_memory() {
    assert_eq!(
        run(json!(null), "x = [0] * 2200000\nlen(x)"),
        Ok(json!(2_200_000))
    );
}

#[test]
fn an_oversized_answer_is_refused() {
    assert_eq!(failure("'x' * 2000000").0, ErrorCode::OutputLimit);
}

// The ceiling counts `{"ok":true,"result":…}` or `{"ok":false,"error":…}`, to the byte.
#[test]
fn an_answer_may_take_its_whole_ceiling_and_not_a_byte_more() {
    let under = |program: &str, output_bytes: usize| {
        let limits = Limits {
            output_bytes: output_bytes as u64,
            ..Limits::default()
        };
        spoken(json!(null), program, limits).result
    };
    let answer = r#"{"ok":true,"result":{"x":"aaaaaaaaaa"}}"#;
    let program = "{'x': 'a' * 10}";
    assert_eq!(under(program, answer.len()), Ok(json!({"x": "aaaaaaaaaa"})));
    let over = under(program, answer.len() - 1).unwrap_err();
    assert_eq!(over.code, ErrorCode::OutputLimit);

    let answer = r#"{"ok":false,"error":{"code":"sandbox_error","message":"ValueError: aa"}}"#;
    let (_, message) = failure("raise ValueError('aa')");
    let whole = answer.len() - "ValueError: aa".len() + json!(message).to_string().len() - 2;
    let raised = |bytes| under("raise ValueError('aa')", bytes).unwrap_err().code;
    assert_eq!(raised(whole), ErrorCode::SandboxError);
    assert_eq!(raised(whole - 1), ErrorCode::OutputLimit);

    let long = under("raise ValueError('a' * 1500)", 1_200).unwrap_err();
    assert_eq!(long.code, ErrorCode::SandboxError);
}

#[test]
fn an_oversized_request_or_a_limit_out_of_range_is_refused_before_running() {
    let data = json!("x".repeat(MAX_REQUEST_BYTES));
    assert_eq!(run(data, "1").unwrap_err().code, ErrorCode::InvalidTask);
    assert_eq!(
        failure(&"1\n".repeat(MAX_PROGRAM_BYTES)).0,
        ErrorCode::InvalidTask
    );
    let none = Limits {
        cpu_ms: 0,
        ..Limits::default()
    };
    let refused = spoken(json!(null), "1", none);
    assert_eq!(refused.result.unwrap_err().code, ErrorCode::InvalidTask);
}

// --- the parent survives everything ---------------------------------------

#[test]
fn a_run_that_breached_a_limit_does_not_poison_the_next_one() {
    assert_eq!(failure("while True:\n    pass").0, ErrorCode::TimeLimit);
    assert_eq!(run(json!({"a": 2}), "source['a'] + 1"), Ok(json!(3)));
}

#[test]
fn the_parent_leaves_no_zombie_child_behind() {
    for program in [
        "while True:\n    pass",
        "'x' * 2000000",
        "x = [0] * 100000000",
    ] {
        failure(program);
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

fn transform_worker() -> Child {
    Command::new(WORKER)
        .arg("transform")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the worker must spawn")
}

#[test]
fn a_request_without_end_is_refused_while_it_is_read() {
    let mut worker = transform_worker();
    let mut stdin = worker.stdin.take().expect("stdin was piped");
    let mut written = 0;
    // The worker that refused is gone, and its pipe with it.
    while written < 8 * MAX_REQUEST_BYTES && stdin.write_all(&[b'a'; 4096]).is_ok() {
        written += 4096;
    }
    assert!(written < 2 * MAX_REQUEST_BYTES, "read {written} bytes");
    let output = worker.wait_with_output().expect("the worker ends");
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(said.contains("invalid_task"), "{said}");
}

#[test]
fn an_unreadable_request_is_a_coded_failure_not_a_crash() {
    for request in [
        "not json",
        "{}",
        r#"{"program": "1", "work": {"transform": {"source": null}}, "limits": {}, "unknown": 1}"#,
    ] {
        let mut worker = transform_worker();
        let mut stdin = worker.stdin.take().expect("stdin was piped");
        writeln!(stdin, "{request}").expect("the worker reads its request");
        let output = worker.wait_with_output().expect("the worker ends");
        let said = String::from_utf8_lossy(&output.stdout);
        assert!(said.contains("invalid_task"), "{request}: {said}");
        assert!(output.status.success(), "a bad request must exit zero");
    }
}

// --- determinism -----------------------------------------------------------

#[test]
fn the_same_request_gives_the_same_bytes_twice() {
    let once = || {
        let result = run(
            json!({"rows": [{"k": "b", "v": 2}, {"k": "a", "v": 1}], "label": "x"}),
            "out = {'label': source['label']}\nfor row in source['rows']:\n    out[row['k']] = row['v'] * 3\nout",
        );
        serde_json::to_string(&result.unwrap()).unwrap()
    };
    let first = once();
    assert_eq!(first, once());
    assert_eq!(
        serde_json::from_str::<Value>(&first).unwrap(),
        json!({"label": "x", "b": 6, "a": 3})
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
