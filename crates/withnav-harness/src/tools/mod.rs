use std::collections::BTreeMap;
use std::future::Future;
#[cfg(unix)]
use std::path::Component;
use std::path::{Path, PathBuf};
use std::pin::Pin;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::error::ToolError;
use crate::provider::openai::ToolDef;

pub mod bash;
pub mod control;
pub mod decide_subagent;
pub mod fetch;
pub mod glob;
mod grep;
pub(crate) mod memory_scope;
pub mod native;
#[cfg(windows)]
pub(crate) mod process_job;
pub mod secret;
pub mod steer_subagent;
pub mod task;
#[cfg(windows)]
pub mod win_path;

fn subagent_denied(code: &str, message: String) -> ToolError {
    ToolError::Denied {
        code: code.into(),
        message,
    }
}

fn parse_child_id(
    args: &Value,
    cancel: &CancellationToken,
    code: &str,
) -> Result<crate::session::SessionId, ToolError> {
    if cancel.is_cancelled() {
        return Err(ToolError::Canceled);
    }
    args["child_id"]
        .as_str()
        .ok_or_else(|| subagent_denied(code, "child_id must be a string".into()))?
        .parse()
        .map_err(|_| subagent_denied(code, "invalid child_id".into()))
}

/// Legacy reserved argument name. Every model ingress rejects it; approved
/// destinations travel only in the host's dispatch context.
pub const BOUND_ARG: &str = "withnav_bound_destination";
pub const OUTSIDE_SEARCH: &str =
    "outside the project: use `read` on a specific file, or a `bash` command, which are reviewed";

/// Model arguments cannot supply host bindings or scratch identities.
pub fn reject_reserved_args(args: &Value) -> Result<(), ToolError> {
    if args.as_object().is_some_and(|object| {
        object
            .keys()
            .any(|key| key.starts_with("withnav_") || key.starts_with("navai_"))
    }) {
        return Err(ToolError::Denied {
            code: "invalid_args".into(),
            message: "reserved tool argument".into(),
        });
    }
    Ok(())
}

pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 64 * 1024;
pub const DEFAULT_BASH_TIMEOUT_MS: u64 = 120_000;
pub const DEFAULT_BASH_GRACE_MS: u64 = 5_000;

