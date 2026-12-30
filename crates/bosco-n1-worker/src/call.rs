//! One program in a process of its own that computes, and a host that bounds it and answers for
//! everything outside.
//!
//! The process holds no file, no socket and no secret. A workflow's calculation asks for nothing.
//! When a function of an app calls `sql`, `fetch`, `tool` or `send`, the process writes the request
//! on stdout and waits for the host's answer on stdin, one JSON document per line; what the request
//! may reach is the host's to decide.
//!
//! ```text
//! host    {"program", "work", "limits"}
//! process {"ask": {"name", "args", "named"}}      host {"ok": …} or {"raise", "message"}
//! process {"done": {"value", "prints"}} or {"failed": {"why", "prints"}}
//! ```

use std::fmt;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use monty::{MontyRun, RunProgress};
use monty_types::{
    CallArgs, CompileOptions, DateTimeSource, ExcType, ExtFunctionResult, MontyException,
    MontyObject, NameLookupResult, OsFunctionCall, OsPolicy, PrintWriter, ProcessTime, RandomStart,
    ResourceLimits, ResourceTracker, SandboxTimeZone, SleepMode,
};
use serde::de::{self, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::convert;
use crate::protocol::{ErrorCode, Failure, Limits, MAX_PROGRAM_BYTES, MAX_REQUEST_BYTES};

/// The functions a program of an app is given; there is nothing to import for them.
const GIVEN: [&str; 5] = ["sql", "fetch", "tool", "now", "send"];
const MODULES: &str = "base64, bisect, collections, copy, csv, dataclasses, datetime, decimal, \
fnmatch, functools, hashlib, itertools, json, math, re, statistics, tomllib, typing, unicodedata";
/// The longest line either side reads: a file of 3 MiB as JSON, with room for its escapes.
const LINE: usize = 16 * 1024 * 1024;
/// What an author sees of his `print`s.
const PRINTS: usize = 16 * 1024;
/// How long the start of Bosco waits to know what its kernel refuses.
const PROBE: Duration = Duration::from_secs(5);
/// The longest failure told to the author of an app, and to the log for a calculation.
const APP_FAILURE: usize = 4 * 1024;
const TRANSFORM_FAILURE: usize = 1024;
/// The output ceiling of a calculation counts `{"ok":true,"result":…}` or `{"ok":false,"error":…}`:
/// what is sent, with its empty `prints`, is this much longer in both cases.
const TRANSFORM_FRAME: usize = 10;
/// What is kept of the reason a process gives when it cannot run a program at all.
const STDERR: u64 = 4 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Call {
    pub program: String,
    pub work: Work,
    pub limits: Limits,
}

/// What is asked of a program.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Work {
    /// A workflow's calculation: the value of the program's last expression, computed from
    /// `source` alone. It is given no function to ask its host with.
    Transform { source: Value },
    /// One function of an app, its arguments given by name.
    Function {
        name: String,
        args: Value,
        /// What `now()` gives: an RFC 3339 instant in the owner's zone.
        now: String,
    },
}

impl Work {
    /// How the process is started: it bounds the request it reads before knowing what it holds.
    fn mode(&self) -> &'static str {
        match self {
            Self::Transform { .. } => "transform",
            Self::Function { .. } => "call",
        }
    }
}

impl Call {
    /// What a function of an app may take: two seconds of computing, the time spent waiting for
    /// answers aside. The memory counts the answers the program holds: a page of 5 MiB read as
    /// JSON takes ten times that.
    pub const APP_LIMITS: Limits = Limits {
        cpu_ms: 2_000,
        memory_bytes: 256 * 1024 * 1024,
        output_bytes: 4 * 1024 * 1024,
    };
}

/// What a program asks its host.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Ask {
    pub name: String,
    pub args: Vec<Value>,
    pub named: Map<String, Value>,
}

/// The exceptions a host raises in a program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Raise {
    /// The outside answered badly: `OSError`.
    Os,
    /// The outside did not answer: `TimeoutError`, an `OSError` too.
    Timeout,
    /// Outside what the owner approved: `PermissionError`.
    Permission,
    Value,
    Type,
}

