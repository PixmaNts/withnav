//! Ignore-aware bounded grep. Sensitive exclusions are applied before opening files.
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::json;
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

use super::{DEFAULT_MAX_OUTPUT_BYTES, ToolResult};
use crate::error::ToolError;
use crate::permission::floor::{SENSITIVE_NAMES, sensitive_read};

const DEADLINE: Duration = Duration::from_secs(5);
const MAX_ENTRIES: usize = 100_000;
const MAX_DEPTH: usize = 32;
const MAX_FILE_BYTES: u64 = 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 16 * 1024 * 1024;
const MAX_MATCHES: usize = 1000;

#[derive(Clone, Copy)]
struct Limits {
    entries: usize,
    depth: usize,
    file_bytes: u64,
    total_bytes: u64,
    matches: usize,
    duration: Duration,
    /// The root itself is trusted (yolo): only what is below it is filtered.
    trusted_root: bool,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            entries: MAX_ENTRIES,
            depth: MAX_DEPTH,
            file_bytes: MAX_FILE_BYTES,
            total_bytes: MAX_TOTAL_BYTES,
            matches: MAX_MATCHES,
            duration: DEADLINE,
            trusted_root: false,
        }
    }
}

fn result(
    mut text: String,
    engine: &str,
    skipped: usize,
    partial: Option<&str>,
    visited: usize,
) -> ToolResult {
    if skipped > 0 {
        text.push_str(&format!(
            "\n{skipped} sensitive files skipped; read them individually, each read is reviewed"
        ));
    }
    if let Some(reason) = partial {
        text.push_str(&format!("\n[partial results: {reason}]"));
    }
    ToolResult::bounded_ok(&text, DEFAULT_MAX_OUTPUT_BYTES).with_metadata(
        json!({"engine":engine,"sensitive_skipped":skipped,"partial":partial,"visited":visited}),
    )
}

pub(super) fn rg_command(pattern: &str, root: &Path) -> tokio::process::Command {
    rg_command_with_hidden(pattern, root, false)
}

/// A search program needs nothing of the host's environment but its path, home, temporary folder
/// and locale: the rest can hold the host's keys.
fn searcher(program: &str) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(program);
    command.env_clear().envs(crate::mcp::config::base_env());
    command
}

fn rg_command_with_hidden(pattern: &str, root: &Path, hidden: bool) -> tokio::process::Command {
    let mut command = searcher("rg");
    command
        .kill_on_drop(true)
        .arg("--no-config")
        .arg("--line-number")
        .arg("--no-heading")
        .arg("--color=never");
    if hidden {
        command.arg("--hidden");
    }
    for name in SENSITIVE_NAMES {
        command.arg("--iglob").arg(format!("!**/{name}"));
        command.arg("--iglob").arg(format!("!**/{name}/**"));
    }
    command.arg("--iglob").arg(format!(
        "!**/{}",
        crate::permission::floor::OWNER_RECORD_SUFFIX.join("/")
    ));
    command.arg("--regexp").arg(pattern).arg("--").arg(root);
    command
}

fn rg_available() -> bool {
    #[cfg(windows)]
    let executable = "rg.exe";
    #[cfg(unix)]
    let executable = "rg";
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(executable).is_file()))
}

pub(super) async fn search(
    pattern: String,
    root: PathBuf,
    cancel: CancellationToken,
    trusted_root: bool,
) -> Result<ToolResult, ToolError> {
    search_with(Engine::Auto, pattern, root, cancel, trusted_root).await
}

#[derive(Clone, Copy)]
pub(super) enum Engine {
    Auto,
    #[cfg(test)]
    Rg,
    #[cfg(test)]
    Builtin,
}

