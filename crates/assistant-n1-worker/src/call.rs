//! One call of one function of an extension: a process of its own that computes, and a host that
//! answers for everything outside.
//!
//! The process holds no file, no socket and no secret. When the program calls `sql`, `fetch`,
//! `tool` or `now`, the process writes the request on stdout and waits for the host's answer on
//! stdin, one JSON document per line; what the request may reach is the host's to decide.
//!
//! ```text
//! host    {"source", "function", "args", "now", "limits"}
//! process {"ask": {"name", "args", "named"}}      host {"ok": …} or {"raise", "message"}
//! process {"done": …, "prints"} or {"failed": "…", "prints"}
//! ```

use std::fmt;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use monty::{MontyRun, RunProgress};
use monty_types::{
    CallArgs, CompileOptions, ExcType, ExtFunctionResult, MontyException, MontyObject,
    NameLookupResult, OsFunctionCall, PrintWriter, ResourceLimits, ResourceTracker,
};
use serde::de::{self, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::convert;
use crate::engine::sandbox_policy;
use crate::protocol::Limits;

/// The functions a program is given; there is nothing to import for them.
const GIVEN: [&str; 5] = ["sql", "fetch", "tool", "now", "send"];
const MODULES: &str = "base64, bisect, collections, copy, csv, dataclasses, datetime, decimal, \
fnmatch, functools, hashlib, itertools, json, math, re, statistics, tomllib, typing, unicodedata";
/// The longest line either side reads: a file of 3 MiB as JSON, with room for its escapes.
const LINE: usize = 16 * 1024 * 1024;
/// What an author sees of his `print`s.
const PRINTS: usize = 16 * 1024;
/// How long the start of Bosco waits to know what its kernel refuses.
const PROBE: Duration = Duration::from_secs(5);
/// The longest failure told.
const FAILURE: usize = 4 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Call {
    pub source: String,
    pub function: String,
    pub args: Value,
    /// What `now()` gives: an RFC 3339 instant in the owner's zone.
    pub now: String,
    pub limits: Limits,
}

impl Call {
    /// Two seconds of computing, the time spent waiting for answers aside. The memory counts the
    /// answers the program holds: a page of 5 MiB read as JSON takes ten times that.
    pub const LIMITS: Limits = Limits {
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
    pub result: Result<Value, String>,
    pub prints: String,
}

/// What the kernel holds a call's process to.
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
        .stderr(Stdio::null())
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
    let mut child = spawn(worker, "call")?;
    let mut stdin = child.0.stdin.take().expect("stdin was piped");
    let stdout = child.0.stdout.take().expect("stdout was piped");
    let most = usize::try_from(call.limits.output_bytes).unwrap_or(LINE);
    let (say, heard) = mpsc::channel();
    thread::spawn(move || {
        let mut lines = BufReader::new(stdout);
        while let Ok(Some(line)) = read_line(&mut lines, most) {
            if say.send(line).is_err() {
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
    let failed = |why: &str| Spoken {
        result: Err(why.to_owned()),
        prints: String::new(),
    };
    let patience = call.limits.wall_deadline();
    let mut line = serde_json::to_vec(call).map_err(io::Error::other)?;
    loop {
        line.push(b'\n');
        let _ = send.send(std::mem::take(&mut line));
        let left = until.saturating_duration_since(Instant::now());
        const OVER: &str = "the whole call took more time than it may";
        if left.is_zero() {
            return Ok(failed(OVER));
        }
        let Ok(said) = heard.recv_timeout(patience.min(left)) else {
            if left < patience && child.0.try_wait().is_ok_and(|status| status.is_none()) {
                return Ok(failed(OVER));
            }
            return Ok(match child.0.try_wait() {
                Ok(Some(status)) if status.code() == Some(monty_types::OOM_EXIT_CODE) => {
                    failed("the program used more memory than the 256 MiB of a call")
                }
                Ok(Some(status)) => failed(&format!(
                    "the program ended its process without an answer ({status}): too much memory, or an answer over {} MiB",
                    most >> 20
                )),
                _ => failed(&hint("the program went over the time limit of a call")),
            });
        };
        let said: Said = match serde_json::from_slice(&said) {
            Ok(said) => said,
            Err(error) => return Ok(failed(&format!("the process answered badly: {error}"))),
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
            None => return Ok(failed("the call was ended by Bosco")),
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

/// One line without its end, `None` at the end of the stream or past `most` bytes.
fn read_line(source: &mut impl BufRead, most: usize) -> io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    let limit = u64::try_from(most).unwrap_or(u64::MAX).saturating_add(1);
    source.by_ref().take(limit).read_until(b'\n', &mut line)?;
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
    Failed { why: String, prints: String },
}

#[derive(Deserialize)]
struct Heard {
    ok: Option<Ordered>,
    raise: Option<Raise>,
    message: Option<String>,
}

/// Reads one call on stdin. The caller bounds the process between this and [`serve`].
///
/// # Errors
/// A request that is not one line of JSON, or limits outside what a call may have.
pub fn read_call(source: &mut impl BufRead) -> Result<Call, String> {
    let line = read_line(source, LINE)
        .map_err(|error| error.to_string())?
        .ok_or("no call on stdin")?;
    let call: Call = serde_json::from_slice(&line).map_err(|error| error.to_string())?;
    call.limits.validated()?;
    Ok(call)
}

/// Runs `call`, asking `out` and hearing `source`.
///
/// # Errors
/// Only when the host is gone: a program that fails is told to the host.
pub fn serve(call: &Call, source: &mut impl BufRead, out: &mut impl Write) -> Result<(), String> {
    let mut prints = String::new();
    let result = execute(call, source, out, &mut prints)?;
    let said = match result {
        Ok(value) => Said::Done { value, prints },
        Err(why) => Said::Failed {
            why: cut(why),
            prints,
        },
    };
    write(out, &said)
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

fn execute(
    call: &Call,
    source: &mut impl BufRead,
    out: &mut impl Write,
    prints: &mut String,
) -> Result<Result<Value, String>, String> {
    let mut names: Vec<String> = GIVEN.iter().map(ToString::to_string).collect();
    names.push("_args".to_owned());
    let mut inputs: Vec<MontyObject> = GIVEN
        .iter()
        .map(|name| MontyObject::function((*name).to_owned(), None))
        .collect();
    inputs.push(match convert::json_to_monty(&call.args) {
        Ok(args) => args,
        Err(why) => return Ok(Err(why)),
    });
    let program = format!("{}\n{}(**_args)\n", call.source, call.function);
    let run = match MontyRun::new(program, "main.py", names, CompileOptions::default()) {
        Ok(run) => run.with_os_policy(sandbox_policy()),
        Err(error) => return Ok(Err(hint(&error.to_string()))),
    };
    let limits = ResourceLimits {
        max_feed_duration: Some(call.limits.cpu_duration()),
        max_memory: usize::try_from(call.limits.memory_bytes / 2).ok(),
        ..ResourceLimits::default()
    };
    let mut progress = run.start(
        inputs,
        ResourceTracker::new(limits),
        PrintWriter::CollectString(prints, Some(PRINTS)),
    );
    loop {
        let step = match progress {
            Ok(step) => step,
            Err(error) => return Ok(Err(hint(&error.to_string()))),
        };
        progress = match step {
            RunProgress::Complete(value) => {
                return Ok(convert::monty_to_json(&value).map_err(|why| {
                    format!(
                        "{} returned something that cannot be used: {why}",
                        call.function
                    )
                }));
            }
            RunProgress::FunctionCall(asked) => {
                let name = asked.function_name.clone();
                let answer = if name == "now" {
                    ExtFunctionResult::Return(MontyObject::string(call.now.clone()))
                } else {
                    match given(&name, &asked.args) {
                        Err(why) => raise(ExcType::TypeError, why),
                        Ok(ask) => {
                            write(out, &Said::Ask(ask))?;
                            let line = read_line(source, LINE)
                                .map_err(|error| error.to_string())?
                                .ok_or("the host is gone")?;
                            heard(&line)
                        }
                    }
                };
                asked.resume(answer, PrintWriter::CollectString(prints, Some(PRINTS)))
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
                asked.resume(answer, PrintWriter::CollectString(prints, Some(PRINTS)))
            }
            RunProgress::NameLookup(asked) => asked.resume(
                NameLookupResult::Undefined,
                PrintWriter::CollectString(prints, Some(PRINTS)),
            ),
            RunProgress::ResolveFutures(_) => {
                return Ok(Err(
                    "await has nothing to wait for: fetch and tool answer at once".to_owned(),
                ));
            }
        };
    }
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

/// What to do instead, for the refusals of the subset that a Python habit runs into.
fn hint(error: &str) -> String {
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

fn cut(mut text: String) -> String {
    if text.len() > FAILURE {
        let at = text.floor_char_boundary(FAILURE);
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
