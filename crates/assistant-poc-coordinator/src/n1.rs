//! N1, the coordinator's `transform` tool: small Python data-shaping code run on JSON input,
//! in a child process that has no network, sees no file of the machine besides the read-only
//! system tree `/usr`, and works in an empty in-memory directory.
//!
//! An earlier unbounded Python runtime grew to 8 GiB and killed the host session, so every run
//! is bounded by the kernel, never by the code's good will:
//! - `systemd-run --user --scope` puts the run in its own cgroup: `MemoryMax=512M` with no swap,
//!   `TasksMax=64`, and `RuntimeMaxSec` as a backstop to the 10 s timeout below;
//! - bubblewrap (`bwrap --unshare-all`) gives it new user, network, PID, IPC, UTS and cgroup
//!   namespaces: no network interface but a loopback that reaches nothing, no home, no `/etc`,
//!   no `/tmp` of the host; `/work` (the working directory) and `/tmp` are tmpfs, charged to the
//!   cgroup's memory;
//! - after 10 s, on cancellation, or once the run ended, the whole scope is killed with SIGKILL,
//!   so no process it started outlives it.
//!
//! Python's builtins are left as they are: the isolation above is the sandbox, not a filtered
//! interpreter. When `systemd-run`, `bwrap` or `/usr/bin/python3` is missing, or the user
//! manager or user namespaces are unavailable, every run is refused (fail closed).
//!
//! Contract: arguments `{"code": "<Python>", "input": <any JSON>}`. The code reads the input as
//! `data` and must assign `result`, which must be JSON-serializable; the tool returns
//! `{"result": <that JSON>}`. Code is at most 64 KiB, the serialized input and the output 1 MiB
//! each; the error output kept is the last 8 KiB.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// The memory cap of one run, as systemd reads it.
pub const MEMORY_MAX: &str = "512M";
/// The wall-clock limit of one run.
pub const TIMEOUT: Duration = Duration::from_secs(10);
/// The scope's own runtime limit: a backstop should this process die before its timer fires.
const RUNTIME_MAX_SEC: u64 = 15;
/// Processes and threads one run may have.
const TASKS_MAX: u32 = 64;
pub const MAX_CODE: usize = 64 * 1024;
pub const MAX_INPUT: usize = 1024 * 1024;
pub const MAX_OUTPUT: usize = 1024 * 1024;
const MAX_STDERR: usize = 8 * 1024;
/// The interpreter, inside `/usr` so that the sandbox's read-only `/usr` holds it.
const PYTHON: &str = "/usr/bin/python3";
/// The runner's exit status when the code assigned no `result` or a non-JSON one.
const NO_RESULT: i32 = 3;

/// Reads the request from stdin, runs the code with `data`, writes `result` as JSON.
const RUNNER: &str = r#"
import json, sys
request = json.loads(sys.stdin.read())
namespace = {"data": request["input"]}
exec(compile(request["code"], "<transform>", "exec"), namespace)
if "result" not in namespace:
    sys.stderr.write("the code must assign `result`\n")
    sys.exit(3)
try:
    out = json.dumps(namespace["result"], ensure_ascii=False, allow_nan=False)
except (TypeError, ValueError) as error:
    sys.stderr.write("`result` is not JSON: %s\n" % error)
    sys.exit(3)
sys.stdout.write(out)
"#;

/// Why a run gave no result. The messages are what the coordinator's model reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum N1Error {
    /// The sandbox cannot be set up on this machine; nothing ran.
    Unavailable(String),
    /// The arguments are refused before anything runs.
    Refused(String),
    Timeout,
    /// Stopped by the kernel: the memory cap, most likely.
    Killed,
    OutputTooLarge,
    /// The code failed: its error output's tail.
    Failed(String),
}

impl std::fmt::Display for N1Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(why) => write!(f, "N1 sandbox unavailable, nothing ran: {why}"),
            Self::Refused(why) => write!(f, "transform refused: {why}"),
            Self::Timeout => write!(f, "transform stopped after {} s", TIMEOUT.as_secs()),
            Self::Killed => write!(
                f,
                "transform killed, most likely by its {MEMORY_MAX} memory cap"
            ),
            Self::OutputTooLarge => write!(f, "transform output over {MAX_OUTPUT} bytes"),
            Self::Failed(stderr) => write!(f, "transform failed:\n{stderr}"),
        }
    }
}

/// The tools a run needs, found once.
#[derive(Debug, Clone)]
pub struct Sandbox {
    systemd_run: PathBuf,
    systemctl: PathBuf,
    bwrap: PathBuf,
    runtime_dir: String,
    bus: String,
    /// `/bin`, `/lib`, `/lib64`, `/sbin` as this machine has them: symlinks into `/usr` are
    /// recreated, real directories bound read-only.
    root_links: Vec<String>,
}

