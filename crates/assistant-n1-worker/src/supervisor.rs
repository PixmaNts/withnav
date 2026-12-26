//! The parent side: spawn the worker, bound it, kill it, and always reap it.
//!
//! The parent owns two bounds the child cannot give itself: a wall-clock
//! deadline (a child that never returns to a checkpoint still has to die) and a
//! reply ceiling (the child writes to a pipe, and `RLIMIT_FSIZE` does not apply
//! to pipes). Both are enforced while the output is being read, so a flooding
//! child never grows this process's memory.
//!
//! Every path through [`run_command`] waits for the child: a killed child is
//! reaped before the call returns, so nothing is left behind.

use std::{
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use crate::protocol::{ErrorCode, Limits, MAX_REQUEST_BYTES, Reply, Task};

/// Bytes of the worker's stderr kept for diagnostics. Stderr never reaches the
/// reply verbatim beyond this, and never reaches stdout at all.
const STDERR_BYTES: usize = 4_096;

/// How often the parent looks at a child that has not finished yet.
const POLL_INTERVAL: Duration = Duration::from_millis(2);

/// What the parent saw, before it is interpreted as a reply.
#[derive(Debug)]
pub struct Outcome {
    /// The child's pid, for leak checks.
    pub pid: u32,
    /// The first `max_output` bytes of stdout, and nothing after them.
    pub stdout: Vec<u8>,
    /// Every byte the child wrote to stdout, including the ones not kept.
    pub stdout_bytes: usize,
    /// A bounded prefix of stderr, with an ellipsis when it was cut.
    pub stderr: String,
    /// How the child ended, when it was reaped with a status.
    pub exit: Option<ExitStatus>,
    /// The parent killed it because the deadline passed.
    pub timed_out: bool,
    /// The parent killed it because it wrote more than `max_output` bytes.
    pub output_overflow: bool,
    /// Wall time from spawn to reap.
    pub elapsed: Duration,
}

/// Spawns `program` with `input` on stdin, and enforces `deadline` and
/// `max_output` while collecting its output.
///
/// The child runs with an empty environment and `/` as its working directory, so
/// nothing of the caller's configuration leaks into it. Its stdin is closed after
/// `input`, so a reader that expects EOF sees one.
///
/// # Errors
/// Only when the process cannot be spawned at all. A child that crashes, times
/// out or floods stdout is an [`Outcome`], never an error: the parent's job is to
/// survive it.
pub fn run_command(
    program: &Path,
    args: &[&str],
    input: &[u8],
    deadline: Duration,
    max_output: usize,
) -> io::Result<Outcome> {
    let started = Instant::now();
    let mut child = Command::new(program)
        .args(args)
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let pid = child.id();

    let stdin = child.stdin.take().expect("stdin was piped");
    let stdout = child.stdout.take().expect("stdout was piped");
    let stderr = child.stderr.take().expect("stderr was piped");

    let overflow = Arc::new(AtomicBool::new(false));
    let writer = {
        let input = input.to_vec();
        thread::spawn(move || {
            let mut stdin = stdin;
            // A killed child closes the pipe under this write; the broken pipe is
            // the expected outcome there, not a failure worth reporting.
            let _ = stdin.write_all(&input);
            let _ = stdin.flush();
        })
    };
    let reader = {
        let overflow = Arc::clone(&overflow);
        thread::spawn(move || read_capped(stdout, max_output, Some(overflow)))
    };
    let error_reader = thread::spawn(move || read_capped(stderr, STDERR_BYTES, None));

    let (exit, timed_out) = wait_with_deadline(&mut child, deadline, &overflow);

    let _ = writer.join();
    let (stdout, stdout_bytes) = reader.join().unwrap_or_else(|_| (Vec::new(), 0));
    let (stderr, stderr_bytes) = error_reader.join().unwrap_or_else(|_| (Vec::new(), 0));
    let stderr = String::from_utf8_lossy(&stderr).into_owned();

    Ok(Outcome {
        pid,
        stdout,
        stdout_bytes,
        stderr: if stderr_bytes > STDERR_BYTES {
            format!("{stderr}…")
        } else {
            stderr
        },
        exit,
        timed_out,
        output_overflow: overflow.load(Ordering::Relaxed),
        elapsed: started.elapsed(),
    })
}

/// Polls the child until it exits, the deadline passes, or its output overflows.
/// In the last two cases the child is killed *and* reaped here.
fn wait_with_deadline(
    child: &mut Child,
    deadline: Duration,
    overflow: &AtomicBool,
) -> (Option<ExitStatus>, bool) {
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return (Some(status), false),
            Ok(None) => {}
            Err(_) => break,
        }
        if overflow.load(Ordering::Relaxed) || started.elapsed() >= deadline {
            break;
        }
        thread::sleep(POLL_INTERVAL);
    }
    let elapsed = started.elapsed();
    let _ = child.kill();
    // Reaping is unconditional: a killed child still has to be collected, and
    // `wait` is the only call that does that.
    (child.wait().ok(), elapsed >= deadline)
}