#[derive(Debug)]
pub enum Answer {
    /// The text of one JSON value; the program receives its keys in this order.
    Json(String),
    Raise(Raise, String),
}

/// How a call ended.
#[derive(Debug)]
pub struct Spoken {
    /// What the function returned, or why it did not.
    pub result: Result<Value, Failure>,
    /// What a function of an app printed; a calculation's prints are dropped.
    pub prints: String,
}

/// What the kernel refuses a call's process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Held {
    pub files: bool,
    pub sockets: bool,
    pub programs: bool,
}

// ---- the host's side

struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn(worker: &Path, mode: &str) -> io::Result<Killed> {
    Command::new(worker)
        .arg(mode)
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map(Killed)
}

/// Runs `call` in a process of `worker`, answering what it asks with `answer`; `None` ends the
/// call there, and no line of the program runs after that question. Waiting for `answer` costs
/// the program none of its time, but nothing goes on after `until`.
///
/// # Errors
/// Only when the process cannot be started: a program that fails or a process that dies is a
/// [`Spoken`].
pub fn converse(
    worker: &Path,
    call: &Call,
    until: Instant,
    mut answer: impl FnMut(&Ask) -> Option<Answer>,
) -> io::Result<Spoken> {
    let mut child = spawn(worker, call.work.mode())?;
    let mut stdin = child.0.stdin.take().expect("stdin was piped");
    let stdout = child.0.stdout.take().expect("stdout was piped");
    let ceiling = usize::try_from(call.limits.output_bytes).unwrap_or(LINE);
    let most = match call.work {
        Work::Transform { .. } => ceiling.saturating_add(TRANSFORM_FRAME),
        Work::Function { .. } => ceiling,
    };
    let (say, heard) = mpsc::channel();
    thread::spawn(move || {
        let mut lines = BufReader::new(stdout);
        while let Some(line) = read_line(&mut lines, most).transpose() {
            let last = line.is_err();
            if say.send(line).is_err() || last {
                break;
            }
        }
    });
    // Written from a thread of its own: a process that does not read leaves a full pipe, and this
    // side would wait on it without end. It is killed below, which closes the pipe.
    let (send, written) = mpsc::channel::<Vec<u8>>();
    thread::spawn(move || {
        for line in written {
            // A process that died closes its pipe under this write; what it said last decides.
            if stdin.write_all(&line).and_then(|()| stdin.flush()).is_err() {
                break;
            }
        }
    });
    let failed = |failure| {
        Ok(Spoken {
            result: Err(failure),
            prints: String::new(),
        })
    };
    let patience = call.limits.wall_deadline();
    let mut line = serde_json::to_vec(call).map_err(io::Error::other)?;
    loop {
        line.push(b'\n');
        let _ = send.send(std::mem::take(&mut line));
        let left = until.saturating_duration_since(Instant::now());
        const OVER: &str = "the whole call took more time than it may";
        if left.is_zero() {
            return failed(Failure::new(ErrorCode::TimeLimit, OVER));
        }
        let said = match heard.recv_timeout(patience.min(left)) {
            Ok(Ok(said)) => said,
            Ok(Err(error)) if error.kind() == io::ErrorKind::FileTooLarge => {
                let why = format!("the program wrote more than the {ceiling} bytes it may");
                return failed(Failure::new(ErrorCode::OutputLimit, why));
            }
            Ok(Err(_)) | Err(RecvTimeoutError::Disconnected) => {
                return failed(died(child, call.limits));
            }
            Err(RecvTimeoutError::Timeout) => {
                let why = if left < patience {
                    OVER
                } else {
                    "the program went over the time limit of a call"
                };
                return failed(Failure::new(ErrorCode::TimeLimit, why));
            }
        };
        let said: Said = match serde_json::from_slice(&said) {
            Ok(said) => said,
            Err(error) => {
                let why = format!("the process answered badly: {error}");
                return failed(Failure::new(ErrorCode::WorkerCrashed, why));
            }
        };
        let ask = match said {
            Said::Ask(ask) => ask,
            Said::Done { value, prints } => {
                return Ok(Spoken {
                    result: Ok(value),
                    prints,
                });
            }
            Said::Failed { why, prints } => {
                return Ok(Spoken {
                    result: Err(why),
                    prints,
                });
            }
        };
        line = match answer(&ask) {
            None => {
                return failed(Failure::new(
                    ErrorCode::SandboxError,
                    "the call was ended by Bosco",
                ));
            }
            // Written around the host's own text, so its keys keep their order.
            Some(Answer::Json(text)) => format!("{{\"ok\":{text}}}").into_bytes(),
            Some(Answer::Raise(raise, message)) => json!({"raise": raise, "message": message})
                .to_string()
                .into_bytes(),
        };
        if line.contains(&b'\n') {
            line.retain(|byte| *byte != b'\n');
        }
        if line.len() >= LINE {
            line = json!({"raise": Raise::Value, "message": "the answer is too large for a program: ask for less"})
                .to_string()
                .into_bytes();
        }
    }
}