pub fn bash_grace_ms() -> u64 {
    crate::paths::env_var("WITHNAV_BASH_GRACE_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_BASH_GRACE_MS)
}

pub use withnav_client_api::tools::ToolStatus;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolErrorObj {
    pub code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin_id: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Truncated {
    pub original_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolResult {
    pub status: ToolStatus,
    pub output: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub truncated: Option<Truncated>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ToolErrorObj>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub metadata: Value,
    /// Images the tool produced (a picture file, a screenshot). Never serialized: the agent loop
    /// stores them as attachments of the session and keeps only their references.
    #[serde(skip)]
    pub images: Vec<ToolImage>,
    /// The call was sent and no usable answer came back: a tool that acts may have acted
    /// ([`Tool::only_reads`]). For the host's gate; neither stored nor read by a model.
    #[serde(skip)]
    pub unanswered: bool,
}

/// One image a tool returned, as raw bytes. Its `Debug` prints only the size: a screenshot that
/// reached a log or an event would carry the whole picture with it.
#[derive(Clone, PartialEq, Eq)]
pub struct ToolImage {
    /// A display name (`shot.png`); the type is detected from the bytes when it is stored.
    pub name: String,
    pub bytes: Vec<u8>,
}

/// Most images one tool result keeps; the rest are named in its output.
pub const MAX_TOOL_IMAGES: usize = 4;

/// Most image bytes one tool result keeps, all its images together: 16 MiB. The attachment store
/// takes at most `MAX_IMAGE_BYTES` (3.75 MiB) per image, so four storable images always fit, while
/// a tool returning several oversized pictures cannot make the agent hold them all in memory.
pub const MAX_TOOL_IMAGE_BYTES: usize = 16 * 1024 * 1024;

/// Why one more image of `incoming` bytes cannot join a tool result that already keeps `kept`
/// images of `kept_bytes` bytes, or `None` when it can. Producers check it while converting, before
/// they decode or copy the bytes.
pub fn tool_image_refusal(kept: usize, kept_bytes: usize, incoming: usize) -> Option<String> {
    if kept >= MAX_TOOL_IMAGES {
        return Some(format!("at most {MAX_TOOL_IMAGES} images per tool result"));
    }
    if kept_bytes.saturating_add(incoming) > MAX_TOOL_IMAGE_BYTES {
        return Some(format!(
            "the images of one tool result are limited to {} together",
            crate::provider::openai::human_size(MAX_TOOL_IMAGE_BYTES as u64)
        ));
    }
    None
}

impl std::fmt::Debug for ToolImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ToolImage({}, {} bytes)", self.name, self.bytes.len())
    }
}

impl ToolResult {
    pub fn ok(output: impl Into<String>) -> Self {
        Self {
            unanswered: false,
            status: ToolStatus::Ok,
            output: output.into(),
            truncated: None,
            error: None,
            metadata: Value::Null,
            images: Vec::new(),
        }
    }

    pub fn bounded_ok(text: &str, max_bytes: usize) -> Self {
        let (output, original_bytes) = bound_output(text, max_bytes);
        let result = Self::ok(output);
        match original_bytes {
            Some(bytes) => result.with_truncation(bytes),
            None => result,
        }
    }

    pub fn error(code: impl Into<String>, message: impl Into<String>) -> Self {
        let message = message.into();
        let message = if message.trim().is_empty() {
            "tool failed without an explanation".to_string()
        } else {
            message
        };
        Self {
            unanswered: false,
            status: ToolStatus::Error,
            output: message.clone(),
            truncated: None,
            error: Some(ToolErrorObj {
                code: code.into(),
                plugin_id: None,
                message,
            }),
            metadata: Value::Null,
            images: Vec::new(),
        }
    }

    /// A call a captain refused: the model reads `message` back.
    pub fn permission_denied(message: impl Into<String>) -> Self {
        Self {
            unanswered: false,
            status: ToolStatus::Denied,
            output: String::new(),
            truncated: None,
            error: Some(ToolErrorObj {
                code: "permission_denied".into(),
                plugin_id: None,
                message: message.into(),
            }),
            metadata: Value::Null,
            images: Vec::new(),
        }
    }

    /// Cut while it ran; `output` holds whatever it produced before the stop.
    pub fn interrupted() -> Self {
        Self::interrupted_with(String::new())
    }

    /// Cut while it ran, with the output it produced before the stop.
    pub fn interrupted_with(partial: impl Into<String>) -> Self {
        Self {
            unanswered: false,
            status: ToolStatus::Interrupted,
            output: partial.into(),
            truncated: None,
            error: None,
            metadata: Value::Null,
            images: Vec::new(),
        }
    }

    /// Cancelled before it started, e.g. while its permission question waited:
    /// nothing ran.
    pub fn not_started() -> Self {
        Self {
            metadata: serde_json::json!({ "started": false }),
            ..Self::interrupted()
        }
    }

    /// Whether this is an interruption of a call that never started.
    pub fn never_started(&self) -> bool {
        self.status == ToolStatus::Interrupted && self.metadata["started"] == false
    }

    pub fn with_metadata(mut self, metadata: Value) -> Self {
        self.metadata = metadata;
        self
    }

    pub fn with_truncation(mut self, original_bytes: usize) -> Self {
        self.truncated = Some(Truncated { original_bytes });
        self
    }
}

#[derive(Clone)]
pub struct ToolContext {
    /// Host-only: the target the permission decision resolved, installed by
    /// the agent loop, never from model arguments.
    pub binding: Option<DispatchBinding>,
    pub workspace: PathBuf,
    /// Where `write`, `edit` and `bash` may change files (and `read`/`grep`
    /// may look).
    pub writable_roots: Vec<PathBuf>,
    /// Extra places `read` and `grep` may look, never change: the skill
    /// roots.
    pub readable_roots: Vec<PathBuf>,
    /// The Captain's secrets this conversation may hand to the processes it starts
    /// (`bash`), and hides from its model. `None` outside a session.
    pub secrets: Option<crate::secrets::SecretAccess>,
}

#[derive(Clone)]
pub struct DispatchBinding {
    /// The file (or search root) the decision was made for; the tool uses it
    /// with ordinary file operations, without checking it again.
    pub(crate) destination: PathBuf,
    /// Set by the host in yolo, never from arguments: the call's root is
    /// trusted, so the tools skip their root-level sensitive-path denial.
    pub(crate) yolo: bool,
}

impl ToolContext {
    /// The roots `read` and `grep` accept: the writable roots, then the
    /// read-only ones.
    pub fn read_roots(&self) -> Vec<PathBuf> {
        let mut roots = self.writable_roots.clone();
        roots.extend(self.readable_roots.iter().cloned());
        roots
    }
}

/// Who agrees before a call of a tool runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Approval {
    /// The permission decision: the rules, the permission flow, the Captain.
    Decided,
    /// Only the Captain may approve this specific call, never a reusable rule or a flow.
    Asked,
    /// The call changes nothing and sends nothing out: it reads what the host holds, shows or
    /// proposes. No one is asked, unless a written rule asks or denies.
    Unasked,
    /// The tool holds its own scope and confirmation: no rule is read.
    Own,
}

