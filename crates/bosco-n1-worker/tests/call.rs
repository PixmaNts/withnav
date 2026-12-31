//! One call of one function of an app, in a process of its own: what the program may ask the
//! host for, and what the process refuses itself.

use std::time::{Duration, Instant};

#[cfg(unix)]
use bosco_n1_worker::ErrorCode;
#[cfg(unix)]
use bosco_n1_worker::call::probe;
use bosco_n1_worker::call::{Answer, Ask, Call, Raise, Spoken, Work, converse, hint};
use serde_json::{Value, json};

/// Far more than any call here takes.
const LONG: Duration = Duration::from_secs(60);

fn worker() -> &'static std::path::Path {
    std::path::Path::new(env!("CARGO_BIN_EXE_bosco-n1-worker"))
}

fn call(program: &str, args: Value) -> Call {
    Call {
        program: program.to_owned(),
        work: Work::Function {
            name: "main".to_owned(),
            args,
            now: "2026-12-23T07:30:00+01:00".to_owned(),
        },
        limits: Call::APP_LIMITS,
    }
}

fn run(program: &str, args: Value, answer: impl FnMut(&Ask) -> Option<Answer>) -> Spoken {
    converse(
        worker(),
        &call(program, args),
        Instant::now() + LONG,
        answer,
    )
    .unwrap()
}

fn alone(source: &str) -> Spoken {
    run(source, json!({}), |ask| panic!("asked for {ask:?}"))
}