/// Why a process ended without an answer, once its output is closed.
fn died(mut child: Killed, limits: Limits) -> Failure {
    // One that is already ending keeps its own status; one that only closed its output ends here.
    let _ = child.0.kill();
    let status = match child.0.wait() {
        Ok(status) => status,
        Err(error) => return Failure::new(ErrorCode::WorkerCrashed, error.to_string()),
    };
    if status.code() == Some(monty_types::OOM_EXIT_CODE) {
        return Failure::new(
            ErrorCode::MemoryLimit,
            format!(
                "the program used more memory than the {} MiB of a call",
                limits.memory_bytes >> 20
            ),
        );
    }
    let mut reason = Vec::new();
    if let Some(stderr) = child.0.stderr.take() {
        let _ = stderr.take(STDERR).read_to_end(&mut reason);
    }
    let reason = String::from_utf8_lossy(&reason);
    let why = format!(
        "the program ended its process without an answer ({status}): too much memory, or a fault of the process\n{}",
        reason.trim()
    );
    Failure::new(breached(status), why.trim_end())
}

/// The limit a process met, read from the signal the kernel ended it with.
fn breached(status: ExitStatus) -> ErrorCode {
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return match signal {
            libc::SIGXCPU | libc::SIGKILL => ErrorCode::TimeLimit,
            _ => ErrorCode::MemoryLimit,
        };
    }
    let _ = status;
    ErrorCode::WorkerCrashed
}

/// What the kernel refuses a call's process on this machine: the process tries each thing itself.
///
/// # Errors
/// When the process cannot be started or does not answer within [`PROBE`].
pub fn probe(worker: &Path) -> io::Result<Held> {
    let mut child = spawn(worker, "probe")?;
    let stdout = child.0.stdout.take().expect("stdout was piped");
    let (say, heard) = mpsc::channel();
    thread::spawn(move || {
        let mut said = String::new();
        let read = stdout.take(4_096).read_to_string(&mut said);
        let _ = say.send(read.map(|_| said));
    });
    let said = heard
        .recv_timeout(PROBE)
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
    serde_json::from_str(&said).map_err(io::Error::other)
}

/// One line without its end, `None` at the end of the stream; past `most` bytes, an error of kind
/// `FileTooLarge`, and no more than that is read.
fn read_line(source: &mut impl BufRead, most: usize) -> io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    let limit = u64::try_from(most).unwrap_or(u64::MAX).saturating_add(1);
    source.by_ref().take(limit).read_until(b'\n', &mut line)?;
    if line.len() > most && !line.ends_with(b"\n") {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    if line.pop() != Some(b'\n') {
        return Ok(None);
    }
    Ok(Some(line))
}

// ---- the process's side

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Said {
    Ask(Ask),
    Done { value: Value, prints: String },
    Failed { why: Failure, prints: String },
}

#[derive(Deserialize)]
struct Heard {
    ok: Option<Ordered>,
    raise: Option<Raise>,
    message: Option<String>,
}