pub trait Tool: Send + Sync {
    /// Who agrees before a call runs.
    fn approval(&self) -> Approval {
        Approval::Decided
    }
    /// The error a call with `args` would answer whatever the owner said, when the tool can
    /// tell without doing anything: he is not asked to approve a call that would fail.
    fn refusal<'a>(
        &'a self,
        _args: &'a Value,
    ) -> Pin<Box<dyn Future<Output = Option<ToolResult>> + Send + 'a>> {
        Box::pin(async { None })
    }
    /// Whether making this call again with the same arguments is work in progress as long as it
    /// brings another result, such as reading the next batch. Only for a call that acts on
    /// nothing outside: the loop check then waits for a repeated result instead of asking at the
    /// third call (an assistant's owner was asked five times in one answer, 2026-12-23).
    fn repeat_is_progress(&self, _args: &Value) -> bool {
        false
    }
    /// Whether a call changes nothing, here or outside, so that making it twice harms nothing. A
    /// host notes it as the call leaves, and may make one left without an answer again.
    fn only_reads(&self) -> bool {
        false
    }
    fn name(&self) -> &str;
    fn schema(&self) -> Value;
    fn call<'a>(
        &'a self,
        args: Value,
        cancel: CancellationToken,
        cx: &'a ToolContext,
    ) -> Pin<Box<dyn Future<Output = Result<ToolResult, ToolError>> + Send + 'a>>;
}

#[derive(Default)]
pub struct Registry {
    tools: BTreeMap<String, Box<dyn Tool>>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, tool: Box<dyn Tool>) {
        self.tools.insert(tool.name().to_string(), tool);
    }

    pub fn get(&self, name: &str) -> Option<&dyn Tool> {
        self.tools.get(name).map(|b| b.as_ref())
    }

    pub fn names(&self) -> Vec<String> {
        self.tools.keys().cloned().collect()
    }

    /// Removes tools outside a session's frozen capability ceiling. Both
    /// schemas and dispatch use this registry, so a model cannot bypass a
    /// hidden tool by naming it directly.
    pub fn retain(&mut self, mut allowed: impl FnMut(&str) -> bool) {
        self.tools.retain(|name, _| allowed(name));
    }

    pub fn schemas(&self) -> Vec<ToolDef> {
        self.schemas_filtered(|_| true)
    }

    /// Projects schemas without changing the session's frozen registry.
    pub fn schemas_filtered(&self, mut allowed: impl FnMut(&str) -> bool) -> Vec<ToolDef> {
        self.tools
            .values()
            .filter(|tool| allowed(tool.name()))
            .map(|t| {
                let schema = t.schema();
                let description = schema
                    .get("description")
                    .and_then(|d| d.as_str())
                    .unwrap_or("")
                    .to_string();
                let parameters = schema
                    .get("parameters")
                    .cloned()
                    .unwrap_or(Value::Object(Default::default()));
                ToolDef::function(t.name(), description, parameters)
            })
            .collect()
    }

    pub async fn dispatch(
        &self,
        name: &str,
        args: Value,
        cancel: CancellationToken,
        cx: &ToolContext,
    ) -> Result<ToolResult, ToolError> {
        reject_reserved_args(&args)?;
        match self.get(name) {
            Some(tool) => tool.call(args, cancel, cx).await,
            None => Ok(ToolResult {
                unanswered: false,
                status: ToolStatus::Error,
                output: String::new(),
                truncated: None,
                error: Some(ToolErrorObj {
                    code: "unknown_tool".to_string(),
                    plugin_id: None,
                    message: format!("no such tool: {name}"),
                }),
                metadata: Value::Null,
                images: Vec::new(),
            }),
        }
    }
}