// Given a program that asks the host for rows, for an address and for the time
// When it is called with arguments by name
// Then the host sees each request as it was written, the program gets the answers, in the order
//   the host wrote the keys, and its result comes back with what it printed
#[test]
fn a_program_asks_its_host_and_returns() {
    let mut asked = Vec::new();
    let spoken = run(
        "def main(month):\n    rows = sql('SELECT b, a FROM t WHERE m = ?', month)\n    page = fetch('https://a.example/x', form='text')\n    print(list(rows[0].keys()))\n    return {'sum': sum(r['a'] for r in rows), 'page': page, 'now': now()[:10]}\n",
        json!({"month": "2026-11"}),
        |ask| {
            asked.push((ask.name.clone(), ask.args.clone(), ask.named.clone()));
            Some(match ask.name.as_str() {
                "sql" => Answer::Json(r#"[{"b": 2, "a": 1}, {"b": 4, "a": 41}]"#.to_owned()),
                _ => Answer::Json("\"bonjour\"".to_owned()),
            })
        },
    );
    assert_eq!(
        spoken.result.unwrap(),
        json!({"sum": 42, "page": "bonjour", "now": "2026-12-23"})
    );
    assert_eq!(spoken.prints, "['b', 'a']\n");
    assert_eq!(asked[0].0, "sql");
    assert_eq!(
        asked[0].1,
        [json!("SELECT b, a FROM t WHERE m = ?"), json!("2026-11")]
    );
    assert_eq!(asked[1].2["form"], "text");
}

// Given a host that refuses a request
// When the program catches the error
// Then it goes on; when it does not, its failure says the host's own words
#[test]
fn a_refusal_of_the_host_is_an_exception_the_program_may_catch() {
    let refuse = |_: &Ask| {
        Some(Answer::Raise(
            Raise::Os,
            "pas de réponse de a.example".to_owned(),
        ))
    };
    let caught = "def main():\n    try:\n        return fetch('https://a.example')\n    except OSError as e:\n        return str(e)\n";
    assert_eq!(
        run(caught, json!({}), refuse).result.unwrap(),
        json!("pas de réponse de a.example")
    );
    let not = "def main():\n    return fetch('https://a.example')\n";
    let failure = run(not, json!({}), refuse).result.unwrap_err().message;
    assert!(failure.contains("pas de réponse de a.example"), "{failure}");
}

// Given a host that ends the call instead of answering
// When the program asks
// Then the process is gone and no code of the program ran after the question
#[test]
fn a_call_the_host_ends_goes_no_further() {
    let mut asked = 0;
    let spoken = run(
        "def main():\n    try:\n        fetch('https://a.example')\n    except Exception:\n        pass\n    fetch('https://b.example')\n",
        json!({}),
        |_| {
            asked += 1;
            None
        },
    );
    assert_eq!(asked, 1);
    assert!(spoken.result.is_err());
}

// Given programs that reach for the machine, compute without end, fill the memory or are wrong
// When each is called
// Then each fails with words an author can act on, and none hangs
#[test]
fn a_program_is_bounded_and_told_why() {
    let started = Instant::now();
    for (source, part) in [
        (
            "def main():\n    return open('/etc/passwd').read()\n",
            "now() gives the time",
        ),
        ("import socket\ndef main():\n    pass\n", "the modules are"),
        (
            "def main():\n    while True:\n        pass\n",
            "let sql() do the sums",
        ),
        (
            "def main():\n    x = 'a' * 10\n    while True:\n        x = x + x\n",
            "memory",
        ),
        ("def main(:\n    pass\n", "main.py"),
        ("def main():\n    return {1, 2}\n", "no json spelling"),
        ("def other():\n    pass\n", "main"),
        (
            "def main():\n    return sql(1, key=2)\n",
            "sql(query, value, …)",
        ),
    ] {
        let failure = run(source, json!({}), |_| {
            Some(Answer::Raise(
                Raise::Type,
                "sql(query, value, …) takes the query first".into(),
            ))
        })
        .result
        .unwrap_err();
        let failure = hint(&failure.message);
        assert!(
            failure.to_lowercase().contains(part),
            "{part} is not in: {failure}"
        );
    }
    assert!(started.elapsed() < Duration::from_secs(40));
}

// Given a program that prints without end
// When it is called
// Then what it printed is cut and its result still comes back
#[test]
fn prints_are_kept_for_the_author_and_bounded() {
    let spoken =
        alone("def main():\n    for i in range(20000):\n        print('ligne', i)\n    return 1\n");
    assert!(spoken.prints.len() <= 20 * 1024, "{}", spoken.prints.len());
    assert!(spoken.prints.starts_with("ligne 0\n"));
}

// Given the process a call runs in, after it has bounded itself
// When it tries to open a file, to make a socket and to start a program, itself and not through
//   the interpreter
// Then the kernel refuses all three
#[cfg(target_os = "linux")]
#[test]
fn the_process_denies_itself_files_sockets_and_programs() {
    let held = probe(worker()).unwrap();
    assert!(held.files && held.sockets && held.programs, "{held:?}");
}

/// A shell script that is no worker. Another process writes it: a descriptor open for writing here
/// would pass to a process another test starts at that moment, and Linux refuses to run a file
/// someone may still write (`ETXTBSY`).
#[cfg(unix)]
fn script(dir: &std::path::Path, body: &str) -> std::path::PathBuf {
    let path = dir.join("script");
    let written = std::process::Command::new("/bin/sh")
        .args([
            "-c",
            r#"printf '#!/bin/sh\n%s\n' "$1" > "$0" && chmod 700 "$0""#,
        ])
        .arg(&path)
        .arg(body)
        .status()
        .unwrap();
    assert!(written.success());
    path
}

/// Whether the process that wrote its number beside `script` is still in the process table.
#[cfg(target_os = "linux")]
fn alive(script: &std::path::Path) -> bool {
    let pid = std::fs::read_to_string(script.with_extension("pid")).unwrap();
    std::path::Path::new("/proc").join(pid.trim()).exists()
}

// Given a process that never reads what it is sent, and a request larger than a pipe holds
// When a call is made of it, then when it is asked what the kernel refuses it
// Then both end with an error in a few seconds, and neither process is left: a start of Bosco
//   never waits on them
#[cfg(target_os = "linux")]
#[test]
fn a_process_that_hears_nothing_holds_nobody() {
    let dir = std::env::temp_dir().join(format!("bosco-deaf-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let worker = script(&dir, r#"echo $$ > "$0.pid"; exec sleep 20"#);
    let started = Instant::now();
    let call = call(&"x".repeat(1 << 20), json!({}));
    let spoken = converse(&worker, &call, Instant::now() + LONG, |_| None).unwrap();
    assert_eq!(spoken.result.unwrap_err().code, ErrorCode::TimeLimit);
    assert!(!alive(&worker), "the silent process outlived its deadline");
    assert!(probe(&worker).is_err());
    assert!(!alive(&worker), "the probed process outlived its deadline");
    assert!(
        started.elapsed() < Duration::from_secs(17),
        "{:?}",
        started.elapsed()
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

// Given processes that die without an answer, or that write without end
// When a call is made of each
// Then the way it ended gives the code, and the reason a process wrote of itself is told
#[cfg(unix)]
#[test]
fn a_process_that_dies_is_told_by_the_way_it_ended() {
    let dir = std::env::temp_dir().join(format!("bosco-dies-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let call = call("", json!({}));
    for (body, code, part) in [
        (
            "echo broken >&2; exit 7",
            ErrorCode::WorkerCrashed,
            "broken",
        ),
        ("exit 65", ErrorCode::MemoryLimit, "256 MiB"),
        ("kill -SEGV $$", ErrorCode::MemoryLimit, "signal"),
        ("kill -XCPU $$", ErrorCode::TimeLimit, "signal"),
        ("exec cat /dev/zero", ErrorCode::OutputLimit, "bytes"),
    ] {
        let worker = script(&dir, body);
        let spoken = converse(&worker, &call, Instant::now() + LONG, |_| None).unwrap();
        let failure = spoken.result.unwrap_err();
        assert_eq!(failure.code, code, "{body}: {}", failure.message);
        assert!(
            failure.message.contains(part),
            "{body}: {}",
            failure.message
        );
    }
    let missing = dir.join("missing");
    assert!(converse(&missing, &call, Instant::now() + LONG, |_| None).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

// Given a program that asks its host again and again, each answer coming at once
// When its whole time is over
// Then the call ends there: no number of quick questions makes it last
#[test]
fn a_call_ends_when_its_whole_time_is_over() {
    let started = Instant::now();
    let call = call(
        "def main():\n    while True:\n        sql('SELECT 1')\n",
        json!({}),
    );
    let until = Instant::now() + Duration::from_millis(700);
    let spoken = converse(worker(), &call, until, |_| {
        std::thread::sleep(Duration::from_millis(20));
        Some(Answer::Json("[]".to_owned()))
    })
    .unwrap();
    let why = spoken.result.unwrap_err().message;
    assert!(why.contains("whole call"), "{why}");
    assert!(started.elapsed() < Duration::from_secs(5));
}