pub(super) async fn search_with(
    engine: Engine,
    pattern: String,
    root: PathBuf,
    cancel: CancellationToken,
    trusted_root: bool,
) -> Result<ToolResult, ToolError> {
    let sensitive_root = sensitive_read(&root);
    if sensitive_root && !trusted_root {
        return Ok(result(String::new(), "builtin", 1, None, 0));
    }
    let use_rg = match engine {
        // rg's exclusions match whole paths, so a trusted sensitive root walks.
        Engine::Auto => rg_available() && !sensitive_root,
        #[cfg(test)]
        Engine::Rg => true,
        #[cfg(test)]
        Engine::Builtin => false,
    };
    if use_rg {
        rg_search(&pattern, &root, &cancel).await
    } else {
        builtin(
            pattern,
            root,
            cancel,
            Limits {
                trusted_root,
                ..Limits::default()
            },
        )
        .await
    }
}

fn compile_pattern(pattern: &str) -> Result<regex::Regex, ToolError> {
    regex::Regex::new(pattern).map_err(|error| ToolError::Denied {
        code: "invalid_regex".into(),
        message: error.to_string(),
    })
}

async fn rg_search(
    pattern: &str,
    root: &Path,
    cancel: &CancellationToken,
) -> Result<ToolResult, ToolError> {
    let mut command = rg_command(pattern, root);
    rg_search_command(pattern, root, cancel, &mut command).await
}

async fn rg_search_command(
    pattern: &str,
    root: &Path,
    cancel: &CancellationToken,
    command: &mut tokio::process::Command,
) -> Result<ToolResult, ToolError> {
    rg_search_command_with_hook(pattern, root, cancel, command, std::sync::Arc::new(|| {})).await
}

async fn rg_search_command_with_hook(
    pattern: &str,
    root: &Path,
    cancel: &CancellationToken,
    command: &mut tokio::process::Command,
    count_hook: std::sync::Arc<dyn Fn() + Send + Sync>,
) -> Result<ToolResult, ToolError> {
    compile_pattern(pattern)?;
    // The count walks the tree independently of the search, so start it now and wait for both
    // together at the end: the caller waits for the longer of the two instead of their sum. It
    // keeps one thread: past its entry limit, several count another part of the tree at each call
    // (25 to 76 sensitive files for one search repeated 9 times, 2026-12-26), so the same search
    // would read as a new result, and beside rg they save no time.
    let pending = start_count(root, cancel, Limits::default(), count_hook);
    command
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = command.spawn()?;
    let deadline = tokio::time::Instant::now() + DEADLINE;
    let mut stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let errors = tokio::spawn(async move {
        let mut bytes = Vec::new();
        stderr
            .take(4096)
            .read_to_end(&mut bytes)
            .await
            .map(|_| bytes)
    });
    let mut bytes = Vec::new();
    let mut bounded_stdout = (&mut stdout).take((DEFAULT_MAX_OUTPUT_BYTES + 1) as u64);
    let read = tokio::select! {
        biased;
        _ = cancel.cancelled() => None,
        read = tokio::time::timeout_at(deadline, bounded_stdout.read_to_end(&mut bytes)) => Some(read),
    };
    let mut partial = if read.is_none() {
        Some("cancelled")
    } else if matches!(read, Some(Err(_))) {
        Some("timeout")
    } else if bytes.len() > DEFAULT_MAX_OUTPUT_BYTES {
        Some("output limit")
    } else {
        None
    };
    if partial.is_some() {
        child.kill().await?;
    }
    let status = tokio::select! {
        biased;
        _ = cancel.cancelled() => { child.kill().await?; errors.abort(); return Ok(ToolResult::interrupted()); },
        status = tokio::time::timeout_at(deadline, child.wait()) => match status {
            Ok(status) => status?,
            Err(_) => { child.kill().await?; errors.abort(); return Ok(result(String::from_utf8_lossy(&bytes).into_owned(), "rg", 0, Some("timeout"), 0)); },
        }
    };
    let stderr = errors
        .await
        .map_err(|error| ToolError::Io(std::io::Error::other(error)))??;
    if partial == Some("cancelled") {
        return Ok(ToolResult::interrupted());
    }
    if let Some(Ok(Err(error))) = read {
        return Err(ToolError::Io(error));
    }
    if !status.success() && status.code() != Some(1) && partial.is_none() {
        return Ok(ToolResult::error(
            "grep_failed",
            String::from_utf8_lossy(&stderr),
        ));
    }
    // Defense in depth only: rg exclusions above prevented sensitive opens.
    let decoded = String::from_utf8_lossy(&bytes);
    let mut matches: Vec<_> = decoded
        .lines()
        .filter(|line| {
            line.split_once(':')
                .is_none_or(|(path, _)| !sensitive_read(Path::new(path)))
        })
        .take(MAX_MATCHES + 1)
        .collect();
    if matches.len() > MAX_MATCHES {
        partial = Some("match limit");
    }
    matches.truncate(MAX_MATCHES);
    let text = matches.join("\n");
    finish_count(pending, text, partial, cancel).await
}