#[cfg(windows)]
pub fn validate_path(roots: &[PathBuf], candidate: &Path) -> Result<PathBuf, ToolError> {
    let anchored = if candidate.is_relative() {
        roots
            .first()
            .ok_or_else(|| ToolError::PathTraversal(candidate.to_path_buf()))?
            .join(candidate)
    } else {
        candidate.to_path_buf()
    };
    let resolved = win_path::path_identity(&anchored)?;
    if roots.iter().any(|root| {
        win_path::path_identity(root).is_ok_and(|root| win_path::path_within(&resolved, &root))
    }) {
        Ok(resolved)
    } else {
        Err(ToolError::PathTraversal(candidate.to_path_buf()))
    }
}

/// A filesystem identity suitable for roots, rules and user-visible paths.
pub fn canonical_path(path: &Path) -> std::io::Result<PathBuf> {
    #[cfg(windows)]
    {
        win_path::path_identity(path).map_err(std::io::Error::other)
    }
    #[cfg(unix)]
    {
        path.canonicalize()
    }
}

/// Comparison identity; display and filesystem access keep the canonical spelling.
pub fn path_key(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy().replace('/', "\\");
        let plain = text
            .strip_prefix(r"\\?\")
            .filter(|plain| {
                plain.as_bytes().get(1) == Some(&b':')
                    && plain
                        .as_bytes()
                        .first()
                        .is_some_and(u8::is_ascii_alphabetic)
            })
            .unwrap_or(&text);
        PathBuf::from(plain.to_lowercase())
    }
    #[cfg(unix)]
    {
        path.to_path_buf()
    }
}

/// Resolve filesystem aliases before comparing identity; the pure key remains I/O-free.
pub fn resolved_path_key(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        path_key(&canonical_path(path).unwrap_or_else(|_| path.to_path_buf()))
    }
    #[cfg(unix)]
    {
        path_key(path)
    }
}

/// Relative file names shown by tools follow the glob/Git separator convention.
pub(crate) fn relative_path_text(path: &Path) -> String {
    #[cfg(windows)]
    {
        path.to_string_lossy().replace('\\', "/")
    }
    #[cfg(unix)]
    {
        path.to_string_lossy().into_owned()
    }
}

#[cfg(unix)]
pub fn validate_path(roots: &[PathBuf], candidate: &Path) -> Result<PathBuf, ToolError> {
    #[cfg(windows)]
    win_path::validate_target(candidate)?;
    let anchored;
    let candidate = if candidate.is_relative() {
        let root = roots
            .first()
            .ok_or_else(|| ToolError::PathTraversal(candidate.to_path_buf()))?;
        anchored = root.join(candidate);
        anchored.as_path()
    } else {
        candidate
    };
    let existing = nearest_existing_ancestor(candidate);
    let canon_existing = existing
        .canonicalize()
        .map_err(|_| ToolError::PathTraversal(candidate.to_path_buf()))?;
    #[cfg(windows)]
    win_path::validate_target(&canon_existing)?;

    let tail = candidate
        .strip_prefix(&existing)
        .map_err(|_| ToolError::PathTraversal(candidate.to_path_buf()))?;

    let mut resolved = canon_existing.clone();
    for comp in tail.components() {
        match comp {
            Component::Normal(seg) => resolved.push(seg),
            Component::CurDir => {}
            _ => return Err(ToolError::PathTraversal(candidate.to_path_buf())),
        }
    }

    if !roots.iter().any(|root| {
        // The candidate ancestor was already canonicalized above. Reuse that
        // result when it is also a permission root, without caching mutable links.
        if root == &existing {
            return resolved.starts_with(&canon_existing);
        }
        root.canonicalize()
            .map(|r| resolved.starts_with(&r))
            .unwrap_or(false)
    }) {
        return Err(ToolError::PathTraversal(candidate.to_path_buf()));
    }
    Ok(resolved)
}