/// Reads one call of an app's function, or with `transform` one calculation, holds the process to it with `confine`, then runs the program, asking `out`
/// and hearing `source`.
///
/// # Errors
/// The process could not be confined, and nothing ran; or the host is gone. Everything else,
/// a request that is no call included, is told to the host.
pub fn serve(
    transform: bool,
    source: &mut impl BufRead,
    out: &mut impl Write,
    confine: impl FnOnce(&Call) -> Result<(), String>,
) -> Result<(), String> {
    let (request, failure) = if transform {
        (MAX_REQUEST_BYTES, TRANSFORM_FAILURE)
    } else {
        (LINE, APP_FAILURE)
    };
    let mut prints = String::new();
    let result = match read_call(source, request) {
        Ok(call) => {
            confine(&call)?;
            match &call.work {
                Work::Transform { source } => calculate(&call, source),
                Work::Function { name, args, now } => {
                    call_function(&call, name, args, now, source, out, &mut prints)
                }
            }
        }
        Err(why) => Err(Failure::new(ErrorCode::InvalidTask, why)),
    };
    let said = match result {
        Ok(value) => Said::Done { value, prints },
        Err(why) => Said::Failed {
            why: Failure::new(why.code, cut(why.message, failure)),
            prints,
        },
    };
    write(out, &said)
}

fn read_call(source: &mut impl BufRead, most: usize) -> Result<Call, String> {
    let line = read_line(source, most)
        .map_err(|error| match error.kind() {
            io::ErrorKind::FileTooLarge => format!("request is larger than the {most}-byte limit"),
            _ => error.to_string(),
        })?
        .ok_or("no call on stdin")?;
    let call: Call = serde_json::from_slice(&line).map_err(|error| error.to_string())?;
    call.limits.validated()?;
    if let Work::Transform { .. } = call.work
        && call.program.len() > MAX_PROGRAM_BYTES
    {
        return Err(format!(
            "program is {} bytes, above the {MAX_PROGRAM_BYTES}-byte limit",
            call.program.len()
        ));
    }
    Ok(call)
}

fn write(out: &mut impl Write, said: &Said) -> Result<(), String> {
    let mut line = serde_json::to_vec(said).map_err(|error| error.to_string())?;
    line.push(b'\n');
    out.write_all(&line)
        .and_then(|()| out.flush())
        .map_err(|error| error.to_string())
}

fn raise(kind: ExcType, message: impl Into<String>) -> ExtFunctionResult {
    MontyException::new(kind, Some(message.into())).into()
}

/// No clock, no sleep, no chance and no zone of this machine: each is asked of the host, which
/// refuses, so the same program on the same data computes the same thing on a replay. A generator
/// the program seeds itself stays usable.
fn sandbox_policy() -> OsPolicy {
    OsPolicy {
        datetime: DateTimeSource::CallHost,
        sleep: SleepMode::CallHost,
        process_time: ProcessTime::Zero,
        random_start: RandomStart::CallHost,
        timezone: SandboxTimeZone::utc(),
    }
}

/// The interpreter reports its own limits as Python exceptions: they keep their codes.
fn raised(error: &MontyException) -> Failure {
    let code = match error.exc_type() {
        ExcType::MemoryError => ErrorCode::MemoryLimit,
        ExcType::TimeoutError => ErrorCode::TimeLimit,
        _ => ErrorCode::SandboxError,
    };
    Failure::new(code, error.to_string())
}

fn compile(program: String, file: &str, names: Vec<String>) -> Result<MontyRun, Failure> {
    MontyRun::new(program, file, names, CompileOptions::default())
        .map(|run| run.with_os_policy(sandbox_policy()))
        .map_err(|error| raised(&error))
}

fn budget(limits: Limits, memory: u64) -> ResourceTracker {
    ResourceTracker::new(ResourceLimits {
        max_feed_duration: Some(limits.cpu_duration()),
        max_memory: usize::try_from(memory).ok(),
        ..ResourceLimits::default()
    })
}

fn input(value: &Value) -> Result<MontyObject, Failure> {
    convert::json_to_monty(value).map_err(|why| Failure::new(ErrorCode::InvalidTask, why))
}