/// Reads at most `cap` bytes into memory, counting every byte read.
///
/// Reading continues past `cap` so the child never blocks on a full pipe; when
/// `overflow` is given, the first byte past `cap` sets it, which is what makes
/// the parent kill a flooding child during the read instead of after it.
fn read_capped(
    mut source: impl Read,
    cap: usize,
    overflow: Option<Arc<AtomicBool>>,
) -> (Vec<u8>, usize) {
    let mut kept = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    let mut total = 0usize;
    loop {
        match source.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                total = total.saturating_add(read);
                let room = cap.saturating_sub(kept.len());
                if room > 0 {
                    kept.extend_from_slice(&chunk[..read.min(room)]);
                }
                if total > cap
                    && let Some(flag) = &overflow
                {
                    flag.store(true, Ordering::Relaxed);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    (kept, total)
}

/// Turns an [`Outcome`] into the reply the caller sees.
///
/// A complete, self-consistent reply from the child wins: it is the child's own
/// verdict on the program. Only when nothing usable came back does the death
/// itself decide the code — overflow first, because the bytes are what breached,
/// then the deadline, then the exit status.
#[must_use]
pub fn interpret(outcome: &Outcome) -> Reply {
    if outcome.output_overflow {
        return Reply::fail(
            ErrorCode::OutputLimit,
            format!(
                "reply exceeded the output ceiling: {} bytes written, {} kept",
                outcome.stdout_bytes,
                outcome.stdout.len()
            ),
        );
    }
    if let Some(reply) = parse_reply(&outcome.stdout) {
        return reply;
    }
    if outcome.timed_out {
        return Reply::fail(
            ErrorCode::TimeLimit,
            format!(
                "worker did not answer within its deadline ({:?})",
                outcome.elapsed
            ),
        );
    }
    match outcome.exit {
        Some(status) => classify_exit(status, &outcome.stderr),
        None => Reply::fail(ErrorCode::WorkerCrashed, "worker could not be reaped"),
    }
}

fn parse_reply(bytes: &[u8]) -> Option<Reply> {
    serde_json::from_slice::<Reply>(bytes)
        .ok()
        .filter(is_consistent)
}

/// A reply is usable only if `ok` agrees with which half it carries: a document
/// that says `ok: true` and carries an error would let a caller read the wrong
/// branch.
fn is_consistent(reply: &Reply) -> bool {
    reply.ok == reply.result.is_some() && reply.ok != reply.error.is_some()
}

fn classify_exit(status: ExitStatus, stderr: &str) -> Reply {
    // Only Unix reports a terminating signal: the kernel limits (`RLIMIT_CPU`, `RLIMIT_AS`) end the
    // worker with SIGXCPU or SIGKILL. The worker refuses to run unbounded elsewhere (see
    // `limits::apply`), so there is no signal to classify on other platforms.
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;

        if let Some(signal) = status.signal() {
            let code = match signal {
                libc::SIGXCPU | libc::SIGKILL => ErrorCode::TimeLimit,
                _ => ErrorCode::MemoryLimit,
            };
            return Reply::fail(
                code,
                format!(
                    "worker was killed by signal {signal} without answering{}",
                    details(stderr)
                ),
            );
        }
    }
    if status.code() == Some(monty_types::OOM_EXIT_CODE) {
        return Reply::fail(
            ErrorCode::MemoryLimit,
            "worker reached its memory ceiling and stopped without answering",
        );
    }
    Reply::fail(
        ErrorCode::WorkerCrashed,
        format!(
            "worker produced no reply and exited with {status}{}",
            details(stderr)
        ),
    )
}

fn details(stderr: &str) -> String {
    let stderr = stderr.trim();
    if stderr.is_empty() {
        String::new()
    } else {
        format!(": {stderr}")
    }
}

/// A worker binary, and nothing else: no in-process fallback, no default path.
#[derive(Debug, Clone)]
pub struct Supervisor {
    worker: PathBuf,
}

impl Supervisor {
    /// Owns a path to the worker binary. Resolution is the caller's job: an
    /// absent binary is reported, never replaced by an in-process interpreter.
    #[must_use]
    pub fn new(worker: impl Into<PathBuf>) -> Self {
        Self {
            worker: worker.into(),
        }
    }

    /// The binary this supervisor runs.
    #[must_use]
    pub fn worker(&self) -> &Path {
        &self.worker
    }

    /// Runs one task and returns its reply, or the failure that replaced it.
    ///
    /// # Errors
    /// Only when the worker binary cannot be spawned.
    pub fn run(&self, task: &Task) -> io::Result<Reply> {
        self.run_observed(task).map(|(reply, _)| reply)
    }

    /// Runs one task and returns both the reply and the raw observation, for
    /// callers that need the pid or the bytes as written.
    ///
    /// # Errors
    /// Only when the worker binary cannot be spawned.
    pub fn run_observed(&self, task: &Task) -> io::Result<(Reply, Outcome)> {
        let limits = task.limits;
        let request = serde_json::to_vec(task).map_err(io::Error::other)?;
        let outcome = self.run_request(&request, limits)?;
        let reply = interpret(&outcome);
        Ok((reply, outcome))
    }

    /// Runs a raw request document. Used by the tests to feed documents a
    /// well-formed [`Task`] would never produce.
    ///
    /// # Errors
    /// Only when the worker binary cannot be spawned.
    pub fn run_request(&self, request: &[u8], limits: Limits) -> io::Result<Outcome> {
        let max_output = usize::try_from(limits.output_bytes).unwrap_or(usize::MAX);
        run_command(
            &self.worker,
            &[],
            request,
            limits.wall_deadline(),
            max_output,
        )
    }
}

/// Reads a request document from `source`, refusing anything above
/// [`MAX_REQUEST_BYTES`] instead of growing without bound.
///
/// # Errors
/// I/O failure, or the request exceeding the cap.
pub fn read_request(source: &mut impl Read) -> Result<Vec<u8>, RequestError> {
    let mut kept = Vec::new();
    let mut chunk = [0u8; 8 * 1024];
    loop {
        match source.read(&mut chunk) {
            Ok(0) => return Ok(kept),
            Ok(read) => {
                if kept.len().saturating_add(read) > MAX_REQUEST_BYTES {
                    return Err(RequestError::TooLarge);
                }
                kept.extend_from_slice(&chunk[..read]);
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(RequestError::Io(error)),
        }
    }
}

/// Why a request could not be read.
#[derive(Debug)]
pub enum RequestError {
    /// The document is larger than [`MAX_REQUEST_BYTES`].
    TooLarge,
    /// The stream failed.
    Io(io::Error),
}

/// Parses a request document, or returns the reply the worker should send.
pub fn parse_request(bytes: &[u8]) -> Result<Task, Reply> {
    serde_json::from_slice::<Task>(bytes).map_err(|error| {
        Reply::fail(
            ErrorCode::InvalidTask,
            format!("request is not a task: {error}"),
        )
    })
}

/// Validates the limits of a parsed task: zero would run nothing, and above the
/// documented ceiling the caller is asking for a bound this worker does not offer.
pub fn check_limits(task: &Task) -> Result<Limits, Reply> {
    task.limits
        .validated()
        .map_err(|message| Reply::fail(ErrorCode::InvalidTask, message))
}

/// Reports whether a pid is still visible in the process table. The tests use it
/// to prove the parent reaped its child.
#[must_use]
pub fn process_is_alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    #[test]
    fn a_consistent_reply_is_accepted_and_an_inconsistent_one_is_not() {
        let good = Reply::result(Value::from(1));
        assert!(is_consistent(&good));
        let broken: Reply =
            serde_json::from_str(r#"{"ok":true,"error":{"code":"time_limit","message":"?"}}"#)
                .expect("deserializes");
        assert!(!is_consistent(&broken));
    }

    #[test]
    fn a_null_result_is_a_result_while_an_absent_one_is_not() {
        let null: Reply =
            serde_json::from_str(r#"{"ok":true,"result":null}"#).expect("deserializes");
        assert_eq!(null.result, Some(Value::Null));
        assert!(is_consistent(&null));
        let absent: Reply = serde_json::from_str(r#"{"ok":true}"#).expect("deserializes");
        assert_eq!(absent.result, None);
        assert!(!is_consistent(&absent));
        let encoded = serde_json::to_string(&Reply::result(Value::Null)).unwrap();
        assert_eq!(encoded, r#"{"ok":true,"result":null}"#);
    }

    #[test]
    fn a_missing_worker_is_reported_not_simulated() {
        let supervisor = Supervisor::new("/nonexistent/assistant-n1-worker");
        let outcome = supervisor.run_request(b"{}", Limits::default());
        assert!(
            outcome.is_err(),
            "a missing worker must be an error, not an empty result"
        );
    }

    #[test]
    fn a_request_past_the_cap_is_refused_while_reading() {
        struct Endless;
        impl Read for Endless {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                buffer.fill(b'a');
                Ok(buffer.len())
            }
        }
        assert!(matches!(
            read_request(&mut Endless),
            Err(RequestError::TooLarge)
        ));
    }
}