#[cfg(test)]
async fn count_after_rg(
    text: String,
    partial: Option<&str>,
    root: PathBuf,
    cancel: &CancellationToken,
    limits: Limits,
) -> Result<ToolResult, ToolError> {
    count_after_rg_with(
        text,
        partial,
        root,
        cancel,
        limits,
        std::sync::Arc::new(|| {}),
    )
    .await
}

/// A sensitive-file count walking in its own blocking task; dropping it cancels the walk.
struct PendingCount {
    _guard: tokio_util::sync::DropGuard,
    task: tokio::task::JoinHandle<(usize, bool, usize)>,
    limits: Limits,
}

fn start_count(
    root: &Path,
    cancel: &CancellationToken,
    limits: Limits,
    hook: std::sync::Arc<dyn Fn() + Send + Sync>,
) -> PendingCount {
    let token = cancel.child_token();
    let guard = token.clone().drop_guard();
    let root = root.to_path_buf();
    let task = tokio::task::spawn_blocking(move || {
        count_sensitive_with(&root, &token, limits, hook.as_ref())
    });
    PendingCount {
        _guard: guard,
        task,
        limits,
    }
}

async fn finish_count(
    pending: PendingCount,
    text: String,
    partial: Option<&str>,
    cancel: &CancellationToken,
) -> Result<ToolResult, ToolError> {
    let PendingCount {
        _guard,
        mut task,
        limits,
    } = pending;
    let count = tokio::select! { biased;
        _ = cancel.cancelled() => return Ok(ToolResult::interrupted()),
        counted = tokio::time::timeout(limits.duration + Duration::from_millis(500), &mut task) => counted,
    };
    let (skipped, complete, visited) = match count {
        Ok(Ok(count)) => count,
        _ => (0, false, 0),
    };
    if cancel.is_cancelled() {
        return Ok(ToolResult::interrupted());
    }
    let mut result = result(text, "rg", skipped, partial, visited);
    result.metadata["count_complete"] = json!(complete);
    if !complete {
        result.output.push_str("\n[sensitive count incomplete]");
    }
    Ok(result)
}

#[cfg(test)]
async fn count_after_rg_with(
    text: String,
    partial: Option<&str>,
    root: PathBuf,
    cancel: &CancellationToken,
    limits: Limits,
    hook: std::sync::Arc<dyn Fn() + Send + Sync>,
) -> Result<ToolResult, ToolError> {
    let pending = start_count(&root, cancel, limits, hook);
    finish_count(pending, text, partial, cancel).await
}

fn builder(root: &Path, hidden: bool, depth: usize) -> ignore::WalkBuilder {
    let mut builder = ignore::WalkBuilder::new(root);
    builder
        .hidden(hidden)
        .max_depth(Some(depth))
        .follow_links(false)
        .threads(1);
    builder.add_custom_ignore_filename(".rgignore");
    builder
}