/// Runs a calculation in one go: the interpreter refuses by itself all it would ask a host for.
fn calculate(call: &Call, source: &Value) -> Result<Value, Failure> {
    let names = vec!["source".to_owned()];
    let value = compile(call.program.clone(), "transform.py", names)?
        .run(
            vec![input(source)?],
            budget(call.limits, call.limits.memory_bytes),
            PrintWriter::Disabled,
        )
        .map_err(|error| raised(&error))?;
    convert::monty_to_json(&value).map_err(|why| Failure::new(ErrorCode::SandboxError, why))
}

/// Runs `function` of an app, asking the host for each thing outside.
fn call_function(
    call: &Call,
    function: &str,
    args: &Value,
    now: &str,
    source: &mut impl BufRead,
    out: &mut impl Write,
    prints: &mut String,
) -> Result<Value, Failure> {
    let mut names: Vec<String> = GIVEN.iter().map(ToString::to_string).collect();
    names.push("_args".to_owned());
    let mut inputs: Vec<MontyObject> = GIVEN
        .iter()
        .map(|name| MontyObject::function((*name).to_owned(), None))
        .collect();
    inputs.push(input(args)?);
    let run = compile(
        format!("{}\n{function}(**_args)\n", call.program),
        "main.py",
        names,
    )?;
    // The other half is for the process itself and the answers of the host while they are read.
    let budget = budget(call.limits, call.limits.memory_bytes / 2);
    let mut print = PrintWriter::CollectString(prints, Some(PRINTS));
    let mut progress = run.start(inputs, budget, print.reborrow());
    loop {
        progress = match progress.map_err(|error| raised(&error))? {
            RunProgress::Complete(value) => {
                return convert::monty_to_json(&value).map_err(|why| {
                    let why = format!("{function} returned something that cannot be used: {why}");
                    Failure::new(ErrorCode::SandboxError, why)
                });
            }
            RunProgress::FunctionCall(asked) => {
                let answer = if asked.function_name == "now" {
                    ExtFunctionResult::Return(MontyObject::string(now.to_owned()))
                } else {
                    match given(&asked.function_name, &asked.args) {
                        Err(why) => raise(ExcType::TypeError, why),
                        Ok(ask) => heard(
                            &answered(ask, source, out)
                                .map_err(|why| Failure::new(ErrorCode::WorkerCrashed, why))?,
                        ),
                    }
                };
                asked.resume(answer, print.reborrow())
            }
            RunProgress::OsCall(asked) => {
                let answer = match &asked.function_call {
                    OsFunctionCall::Import(import) => raise(
                        ExcType::ModuleNotFoundError,
                        format!("No module named '{}'", import.module),
                    ),
                    _ => raise(
                        ExcType::NotImplementedError,
                        "a program has no clock, file, environment or chance; now() gives the time as text",
                    ),
                };
                asked.resume(answer, print.reborrow())
            }
            RunProgress::NameLookup(asked) => {
                asked.resume(NameLookupResult::Undefined, print.reborrow())
            }
            RunProgress::ResolveFutures(_) => {
                return Err(Failure::new(
                    ErrorCode::SandboxError,
                    "await has nothing to wait for: fetch and tool answer at once",
                ));
            }
        };
    }
}

/// The line the host answers `ask` with.
fn answered(ask: Ask, source: &mut impl BufRead, out: &mut impl Write) -> Result<Vec<u8>, String> {
    write(out, &Said::Ask(ask))?;
    read_line(source, LINE)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "the host is gone".to_owned())
}

fn given(name: &str, args: &CallArgs) -> Result<Ask, String> {
    let read = |value| convert::object_to_json(value, 0);
    let mut named = Map::new();
    for (key, value) in args.kwargs() {
        named.insert(key.as_str().unwrap_or_default().to_owned(), read(value)?);
    }
    Ok(Ask {
        name: name.to_owned(),
        args: args.args().map(read).collect::<Result<_, _>>()?,
        named,
    })
}