fn find(name: &str) -> Option<PathBuf> {
    ["/usr/bin", "/bin"]
        .iter()
        .map(|dir| Path::new(dir).join(name))
        .find(|path| path.is_file())
}

#[cfg(unix)]
fn uid() -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata("/proc/self").ok().map(|m| m.uid())
}

/// N1 runs under `systemd-run` and `bwrap`, which only Linux has: `Sandbox::detect` refuses
/// elsewhere, and no user id is needed to say so.
#[cfg(not(unix))]
fn uid() -> Option<u32> {
    None
}

impl Sandbox {
    /// Finds `systemd-run`, `systemctl`, `bwrap` and the interpreter, and the user manager's
    /// bus (`XDG_RUNTIME_DIR` and `DBUS_SESSION_BUS_ADDRESS`, else `/run/user/<uid>`), then runs
    /// `/usr/bin/true` through the whole chain once. Any failure refuses N1.
    pub async fn detect() -> Result<Self, N1Error> {
        let missing = |what: &str| N1Error::Unavailable(format!("{what} not found"));
        let systemd_run = find("systemd-run").ok_or_else(|| missing("systemd-run"))?;
        let systemctl = find("systemctl").ok_or_else(|| missing("systemctl"))?;
        let bwrap = find("bwrap").ok_or_else(|| missing("bwrap (bubblewrap)"))?;
        if !Path::new(PYTHON).is_file() {
            return Err(missing(PYTHON));
        }
        let runtime_dir = std::env::var("XDG_RUNTIME_DIR")
            .ok()
            .filter(|v| !v.is_empty())
            .or_else(|| uid().map(|uid| format!("/run/user/{uid}")))
            .ok_or_else(|| missing("the user runtime directory"))?;
        let bus = std::env::var("DBUS_SESSION_BUS_ADDRESS")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| format!("unix:path={runtime_dir}/bus"));
        let mut root_links = Vec::new();
        for dir in ["/bin", "/lib", "/lib64", "/sbin"] {
            let path = Path::new(dir);
            match std::fs::read_link(path) {
                Ok(target) => root_links.extend([
                    "--symlink".into(),
                    target.display().to_string(),
                    dir.into(),
                ]),
                Err(_) if path.is_dir() => {
                    root_links.extend(["--ro-bind".into(), dir.into(), dir.into()])
                }
                Err(_) => {}
            }
        }
        let sandbox = Self {
            systemd_run,
            systemctl,
            bwrap,
            runtime_dir,
            bus,
            root_links,
        };
        let probe = format!("assistant-n1-probe-{}", unique());
        let mut command = sandbox.command(&probe, "/usr/bin/true", &[]);
        command.stdin(Stdio::null()).stdout(Stdio::null());
        let output = tokio::time::timeout(Duration::from_secs(10), command.output())
            .await
            .map_err(|_| N1Error::Unavailable("the sandbox probe did not finish".into()))?
            .map_err(|e| N1Error::Unavailable(format!("cannot start systemd-run: {e}")))?;
        if !output.status.success() {
            return Err(N1Error::Unavailable(format!(
                "the sandbox probe failed: {}",
                tail(&output.stderr)
            )));
        }
        Ok(sandbox)
    }

    /// `systemd-run` → `bwrap` → `program args`, in scope `unit`, with nothing of this
    /// process's environment but the user manager's address.
    fn command(&self, unit: &str, program: &str, args: &[&str]) -> tokio::process::Command {
        let mut command = tokio::process::Command::new(&self.systemd_run);
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("XDG_RUNTIME_DIR", &self.runtime_dir)
            .env("DBUS_SESSION_BUS_ADDRESS", &self.bus)
            .args(["--user", "--scope", "--quiet", "--collect"])
            .arg(format!("--unit={unit}"))
            .args(["-p", &format!("MemoryMax={MEMORY_MAX}")])
            .args(["-p", "MemorySwapMax=0"])
            .args(["-p", &format!("TasksMax={TASKS_MAX}")])
            .args(["-p", &format!("RuntimeMaxSec={RUNTIME_MAX_SEC}")])
            .arg("--")
            .arg(&self.bwrap)
            .args([
                "--unshare-all",
                "--die-with-parent",
                "--new-session",
                "--ro-bind",
                "/usr",
                "/usr",
            ])
            .args(&self.root_links)
            .args(["--proc", "/proc", "--dev", "/dev"])
            .args(["--tmpfs", "/tmp", "--tmpfs", "/work", "--chdir", "/work"])
            .args(["--clearenv", "--setenv", "PATH", "/usr/bin"])
            .args(["--setenv", "HOME", "/work", "--setenv", "LANG", "C.UTF-8"])
            .arg(program)
            .args(args)
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        command
    }

    /// Runs `code` on `input` in scope `unit` (a unit name not in use, see [`unit_name`]).
    /// Dropping the future kills the scope.
    pub async fn run(&self, unit: &str, code: &str, input: &Value) -> Result<Value, N1Error> {
        if code.len() > MAX_CODE {
            return Err(N1Error::Refused(format!("code over {MAX_CODE} bytes")));
        }
        if input.to_string().len() > MAX_INPUT {
            return Err(N1Error::Refused(format!("input over {MAX_INPUT} bytes")));
        }
        let request = json!({"code": code, "input": input}).to_string();
        let mut command = self.command(unit, PYTHON, &["-I", "-S", "-B", "-c", RUNNER]);
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let _scope = ScopeKill {
            systemctl: self.systemctl.clone(),
            runtime_dir: self.runtime_dir.clone(),
            bus: self.bus.clone(),
            unit: unit.to_owned(),
        };
        let mut child = command
            .spawn()
            .map_err(|e| N1Error::Unavailable(format!("cannot start systemd-run: {e}")))?;
        let mut stdin = child.stdin.take().expect("piped stdin");
        let mut stdout = child.stdout.take().expect("piped stdout");
        let mut stderr = child.stderr.take().expect("piped stderr");
        let run = async {
            let write = async {
                // A run that exits without reading its input closes the pipe: not an error here.
                let _ = stdin.write_all(request.as_bytes()).await;
                drop(stdin);
            };
            // Each pipe is dropped once its bound is read, so a run writing more gets a broken
            // pipe and ends instead of blocking until the timeout.
            let read_out = async move {
                let mut out = Vec::new();
                let read = (&mut stdout)
                    .take(MAX_OUTPUT as u64 + 1)
                    .read_to_end(&mut out)
                    .await;
                drop(stdout);
                read.map(|_| out)
            };
            let read_err = async move {
                let mut err = Vec::new();
                let _ = (&mut stderr).take(1024 * 1024).read_to_end(&mut err).await;
                drop(stderr);
                err
            };
            let ((), out, err) = tokio::join!(write, read_out, read_err);
            (out, err)
        };
        let (out, err) = match tokio::time::timeout(TIMEOUT, run).await {
            Ok(read) => read,
            Err(_) => return Err(N1Error::Timeout),
        };
        let out = out.map_err(|e| N1Error::Failed(e.to_string()))?;
        if out.len() > MAX_OUTPUT {
            return Err(N1Error::OutputTooLarge);
        }
        let status = match tokio::time::timeout(Duration::from_secs(2), child.wait()).await {
            Ok(Ok(status)) => status,
            _ => return Err(N1Error::Timeout),
        };
        if status.success() {
            return serde_json::from_slice(&out)
                .map(|result: Value| json!({ "result": result }))
                .map_err(|_| N1Error::Failed("the output is not JSON".into()));
        }
        #[cfg(unix)]
        if std::os::unix::process::ExitStatusExt::signal(&status).is_some() {
            return Err(N1Error::Killed);
        }
        let stderr = tail(&err);
        match status.code() {
            // 128 + SIGKILL or SIGTERM: what bwrap or systemd-run report for a killed run.
            Some(137 | 143) => Err(N1Error::Killed),
            Some(NO_RESULT) | Some(1) if !stderr.starts_with("bwrap:") => {
                Err(N1Error::Failed(stderr))
            }
            _ => Err(N1Error::Unavailable(stderr)),
        }
    }
}