#[cfg(unix)]
fn nearest_existing_ancestor(candidate: &Path) -> PathBuf {
    let mut existing = candidate.to_path_buf();
    while !existing.exists() {
        if !existing.pop() {
            break;
        }
    }
    existing
}

pub fn bound_output(s: &str, max_bytes: usize) -> (String, Option<usize>) {
    let original = s.len();
    if original <= max_bytes {
        return (s.to_string(), None);
    }
    let marker = "\n...[output elided]...\n";
    let budget = max_bytes.saturating_sub(marker.len());
    let head_budget = budget / 2;
    let tail_budget = budget - head_budget;

    let head_end = floor_char_boundary(s, head_budget);
    let tail_start = ceil_char_boundary(s, original.saturating_sub(tail_budget));

    let mut out = String::with_capacity(max_bytes);
    out.push_str(&s[..head_end]);
    out.push_str(marker);
    out.push_str(&s[tail_start..]);
    (out, Some(original))
}

fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    if idx >= s.len() {
        return s.len();
    }
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn ceil_char_boundary(s: &str, mut idx: usize) -> usize {
    if idx >= s.len() {
        return s.len();
    }
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}

#[cfg(test)]
mod tests {
    use super::*;

    struct DummyErrTool;
    impl Tool for DummyErrTool {
        fn name(&self) -> &str {
            "dummy"
        }
        fn schema(&self) -> Value {
            serde_json::json!({"description":"d","parameters":{"type":"object"}})
        }
        fn call<'a>(
            &'a self,
            _args: Value,
            _cancel: CancellationToken,
            _cx: &'a ToolContext,
        ) -> Pin<Box<dyn Future<Output = Result<ToolResult, ToolError>> + Send + 'a>> {
            Box::pin(async { Ok(ToolResult::error("boom", "it failed")) })
        }
    }

    fn ctx(root: &Path) -> ToolContext {
        ToolContext {
            secrets: None,
            binding: None,
            workspace: root.to_path_buf(),
            writable_roots: vec![root.to_path_buf()],
            readable_roots: Vec::new(),
        }
    }

    #[test]
    fn validate_path_rejects_traversal() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let evil = root.join("../../etc/passwd");
        let err = validate_path(std::slice::from_ref(&root), &evil).unwrap_err();
        assert!(matches!(err, ToolError::PathTraversal(_)));
    }

    #[test]
    fn validate_path_accepts_inside_root() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let f = root.join("file.txt");
        std::fs::write(&f, "x").unwrap();
        let ok = validate_path(std::slice::from_ref(&root), &f).unwrap();
        #[cfg(windows)]
        assert!(win_path::path_within(
            &ok,
            &win_path::path_identity(&root).unwrap()
        ));
        #[cfg(unix)]
        assert!(ok.starts_with(root.canonicalize().unwrap()));
    }

    #[test]
    fn validate_path_accepts_nonexistent_target_inside_root() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let target = root.join("new/deep/file.txt");
        let resolved = validate_path(std::slice::from_ref(&root), &target).unwrap();
        #[cfg(windows)]
        assert!(win_path::path_within(
            &resolved,
            &win_path::path_identity(&root).unwrap()
        ));
        #[cfg(unix)]
        assert!(resolved.starts_with(root.canonicalize().unwrap()));
        assert!(resolved.ends_with("new/deep/file.txt"));
    }

    #[test]
    fn validate_path_anchors_missing_relative_target_to_first_root() {
        let tmp = tempfile::tempdir().unwrap();
        let roots = vec![tmp.path().to_path_buf()];
        let relative = Path::new("new_dir/sub_dir/file.txt");
        #[cfg(windows)]
        let expected = win_path::path_identity(tmp.path()).unwrap().join(relative);
        #[cfg(unix)]
        let expected = tmp.path().canonicalize().unwrap().join(relative);
        assert_eq!(validate_path(&roots, relative).unwrap(), expected);
        assert!(validate_path(&[], relative).is_err());
        assert!(validate_path(&roots, Path::new("../outside/file.txt")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn validate_path_reuses_symlink_root_ancestor_for_new_file() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        let alias = tmp.path().join("alias");
        std::fs::create_dir(&root).unwrap();
        std::os::unix::fs::symlink(&root, &alias).unwrap();
        assert_eq!(
            validate_path(std::slice::from_ref(&alias), &alias.join("new/file")).unwrap(),
            root.canonicalize().unwrap().join("new/file")
        );
    }

    #[test]
    fn validate_path_rejects_dotdot_escape_on_create_target() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let target = root.join("../evil.txt");
        let err = validate_path(std::slice::from_ref(&root), &target).unwrap_err();
        assert!(matches!(err, ToolError::PathTraversal(_)));
    }

    #[cfg(unix)]
    #[test]
    fn validate_path_rejects_symlink_escaping_root() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.txt"), "s").unwrap();
        let link = root.join("link");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let target = link.join("secret.txt");
        let err = validate_path(std::slice::from_ref(&root), &target).unwrap_err();
        assert!(matches!(err, ToolError::PathTraversal(_)));
    }

    #[test]
    fn bound_output_truncates_and_reports_original() {
        let big = "a".repeat(10 * 1024 * 1024);
        let (out, orig) = bound_output(&big, 1024);
        assert_eq!(orig, Some(10 * 1024 * 1024));
        assert!(out.len() <= 1024 + 32);
        assert!(out.contains("elided"));
    }

    #[test]
    fn bound_output_passthrough_when_small() {
        let (out, orig) = bound_output("small", 1024);
        assert_eq!(out, "small");
        assert!(orig.is_none());
    }

    #[tokio::test]
    async fn dummy_tool_error_yields_toolresult_no_panic() {
        let tmp = tempfile::tempdir().unwrap();
        let mut reg = Registry::new();
        reg.register(Box::new(DummyErrTool));
        let res = reg
            .dispatch(
                "dummy",
                Value::Null,
                CancellationToken::new(),
                &ctx(tmp.path()),
            )
            .await
            .unwrap();
        assert_eq!(res.status, ToolStatus::Error);
        assert_eq!(res.error.unwrap().code, "boom");
    }

    #[tokio::test]
    async fn unknown_tool_yields_structured_error_not_panic() {
        let tmp = tempfile::tempdir().unwrap();
        let reg = Registry::new();
        let res = reg
            .dispatch(
                "nope",
                Value::Null,
                CancellationToken::new(),
                &ctx(tmp.path()),
            )
            .await
            .unwrap();
        assert_eq!(res.status, ToolStatus::Error);
        assert_eq!(res.error.unwrap().code, "unknown_tool");
    }

    #[test]
    fn tool_result_denied_shape_matches_spec_12_2() {
        let r = ToolResult {
            unanswered: false,
            status: ToolStatus::Denied,
            output: String::new(),
            truncated: None,
            error: Some(ToolErrorObj {
                code: "plugin_denied".into(),
                plugin_id: Some("destructive-command-gate".into()),
                message: "blocked".into(),
            }),
            metadata: Value::Null,
            images: Vec::new(),
        };
        let json = serde_json::to_value(&r).unwrap();
        assert_eq!(json["status"], "denied");
        assert_eq!(json["error"]["code"], "plugin_denied");
        assert_eq!(json["error"]["plugin_id"], "destructive-command-gate");
        assert_eq!(json["error"]["message"], "blocked");

        let cancel = CancellationToken::new();
        let child = ulid::Ulid::generate();
        for code in ["subagent_error", "subagent_decision"] {
            assert_eq!(
                parse_child_id(&serde_json::json!({"child_id": child}), &cancel, code).unwrap(),
                child
            );
            for (args, expected_message) in [
                (serde_json::json!({}), "child_id must be a string"),
                (
                    serde_json::json!({"child_id": 42}),
                    "child_id must be a string",
                ),
                (serde_json::json!({"child_id": "bad"}), "invalid child_id"),
            ] {
                assert!(matches!(
                    parse_child_id(&args, &cancel, code),
                    Err(ToolError::Denied { code: actual, message })
                        if actual == code && message == expected_message
                ));
            }
        }
        cancel.cancel();
        assert!(matches!(
            parse_child_id(&Value::Null, &cancel, "subagent_error"),
            Err(ToolError::Canceled)
        ));
    }
}