fn heard(line: &[u8]) -> ExtFunctionResult {
    match serde_json::from_slice::<Heard>(line) {
        Ok(Heard {
            raise: Some(kind),
            message,
            ..
        }) => raise(
            match kind {
                Raise::Os => ExcType::OSError,
                Raise::Timeout => ExcType::TimeoutError,
                Raise::Permission => ExcType::PermissionError,
                Raise::Value => ExcType::ValueError,
                Raise::Type => ExcType::TypeError,
            },
            message.unwrap_or_default(),
        ),
        // A JSON null reads as an absent `ok`: the answer is None.
        Ok(Heard { ok, .. }) => {
            ExtFunctionResult::Return(ok.map_or_else(MontyObject::none, |o| o.0))
        }
        Err(error) => raise(
            ExcType::ValueError,
            format!("the answer cannot be given to a program: {error}"),
        ),
    }
}

/// What the author of an app may do instead, for the refusals of the subset that a Python habit
/// runs into.
#[must_use]
pub fn hint(error: &str) -> String {
    let advice = [
        ("No module named", format!("the modules are {MODULES}")),
        (
            "is not an iterator",
            "next() does not take a generator here; build a list and take [0]".to_owned(),
        ),
        ("yield", "build and return a list".to_owned()),
        (
            "'del' statement",
            "use d.pop(key), or build a new value".to_owned(),
        ),
        (
            "subclassing 'Exception'",
            "raise ValueError(\"…\")".to_owned(),
        ),
        ("method decorators", "write a plain function".to_owned()),
        (
            "isocalendar",
            "count from weekday() and timedelta".to_owned(),
        ),
        (
            "time limit",
            "one call has 2 seconds of computing: let sql() do the sums and the sorts".to_owned(),
        ),
    ];
    let error = error.trim_end();
    advice
        .iter()
        .find(|(word, _)| error.contains(word))
        .map_or_else(
            || error.to_owned(),
            |(_, instead)| format!("{error}\n  hint: {instead}"),
        )
}

fn cut(mut text: String, most: usize) -> String {
    if text.len() > most {
        let at = text.floor_char_boundary(most);
        text.truncate(at);
        text.push('…');
    }
    text
}

/// One JSON value read straight into the interpreter's, its keys in the order they were written:
/// a program that walks the columns of a row meets them as its query named them.
struct Ordered(MontyObject);

impl<'de> Deserialize<'de> for Ordered {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Reader;
        impl<'de> Visitor<'de> for Reader {
            type Value = MontyObject;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_unit<E>(self) -> Result<MontyObject, E> {
                Ok(MontyObject::none())
            }
            fn visit_bool<E>(self, value: bool) -> Result<MontyObject, E> {
                Ok(MontyObject::bool(value))
            }
            fn visit_i64<E>(self, value: i64) -> Result<MontyObject, E> {
                Ok(MontyObject::int(value))
            }
            // An identifier past 63 bits is one for the program too, not a sum: kept as near.
            fn visit_u64<E>(self, value: u64) -> Result<MontyObject, E> {
                Ok(i64::try_from(value)
                    .map_or_else(|_| MontyObject::string(value.to_string()), MontyObject::int))
            }
            fn visit_f64<E>(self, value: f64) -> Result<MontyObject, E> {
                Ok(MontyObject::float(value))
            }
            fn visit_str<E>(self, value: &str) -> Result<MontyObject, E> {
                Ok(MontyObject::string(value.to_owned()))
            }
            fn visit_string<E>(self, value: String) -> Result<MontyObject, E> {
                Ok(MontyObject::string(value))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<MontyObject, A::Error> {
                let mut items = Vec::new();
                while let Some(Ordered(item)) = seq.next_element()? {
                    items.push(item);
                }
                Ok(MontyObject::list(items))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<MontyObject, A::Error> {
                let mut entries: Vec<(MontyObject, MontyObject)> = Vec::new();
                while let Some(key) = map.next_key::<String>()? {
                    let Ordered(value) = map.next_value()?;
                    entries.push((MontyObject::string(key), value));
                }
                Ok(MontyObject::dict(entries))
            }
        }
        deserializer
            .deserialize_any(Reader)
            .map(Ordered)
            .map_err(de::Error::custom)
    }
}