/// Kills every process of the scope when dropped: after the run, on its timeout, and when the
/// caller stops waiting (a cancelled call). Killing a scope that already ended does nothing.
struct ScopeKill {
    systemctl: PathBuf,
    runtime_dir: String,
    bus: String,
    unit: String,
}

impl Drop for ScopeKill {
    fn drop(&mut self) {
        let spawned = std::process::Command::new(&self.systemctl)
            .env_clear()
            .env("XDG_RUNTIME_DIR", &self.runtime_dir)
            .env("DBUS_SESSION_BUS_ADDRESS", &self.bus)
            .args(["--user", "kill", "--signal=SIGKILL", "--kill-whom=all"])
            .arg(format!("{}.scope", self.unit))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        // `status` waits a few milliseconds; a drop may run on the runtime's thread, which is
        // acceptable for a call that only reaches the user manager.
        let _ = spawned;
    }
}

fn tail(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim_end();
    if text.len() <= MAX_STDERR {
        return text.to_owned();
    }
    let mut start = text.len() - MAX_STDERR;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    format!("…{}", &text[start..])
}

fn unique() -> String {
    let mut bytes = [0u8; 8];
    // The name only has to be unused; a failed read still gives the time-based part.
    let _ = getrandom_fill(&mut bytes);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!(
        "{}-{nanos:x}-{}",
        std::process::id(),
        bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
    )
}