fn count_sensitive_with(
    root: &Path,
    cancel: &CancellationToken,
    limits: Limits,
    hook: &(dyn Fn() + Sync),
) -> (usize, bool, usize) {
    use ignore::WalkState::{Continue, Quit, Skip};
    let started = Instant::now();
    let state = Mutex::new((0, true, 0));
    builder(root, false, limits.depth).build_parallel().run(|| {
        Box::new(|entry| {
            let mut state = state.lock().expect("count state");
            let (skipped, complete, visited) = &mut *state;
            hook();
            if cancel.is_cancelled()
                || started.elapsed() >= limits.duration
                || *visited >= limits.entries
            {
                *complete = false;
                return Quit;
            }
            *visited += 1;
            let Ok(entry) = entry else {
                return Continue;
            };
            if sensitive_read(entry.path()) {
                *skipped += 1;
                return Skip;
            }
            // See hidden sensitive names without descending into hidden trees rg excludes.
            if entry.depth() > 0 && entry.file_name().to_string_lossy().starts_with('.') {
                return Skip;
            }
            if entry.depth() == limits.depth && entry.file_type().is_some_and(|kind| kind.is_dir())
            {
                *complete = false;
            }
            Continue
        })
    });
    state.into_inner().expect("count state")
}

async fn builtin(
    pattern: String,
    root: PathBuf,
    cancel: CancellationToken,
    limits: Limits,
) -> Result<ToolResult, ToolError> {
    let worker_cancel = cancel.child_token();
    let _guard = worker_cancel.clone().drop_guard();
    let token = worker_cancel.clone();
    let worker = tokio::task::spawn_blocking(move || walk(&pattern, &root, &token, limits));
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Ok(ToolResult::interrupted()),
        timed = tokio::time::timeout(limits.duration + Duration::from_millis(500), worker) => match timed {
            Ok(joined) => joined.map_err(|error| ToolError::Io(std::io::Error::other(error)))?,
            Err(_) => Ok(result(String::new(), "builtin", 0, Some("timeout"), 0)),
        }
    }
}

fn walk(
    pattern: &str,
    root: &Path,
    cancel: &CancellationToken,
    limits: Limits,
) -> Result<ToolResult, ToolError> {
    walk_with(pattern, root, cancel, limits, &|| {}, &|_| {})
}

fn walk_with(
    pattern: &str,
    root: &Path,
    cancel: &CancellationToken,
    limits: Limits,
    visit_hook: &(dyn Fn() + Sync),
    read_hook: &(dyn Fn(&Path) + Sync),
) -> Result<ToolResult, ToolError> {
    if cancel.is_cancelled() {
        return Ok(ToolResult::interrupted());
    }
    let regex = compile_pattern(pattern)?;
    let started = Instant::now();
    // A visitor can Quit the walker itself; a filter cannot stop a next() that
    // keeps consuming rejected sensitive entries. One worker keeps budgets exact.
    use ignore::WalkState::{Continue, Quit, Skip};
    let state = Mutex::new((String::new(), 0usize, 0u64, 0usize, 0usize, None));
    builder(root, true, limits.depth).build_parallel().run(|| {
        Box::new(|entry| {
            visit_hook();
            let mut state = state.lock().expect("grep state");
            let (text, visited, bytes_read, matches, skipped, partial) = &mut *state;
            if cancel.is_cancelled() {
                return Quit;
            }
            if started.elapsed() >= limits.duration {
                *partial = Some("timeout");
                return Quit;
            }
            if *visited >= limits.entries {
                *partial = Some("entry limit");
                return Quit;
            }
            *visited += 1;
            let Ok(entry) = entry else {
                return Continue;
            };
            let below_root = if limits.trusted_root {
                entry.path().strip_prefix(root).unwrap_or(entry.path())
            } else {
                entry.path()
            };
            if sensitive_read(below_root) {
                *skipped += 1;
                return Skip;
            }
            if entry.depth() == limits.depth && entry.file_type().is_some_and(|kind| kind.is_dir())
            {
                *partial = Some("depth limit");
            }
            if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                return Continue;
            }
            let Ok(metadata) = entry.metadata() else {
                return Continue;
            };
            if metadata.len() > limits.file_bytes {
                *partial = Some("file size limit");
                return Continue;
            }
            let remaining = limits.total_bytes.saturating_sub(*bytes_read);
            if remaining == 0 || metadata.len() > remaining {
                *partial = Some("total byte limit");
                return Quit;
            }
            read_hook(entry.path());
            let Ok(file) = std::fs::File::open(entry.path()) else {
                return Continue;
            };
            let cap = limits.file_bytes.min(remaining);
            let mut bytes = Vec::new();
            let read = file.take(cap).read_to_end(&mut bytes);
            *bytes_read += bytes.len() as u64;
            // At the cap, conservatively report partial rather than read another
            // probe byte outside the total budget. Error reads are charged too.
            if bytes.len() as u64 == cap {
                *partial = Some(if cap == remaining {
                    "total byte limit"
                } else {
                    "file size limit"
                });
                return if cap == remaining { Quit } else { Continue };
            }
            if read.is_err() {
                return Continue;
            }
            for (line, content) in String::from_utf8_lossy(&bytes).lines().enumerate() {
                if cancel.is_cancelled() {
                    return Quit;
                }
                if started.elapsed() >= limits.duration {
                    *partial = Some("timeout");
                    return Quit;
                }
                if regex.is_match(content) {
                    text.push_str(&format!(
                        "{}:{}:{}\n",
                        entry.path().display(),
                        line + 1,
                        content
                    ));
                    *matches += 1;
                    if *matches >= limits.matches {
                        *partial = Some("match limit");
                        return Quit;
                    }
                    if text.len() >= DEFAULT_MAX_OUTPUT_BYTES {
                        *partial = Some("output limit");
                        return Quit;
                    }
                }
            }
            Continue
        })
    });
    if cancel.is_cancelled() {
        return Ok(ToolResult::interrupted());
    }
    let (text, visited, bytes_read, _, skipped, partial) = state.into_inner().expect("grep state");
    let mut result = result(text, "builtin", skipped, partial, visited);
    result.metadata["bytes_read"] = json!(bytes_read);
    Ok(result)
}