fn getrandom_fill(bytes: &mut [u8]) -> std::io::Result<()> {
    use std::io::Read;
    std::fs::File::open("/dev/urandom")?.read_exact(bytes)
}

/// A scope name not in use, under `prefix`.
pub fn unit_name(prefix: &str) -> String {
    format!("{prefix}-{}", unique())
}

/// The scope prefix of a production run.
pub const UNIT_PREFIX: &str = "assistant-n1";

/// The MCP server id under which the coordinator declares N1, and its one tool.
pub const SERVER: &str = "n1";
pub const TOOL: &str = "transform";

/// N1 as a stdio MCP server, the process the coordinator's MCP manager starts. The sandbox is
/// detected once; when it is unavailable the tool is still listed and every call answers why
/// nothing ran.
#[derive(Clone)]
struct N1Server {
    sandbox: std::sync::Arc<Result<Sandbox, N1Error>>,
    unit_prefix: std::sync::Arc<str>,
}

impl rmcp::ServerHandler for N1Server {
    fn get_info(&self) -> rmcp::model::ServerConfig {
        rmcp::model::ServerConfig::new(
            rmcp::model::ServerCapabilities::builder()
                .enable_tools()
                .build(),
        )
    }

    async fn list_tools(
        &self,
        _request: Option<rmcp::model::PaginatedRequestParams>,
        _context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::ListToolsResult, rmcp::ErrorData> {
        let Value::Object(schema) = json!({
            "type": "object",
            "properties": {
                "code": {"type": "string", "maxLength": MAX_CODE,
                    "description": "Python 3 lisant `data` et affectant `result` (JSON)."},
                "input": {"description": "Les données JSON, lues par le code sous le nom `data`."},
            },
            "required": ["code", "input"],
            "additionalProperties": false,
        }) else {
            unreachable!("a JSON object literal")
        };
        let description = format!(
            "Met en forme des données JSON avec un court code Python : le code lit `data` et \
             affecte `result`. Exécuté sans réseau, sans accès aux fichiers, avec {MEMORY_MAX} \
             de mémoire et {} s au plus.",
            TIMEOUT.as_secs()
        );
        Ok(rmcp::model::ListToolsResult::with_all_items(vec![
            rmcp::model::Tool::new(TOOL, description, std::sync::Arc::new(schema)),
        ]))
    }

    async fn call_tool(
        &self,
        request: rmcp::model::CallToolRequestParams,
        context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::CallToolResponse, rmcp::ErrorData> {
        use rmcp::model::CallToolResult;
        let failure = |error: N1Error| {
            CallToolResult::structured_error(json!({"error": error.to_string()})).into()
        };
        if request.name != TOOL {
            return Ok(failure(N1Error::Refused("unknown tool".into())));
        }
        let sandbox = match &*self.sandbox {
            Ok(sandbox) => sandbox,
            Err(error) => return Ok(failure(error.clone())),
        };
        let args = request.arguments.unwrap_or_default();
        let (Some(code), Some(input)) =
            (args.get("code").and_then(Value::as_str), args.get("input"))
        else {
            return Ok(failure(N1Error::Refused(
                "{\"code\": \"…\", \"input\": …} expected".into(),
            )));
        };
        let unit = unit_name(&self.unit_prefix);
        // A cancelled call drops the run, which kills its scope.
        let outcome = tokio::select! {
            outcome = sandbox.run(&unit, code, input) => outcome,
            () = context.ct.cancelled() => Err(N1Error::Refused("cancelled".into())),
        };
        Ok(match outcome {
            Ok(result) => CallToolResult::structured(result).into(),
            Err(error) => failure(error),
        })
    }
}

/// Serves N1 on stdin/stdout until the client closes them. `unit_prefix` names the scopes
/// ([`UNIT_PREFIX`] in production).
pub async fn serve_stdio(unit_prefix: &str) -> anyhow::Result<()> {
    use rmcp::ServiceExt;
    let server = N1Server {
        sandbox: std::sync::Arc::new(Sandbox::detect().await),
        unit_prefix: std::sync::Arc::from(unit_prefix),
    };
    let running = server.serve(rmcp::transport::stdio()).await?;
    running.waiting().await?;
    Ok(())
}