#[cfg(test)]
pub(super) fn builtin_sync(pattern: &str, root: &Path) -> Result<ToolResult, ToolError> {
    walk(pattern, root, &CancellationToken::new(), Limits::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Given the test process's environment, which holds CARGO_MANIFEST_DIR
    // When a search program is started
    // Then it gets the path and not that variable
    #[tokio::test]
    #[cfg(unix)]
    async fn a_search_program_is_not_given_the_hosts_environment() {
        let output = searcher("env").output().await.unwrap();
        let env = String::from_utf8_lossy(&output.stdout);
        assert!(env.lines().any(|line| line.starts_with("PATH=")), "{env}");
        assert!(!env.contains("CARGO_MANIFEST_DIR="), "handed over");
    }

    #[tokio::test]
    async fn invalid_regex_is_denied_by_both_engines() {
        let tmp = tempfile::tempdir().unwrap();
        for engine in [Engine::Rg, Engine::Builtin] {
            let error = search_with(
                engine,
                "(".into(),
                tmp.path().to_path_buf(),
                CancellationToken::new(),
                false,
            )
            .await
            .unwrap_err();
            assert!(matches!(error, ToolError::Denied { code, .. } if code == "invalid_regex"));
        }
    }
    #[tokio::test]
    async fn rg_match_limit_reports_partial_instead_of_silently_dropping_extra_match() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("short"), "x\n".repeat(MAX_MATCHES + 1)).unwrap();
        // Relative output keeps the byte cap independent of the temporary root length.
        let mut command = rg_command("x", Path::new("short"));
        command.current_dir(tmp.path());
        let result = rg_search_command("x", tmp.path(), &CancellationToken::new(), &mut command)
            .await
            .unwrap();
        assert_eq!(result.metadata["partial"], "match limit");
        assert!(result.output.contains("partial results: match limit"));
        assert_eq!(
            result
                .output
                .lines()
                .filter(|line| line.ends_with(":x"))
                .count(),
            MAX_MATCHES
        );
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn sensitive_count_runs_while_the_search_is_still_running() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("f.txt"), "x\n").unwrap();
        let gate = tmp.path().join("gate");
        let script = format!(
            "echo f.txt:1:x; while [ ! -f '{}' ]; do sleep 0.05; done",
            gate.display()
        );
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let tx = std::sync::Mutex::new(Some(tx));
        let hook: std::sync::Arc<dyn Fn() + Send + Sync> = std::sync::Arc::new(move || {
            if let Some(tx) = tx.lock().unwrap().take() {
                let _ = tx.send(());
            }
        });
        let root = tmp.path().to_path_buf();
        let cancel = CancellationToken::new();
        let search = tokio::spawn(async move {
            let mut command = tokio::process::Command::new("sh");
            command.kill_on_drop(true).arg("-c").arg(script);
            rg_search_command_with_hook("x", &root, &cancel, &mut command, hook).await
        });
        tokio::time::timeout(Duration::from_secs(5), rx)
            .await
            .expect("the count did not start before the search finished")
            .expect("count hook channel closed");
        std::fs::write(&gate, "go").unwrap();
        let result = search.await.unwrap().unwrap();
        assert!(result.output.contains("f.txt:1:x"), "{:?}", result.output);
    }

    // Given a tree larger than the count's entry limit, with a sensitive file in each directory
    // When the same count runs again and again
    // Then it reports the same numbers each time
    #[test]
    fn a_count_cut_at_its_entry_limit_is_the_same_at_each_call() {
        let tmp = tempfile::tempdir().unwrap();
        for dir in 0..40 {
            let dir = tmp.path().join(format!("d{dir}"));
            std::fs::create_dir(&dir).unwrap();
            for file in 0..6 {
                std::fs::write(dir.join(format!("{file}.txt")), "").unwrap();
            }
            std::fs::write(dir.join("a.key"), "").unwrap();
        }
        let limits = Limits {
            entries: 120,
            ..Default::default()
        };
        let count = || count_sensitive_with(tmp.path(), &CancellationToken::new(), limits, &|| {});
        let first = count();
        assert!(!first.1, "the limit cut the count");
        for _ in 0..50 {
            assert_eq!(count(), first);
        }
    }

    #[tokio::test]
    async fn sensitive_count_cancellation_interrupts_and_hidden_tree_is_not_descended() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join(".git")).unwrap();
        for i in 0..500 {
            std::fs::write(tmp.path().join(format!(".git/{i}.key")), "secret").unwrap();
        }
        std::fs::write(tmp.path().join(".env"), "secret").unwrap();
        let (_, complete, visited) = count_sensitive_with(
            tmp.path(),
            &CancellationToken::new(),
            Limits::default(),
            &|| {},
        );
        assert!(complete);
        assert!(visited < 10, "visited {visited}");
        let cancel = CancellationToken::new();
        let hook_cancel = cancel.clone();
        let result = count_after_rg_with(
            "ordinary".into(),
            None,
            tmp.path().into(),
            &cancel,
            Limits::default(),
            std::sync::Arc::new(move || hook_cancel.cancel()),
        )
        .await
        .unwrap();
        assert_eq!(result.status, super::super::ToolStatus::Interrupted);
        let result = count_after_rg(
            "ordinary".into(),
            None,
            tmp.path().into(),
            &CancellationToken::new(),
            Limits {
                duration: Duration::ZERO,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(result.metadata["count_complete"], false);
        assert!(result.output.contains("count incomplete"));
    }

    #[test]
    fn filtered_entries_share_limits_cancellation_and_growing_reads_charge_actual_bytes() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let tmp = tempfile::tempdir().unwrap();
        for i in 0..100 {
            std::fs::write(tmp.path().join(format!("{i}.key")), "secret").unwrap();
        }
        let result = walk(
            ".",
            tmp.path(),
            &CancellationToken::new(),
            Limits {
                entries: 5,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(result.metadata["partial"], "entry limit");
        assert_eq!(result.metadata["visited"], 5);
        let calls = AtomicUsize::new(0);
        let cancel = CancellationToken::new();
        let result = walk_with(
            ".",
            tmp.path(),
            &cancel,
            Limits::default(),
            &|| {
                if calls.fetch_add(1, Ordering::SeqCst) == 2 {
                    cancel.cancel();
                }
            },
            &|_| {},
        )
        .unwrap();
        assert_eq!(result.status, super::super::ToolStatus::Interrupted);
        assert!(calls.load(Ordering::SeqCst) < 10);
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("grow"), "x").unwrap();
        let result = walk_with(
            "x",
            tmp.path(),
            &CancellationToken::new(),
            Limits {
                total_bytes: 8,
                file_bytes: 16,
                ..Default::default()
            },
            &|| {},
            &|path| {
                std::fs::write(path, "x".repeat(100)).unwrap();
            },
        )
        .unwrap();
        assert_eq!(result.metadata["bytes_read"], 8);
        assert_eq!(result.metadata["partial"], "total byte limit");
        assert!(!result.output.contains(":1:"));
    }
    #[tokio::test]
    #[ignore = "manual real-worktree timing"]
    async fn real_worktree_directory_grep_timing() {
        use crate::tools::Tool;
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let cx = crate::tools::ToolContext {
            secrets: None,
            workspace: root.clone(),
            writable_roots: vec![root.clone()],
            readable_roots: vec![],
            binding: None,
        };
        let started = Instant::now();
        let result = crate::tools::native::GrepTool
            .call(
                json!({"path":root,"pattern":"session"}),
                CancellationToken::new(),
                &cx,
            )
            .await
            .unwrap();
        println!(
            "directory grep tool: {} ms; engine {}; output {} bytes",
            started.elapsed().as_millis(),
            result.metadata["engine"],
            result.output.len()
        );
        assert_eq!(result.status, crate::tools::ToolStatus::Ok);
        assert_eq!(result.metadata["engine"], "rg");
        let output = tokio::process::Command::new("rg")
            .arg("--debug")
            .arg("--files")
            .arg(&root)
            .output()
            .await
            .unwrap();
        let debug = String::from_utf8_lossy(&output.stderr);
        assert!(
            debug
                .lines()
                .any(|line| line.contains("target") && line.contains("ignoring")),
            "target ignore evidence missing"
        );
        assert!(
            !String::from_utf8_lossy(&output.stdout)
                .lines()
                .any(|line| line.starts_with(root.join("target").to_string_lossy().as_ref()))
        );
        println!("target/ excluded by rg ignore rules before traversal");
    }
    fn fixture() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join(".git")).unwrap();
        std::fs::write(
            tmp.path().join(".gitignore"),
            "target/\nignored.txt\n*.log\n!keep.log\n",
        )
        .unwrap();
        std::fs::write(tmp.path().join(".ignore"), "other.txt\n").unwrap();
        std::fs::write(tmp.path().join(".rgignore"), "rg-only.txt\n").unwrap();
        for name in [
            "ordinary.txt",
            "ignored.txt",
            "drop.log",
            "keep.log",
            ".hidden",
            "other.txt",
            "rg-only.txt",
        ] {
            std::fs::write(tmp.path().join(name), "needle").unwrap();
        }
        std::fs::create_dir(tmp.path().join("target")).unwrap();
        for i in 0..1000 {
            std::fs::write(tmp.path().join(format!("target/{i}.txt")), "needle").unwrap();
        }
        tmp
    }

    #[tokio::test]
    async fn rg_and_fallback_preserve_ignore_negation_hidden_and_skip_large_target_tree() {
        let tmp = fixture();
        for result in [
            rg_search("needle", tmp.path(), &CancellationToken::new())
                .await
                .unwrap(),
            builtin_sync("needle", tmp.path()).unwrap(),
        ] {
            assert!(result.output.contains("ordinary.txt"));
            assert!(result.output.contains("keep.log"));
            for name in [
                "target/",
                "ignored.txt",
                "drop.log",
                ".hidden",
                "other.txt",
                "rg-only.txt",
            ] {
                assert!(!result.output.contains(name), "{result:?}");
            }
            assert!(result.metadata["visited"].as_u64().unwrap() < 20);
        }
    }

    #[tokio::test]
    async fn every_sensitive_rule_generates_rg_exclusions_before_unreadable_files_are_opened() {
        #[cfg(unix)]
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("ordinary"), "needle").unwrap();
        for rule in SENSITIVE_NAMES {
            let name = rule.replace('*', "example");
            assert!(sensitive_read(Path::new(&name)), "{rule}");
            let file = tmp.path().join(&name);
            std::fs::write(&file, "needle").unwrap();
            #[cfg(unix)]
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o0)).unwrap();
        }
        for name in [
            "AuTh.JsOn",
            "nested/.SsH/private",
            "nested/GcLoUd/token",
            "odd[bracket].key",
        ] {
            let file = tmp.path().join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, "needle").unwrap();
            #[cfg(unix)]
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o0)).unwrap();
        }
        let mut command = rg_command_with_hidden("needle", tmp.path(), true);
        let args: Vec<_> = command
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        for rule in SENSITIVE_NAMES {
            assert!(args.contains(&format!("!**/{rule}")));
            assert!(args.contains(&format!("!**/{rule}/**")));
        }
        let output = command.output().await.unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.stderr.is_empty());
        let text = String::from_utf8_lossy(&output.stdout);
        assert_eq!(text.lines().count(), 1);
        assert!(text.contains("ordinary"));
    }

    // Given a data directory inside the workspace, holding the server's record with its token
    // When the workspace is searched, by ripgrep or by the fallback walker
    // Then the record never appears, while an unrelated owner.json still does
    #[tokio::test]
    async fn a_search_never_returns_the_server_record() {
        let tmp = tempfile::tempdir().unwrap();
        let record = tmp.path().join("data/withnav/server/owner.json");
        std::fs::create_dir_all(record.parent().unwrap()).unwrap();
        std::fs::write(&record, r#"{"token":"needle-token"}"#).unwrap();
        std::fs::write(tmp.path().join("owner.json"), "needle-unrelated").unwrap();
        assert!(sensitive_read(&record));
        assert!(!sensitive_read(&tmp.path().join("owner.json")));
        let output = rg_command_with_hidden("needle", tmp.path(), true)
            .output()
            .await
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(!text.contains("needle-token"), "{text}");
        assert!(text.contains("needle-unrelated"), "{text}");
        let walked = walk(
            "needle",
            tmp.path(),
            &CancellationToken::new(),
            Limits::default(),
        )
        .unwrap();
        assert!(!walked.output.contains("needle-token"), "{walked:?}");
    }

    #[tokio::test]
    async fn fallback_cancellation_size_depth_match_entry_total_byte_and_timeout_bounds() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("big"), "needle".repeat(100)).unwrap();
        let result = walk(
            "needle",
            tmp.path(),
            &CancellationToken::new(),
            Limits {
                file_bytes: 10,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(result.metadata["partial"], "file size limit");
        assert!(!result.output.contains("needle"));
        std::fs::create_dir_all(tmp.path().join("a/b/c")).unwrap();
        std::fs::write(tmp.path().join("a/b/c/file"), "needle").unwrap();
        let result = walk(
            "needle",
            tmp.path(),
            &CancellationToken::new(),
            Limits {
                depth: 1,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(result.metadata["partial"], "depth limit");
        let result = walk(
            "needle",
            tmp.path(),
            &CancellationToken::new(),
            Limits {
                matches: 1,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(result.metadata["partial"], "match limit");
        assert_eq!(
            result
                .output
                .lines()
                .filter(|line| line.contains(":"))
                .count(),
            2
        );
        let result = walk(
            "needle",
            tmp.path(),
            &CancellationToken::new(),
            Limits {
                entries: 1,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(result.metadata["partial"], "entry limit");
        let result = walk(
            "needle",
            tmp.path(),
            &CancellationToken::new(),
            Limits {
                total_bytes: 1,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(result.metadata["partial"], "total byte limit");
        let result = builtin(
            "needle".into(),
            tmp.path().into(),
            CancellationToken::new(),
            Limits {
                duration: Duration::ZERO,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(result.metadata["partial"], "timeout");
        let cancel = CancellationToken::new();
        cancel.cancel();
        let result = builtin(
            "needle".into(),
            tmp.path().into(),
            cancel,
            Limits::default(),
        )
        .await
        .unwrap();
        assert_eq!(result.status, super::super::ToolStatus::Interrupted);
    }
}
