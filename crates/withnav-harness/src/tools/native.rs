use std::future::Future;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::pin::Pin;

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::error::ToolError;
use crate::tools::{
    DEFAULT_MAX_OUTPUT_BYTES, Tool, ToolContext, ToolResult, bound_output, validate_path,
};

fn arg_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, ToolError> {
    crate::tools::reject_reserved_args(args)?;
    args.get(key)
        .and_then(|v| v.as_str())
        .ok_or_else(|| ToolError::Denied {
            code: "invalid_args".into(),
            message: format!("missing string argument: {key}"),
        })
}

fn boxed<'a, F>(f: F) -> Pin<Box<dyn Future<Output = Result<ToolResult, ToolError>> + Send + 'a>>
where
    F: Future<Output = Result<ToolResult, ToolError>> + Send + 'a,
{
    Box::pin(f)
}

pub struct ReadTool;

impl Tool for ReadTool {
    fn only_reads(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        "read"
    }
    fn schema(&self) -> Value {
        json!({
            "description": "Read a file or a bounded line range. Reports truncation.",
            "parameters": {
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "offset": {"type": "integer", "description": "1-indexed start line"},
                    "limit": {"type": "integer", "description": "max lines to read"}
                },
                "required": ["path"]
            }
        })
    }
    fn call<'a>(
        &'a self,
        args: Value,
        _cancel: CancellationToken,
        cx: &'a ToolContext,
    ) -> Pin<Box<dyn Future<Output = Result<ToolResult, ToolError>> + Send + 'a>> {
        boxed(async move {
            let path = arg_str(&args, "path")?;
            let bound = cx
                .binding
                .as_ref()
                .map(|binding| binding.destination.clone());
            let resolved = match &bound {
                Some(path) => path.clone(),
                None => {
                    let target =
                        crate::agent::permissions::resolve_read_target(Path::new(path), cx)?;
                    let target = validate_path(&cx.read_roots(), &target)?;
                    if crate::permission::floor::sensitive_read(&target)
                        || crate::permission::floor::sensitive_read(
                            &crate::agent::permissions::requested_path(Path::new(path), cx)?,
                        )
                    {
                        return Err(ToolError::Denied {
                            code: "permission_required".into(),
                            message: "sensitive file: read requires captain review".into(),
                        });
                    }
                    target
                }
            };
            if !resolved.is_file() {
                return Err(ToolError::NotFound(resolved));
            }
            let bytes = {
                use std::io::Read;
                let mut bytes = Vec::new();
                let mut file = std::fs::File::open(&resolved)?.take(16 * 1024 * 1024 + 1);
                file.read_to_end(&mut bytes)?;
                if bytes.len() > 16 * 1024 * 1024 {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "read target exceeds 16 MiB",
                    )
                    .into());
                }
                bytes
            };
            let original_bytes = bytes.len();
            if let Some(result) = read_image(&resolved, &bytes) {
                return Ok(result);
            }
            let text = String::from_utf8_lossy(&bytes).into_owned();

            let offset = args.get("offset").and_then(|v| v.as_u64());
            let limit = args.get("limit").and_then(|v| v.as_u64());
            let sliced = slice_lines(&text, offset, limit);

            let (out, truncated) = bound_output(&sliced, DEFAULT_MAX_OUTPUT_BYTES);
            let mut result = ToolResult::ok(out);
            if truncated.is_some() || sliced.len() < text.len() {
                result = result.with_truncation(original_bytes);
            }
            Ok(result)
        })
    }
}

/// `read` on a picture: a PNG, JPEG, GIF or WebP, or an SVG document (recognised by their bytes;
/// an `.svg` name is only a hint: a file of that name holding anything but a well-formed SVG is
/// text). The result carries the bytes as a [`crate::tools::ToolImage`]; the agent loop stores them in the
/// session and the model sees the picture when its model can. `None` for any other file, which
/// `read` returns as text.
fn read_image(path: &Path, bytes: &[u8]) -> Option<ToolResult> {
    // Past the SVG size limit nothing is parsed: the cheap hint stands in, and the attachment
    // store refuses the file for its size with an error the model reads.
    use crate::session::attachments::svg;
    let svg = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
        && if bytes.len() > svg::MAX_SVG_BYTES {
            svg::looks_like_svg(bytes)
        } else {
            svg::is_svg_document(bytes)
        };
    let raster = imagesize::image_type(bytes).ok().is_some_and(|kind| {
        matches!(
            kind,
            imagesize::ImageType::Png
                | imagesize::ImageType::Jpeg
                | imagesize::ImageType::Gif
                | imagesize::ImageType::Webp
        )
    });
    if !svg && !raster {
        return None;
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "image".into());
    let size = crate::provider::openai::human_size(bytes.len() as u64);
    // The store's own limits: past them the model gets a short note rather than a failed store
    // or megabytes of decoded garbage text.
    let max = if raster {
        crate::session::attachments::MAX_IMAGE_BYTES
    } else {
        crate::session::attachments::svg::MAX_SVG_BYTES
    };
    if bytes.len() > max {
        return Some(ToolResult::ok(format!(
            "{name} is an image of {size}, too large to show: downscale it first"
        )));
    }
    let mut result = ToolResult::ok(format!("{name} is an image ({size})."));
    result.images.push(crate::tools::ToolImage {
        name,
        bytes: bytes.to_vec(),
    });
    Some(result)
}

fn slice_lines(text: &str, offset: Option<u64>, limit: Option<u64>) -> String {
    if offset.is_none() && limit.is_none() {
        return text.to_string();
    }
    let start = usize::try_from(offset.unwrap_or(1).saturating_sub(1)).unwrap_or(usize::MAX);
    let count = usize::try_from(limit.unwrap_or(u64::MAX)).unwrap_or(usize::MAX);
    text.lines()
        .skip(start)
        .take(count)
        .collect::<Vec<_>>()
        .join("\n")
}

pub struct WriteTool;

impl Tool for WriteTool {
    fn name(&self) -> &str {
        "write"
    }
    fn schema(&self) -> Value {
        json!({
            "description": "Create or replace a file atomically.",
            "parameters": {
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "content": {"type": "string"}
                },
                "required": ["path", "content"]
            }
        })
    }
    fn call<'a>(
        &'a self,
        args: Value,
        _cancel: CancellationToken,
        cx: &'a ToolContext,
    ) -> Pin<Box<dyn Future<Output = Result<ToolResult, ToolError>> + Send + 'a>> {
        boxed(async move {
            let path = arg_str(&args, "path")?;
            let content = arg_str(&args, "content")?;

            // The target the permission decision resolved, else the path
            // validated against the writable roots. Validate first: a refused
            // path must leave nothing on disk, not even the folders leading to it.
            let resolved = match &cx.binding {
                Some(binding) => binding.destination.clone(),
                None => validate_path(
                    &cx.writable_roots,
                    &crate::agent::permissions::resolve_read_target(Path::new(path), cx)?,
                )?,
            };
            if let Some(parent) = resolved.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            atomic_write(&resolved, content.as_bytes())?;
            Ok(ToolResult::ok(format!("wrote {} bytes", content.len())))
        })
    }
}

fn atomic_write(target: &Path, content: &[u8]) -> Result<(), ToolError> {
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    // NamedTempFile creates the replacement 0600 and persist only renames it,
    // so editing a 0755 script made it non-executable (observed 2026-12-26 on
    // the self-test reports written by nav, all 0600). Keep an existing
    // target's mode; for a new file ask for 0666 so the umask reduces it like
    // std::fs::write does.
    #[cfg(unix)]
    let mut tmp = {
        use std::os::unix::fs::PermissionsExt;
        let mut builder = tempfile::Builder::new();
        let existing = match std::fs::metadata(target) {
            Ok(meta) => Some(meta.permissions()),
            Err(_) => {
                builder.permissions(std::fs::Permissions::from_mode(0o666));
                None
            }
        };
        let tmp = builder.tempfile_in(&parent)?;
        // A mount whose files belong to another user (a share or a FAT drive mounted without
        // `uid=`) refuses chmod and shows its own modes anyway: the write still goes through.
        if let Some(permissions) = existing
            && let Err(error) = tmp.as_file().set_permissions(permissions)
        {
            tracing::debug!(%error, target = %target.display(), "file permissions not kept");
        }
        tmp
    };
    #[cfg(not(unix))]
    let mut tmp = tempfile::NamedTempFile::new_in(&parent)?;
    tmp.write_all(content)?;
    tmp.as_file().sync_all()?;
    tmp.persist(target).map_err(|e| ToolError::Io(e.error))?;
    if let Ok(dir) = std::fs::File::open(&parent) {
        let _ = dir.sync_all();
    }
    Ok(())
}

pub struct EditTool;

pub(crate) fn apply_edit(
    content: &str,
    old: &str,
    new: &str,
    replace_all: bool,
) -> Result<(String, String), ToolError> {
    // An empty needle matches at every character boundary: it would
    // either report a bogus ambiguity or interleave `new_string`
    // through the whole file under `replace_all`.
    if old.is_empty() {
        return Err(ToolError::Denied {
            code: "invalid_args".into(),
            message: "old_string cannot be empty".into(),
        });
    }
    let count = content.matches(old).count();
    if count == 0 {
        return Err(ToolError::NoMatch);
    }
    if count > 1 && !replace_all {
        return Err(ToolError::AmbiguousMatch { count });
    }
    let updated = if replace_all {
        content.replace(old, new)
    } else {
        content.replacen(old, new, 1)
    };
    Ok((updated, format!("replaced {count} occurrence(s)")))
}

impl Tool for EditTool {
    fn name(&self) -> &str {
        "edit"
    }
    fn schema(&self) -> Value {
        json!({
            "description": "Replace an exact literal string in a file. Fails on no match or ambiguous multiple matches unless replace_all.",
            "parameters": {
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "old_string": {"type": "string"},
                    "new_string": {"type": "string"},
                    "replace_all": {"type": "boolean"}
                },
                "required": ["path", "old_string", "new_string"]
            }
        })
    }
    fn call<'a>(
        &'a self,
        args: Value,
        _cancel: CancellationToken,
        cx: &'a ToolContext,
    ) -> Pin<Box<dyn Future<Output = Result<ToolResult, ToolError>> + Send + 'a>> {
        boxed(async move {
            let path = arg_str(&args, "path")?;
            let old = arg_str(&args, "old_string")?;
            let new = arg_str(&args, "new_string")?;
            if old.is_empty() {
                apply_edit("", old, new, false)?;
            }
            let replace_all = args
                .get("replace_all")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);

            let change = |content: String| apply_edit(&content, old, new, replace_all);
            let resolved = match &cx.binding {
                Some(binding) => binding.destination.clone(),
                None => validate_path(
                    &cx.writable_roots,
                    &crate::agent::permissions::resolve_read_target(Path::new(path), cx)?,
                )?,
            };
            if !resolved.is_file() {
                return Err(ToolError::NotFound(resolved));
            }
            let content = {
                use std::io::Read;
                let mut bytes = Vec::new();
                std::fs::File::open(&resolved)?
                    .take(16 * 1024 * 1024 + 1)
                    .read_to_end(&mut bytes)?;
                if bytes.len() > 16 * 1024 * 1024 {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "edit target exceeds 16 MiB",
                    )
                    .into());
                }
                String::from_utf8(bytes)
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?
            };
            let (updated, report) = change(content)?;
            atomic_write(&resolved, updated.as_bytes())?;
            Ok(ToolResult::ok(report))
        })
    }
}

pub struct GrepTool;

impl Tool for GrepTool {
    fn only_reads(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        "grep"
    }
    fn schema(&self) -> Value {
        json!({
            "description": "Search file contents for a regex pattern. Bounded output.",
            "parameters": {
                "type": "object",
                "properties": {
                    "pattern": {"type": "string"},
                    "path": {"type": "string"}
                },
                "required": ["pattern"]
            }
        })
    }
    fn call<'a>(
        &'a self,
        args: Value,
        _cancel: CancellationToken,
        cx: &'a ToolContext,
    ) -> Pin<Box<dyn Future<Output = Result<ToolResult, ToolError>> + Send + 'a>> {
        boxed(async move {
            let pattern = arg_str(&args, "pattern")?;
            let path = args
                .get("path")
                .and_then(|v| v.as_str())
                .map(String::from)
                .unwrap_or_else(|| cx.workspace.to_string_lossy().into_owned());
            let search_root = cx
                .binding
                .as_ref()
                .map(|binding| Ok(binding.destination.clone()))
                .unwrap_or_else(|| {
                    crate::agent::permissions::resolve_read_target(Path::new(&path), cx)
                })?;
            let search_root =
                validate_path(&cx.read_roots(), &search_root).map_err(|_| ToolError::Denied {
                    code: "outside_project".into(),
                    message: crate::tools::OUTSIDE_SEARCH.into(),
                })?;
            // Host-owned: the loop sets it from the session's yolo setting.
            let trusted = cx.binding.as_ref().is_some_and(|binding| binding.yolo);
            if !trusted
                && (crate::permission::floor::sensitive_read(
                    &crate::agent::permissions::requested_path(Path::new(&path), cx)?,
                ) || crate::permission::floor::sensitive_read(&search_root))
            {
                return Err(ToolError::Denied {
                    code: "sensitive_path".into(),
                    message:
                        "sensitive search root: use read on individual files; each read is reviewed"
                            .into(),
                });
            }
            super::grep::search(pattern.to_owned(), search_root, _cancel, trusted).await
        })
    }
}

#[cfg(test)]
use super::grep::rg_command;
#[cfg(test)]
fn grep_builtin(pattern: &str, root: &Path) -> Result<ToolResult, ToolError> {
    super::grep::builtin_sync(pattern, root)
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn unbound_edit_over_limit_leaves_the_file_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("large.txt");
        let content = "x".repeat(16 * 1024 * 1024 + 1);
        std::fs::write(&path, &content).unwrap();
        let result = EditTool
            .call(
                json!({"path":path,"old_string":"x","new_string":"y","replace_all":true}),
                CancellationToken::new(),
                &ctx(dir.path()),
            )
            .await;
        assert!(result.is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), content);
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn unbound_relative_reads_preserve_sensitive_workspace_spelling() {
        let tmp = tempfile::tempdir().unwrap();
        let ordinary = tmp.path().join("ordinary");
        std::fs::create_dir(&ordinary).unwrap();
        std::fs::write(ordinary.join("config"), "secret").unwrap();
        let workspace = tmp.path().join(".ssh");
        std::os::unix::fs::symlink(ordinary, &workspace).unwrap();
        let cx = ctx(&workspace);
        for (tool, path) in [
            (&ReadTool as &dyn Tool, "config"),
            (&GrepTool as &dyn Tool, "."),
        ] {
            let error = tool
                .call(
                    json!({"path":path,"pattern":"."}),
                    CancellationToken::new(),
                    &cx,
                )
                .await
                .unwrap_err();
            assert!(error.to_string().contains("sensitive"));
        }
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn unbound_native_read_and_search_reject_sensitive_alias_spellings() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("ordinary.txt"), "secret").unwrap();
        std::fs::create_dir(tmp.path().join("ordinary-dir")).unwrap();
        std::os::unix::fs::symlink(tmp.path().join("ordinary.txt"), tmp.path().join(".env"))
            .unwrap();
        std::os::unix::fs::symlink(tmp.path().join("ordinary-dir"), tmp.path().join(".ssh"))
            .unwrap();
        let cx = ctx(tmp.path());
        for (tool, path) in [
            (&ReadTool as &dyn Tool, ".env"),
            (&GrepTool as &dyn Tool, ".env"),
            (&GrepTool as &dyn Tool, ".ssh"),
            (&crate::tools::glob::GlobTool as &dyn Tool, ".ssh"),
        ] {
            let error = tool
                .call(
                    json!({"path":path,"pattern":"."}),
                    CancellationToken::new(),
                    &cx,
                )
                .await
                .unwrap_err();
            assert!(error.to_string().contains("sensitive"));
        }
    }
    #[tokio::test]
    async fn grep_skips_sensitive_files_before_opening_with_rg_available_or_builtin() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::write(root.join("config.json"), "ordinary credentials word").unwrap();
        for name in [
            "auth.json",
            "credentials.json",
            "token.key",
            ".env",
            ".env.example",
        ] {
            std::fs::write(root.join(name), "TOPSECRET").unwrap();
        }
        std::fs::create_dir(root.join(".ssh")).unwrap();
        std::fs::write(root.join(".ssh/id_ed25519"), "TOPSECRET").unwrap();
        let cx = ctx(root);
        let result = GrepTool
            .call(
                json!({"path":root,"pattern":"."}),
                CancellationToken::new(),
                &cx,
            )
            .await
            .unwrap();
        assert!(result.output.contains("ordinary credentials word"));
        assert!(!result.output.contains("TOPSECRET"));
        assert!(
            result.output.contains("sensitive files skipped"),
            "{result:?}"
        );
        let builtin = grep_builtin(".", root).unwrap();
        assert!(!builtin.output.contains("TOPSECRET"));
        assert_eq!(result.metadata["engine"], "rg");
    }

    #[tokio::test]
    async fn direct_native_ingress_rejects_forged_read_and_grep_bindings() {
        let tmp = tempfile::tempdir().unwrap();
        let cx = ctx(tmp.path());
        for tool in [&ReadTool as &dyn Tool, &GrepTool as &dyn Tool] {
            let error = tool
                .call(
                    json!({"path":"/etc/hostname","pattern":".","withnav_bound_destination":true}),
                    CancellationToken::new(),
                    &cx,
                )
                .await
                .unwrap_err();
            assert!(error.to_string().contains("reserved"));
        }
    }
    #[test]
    fn rg_option_looking_patterns_are_data_and_config_is_disabled() {
        for pattern in ["--pre=/some/program", "--glob=../*", "-e", "normal"] {
            let command = super::rg_command(pattern, std::path::Path::new("/validated/root"));
            let args: Vec<_> = command
                .as_std()
                .get_args()
                .map(|arg| arg.to_str().unwrap())
                .collect();
            assert_eq!(
                &args[..4],
                &[
                    "--no-config",
                    "--line-number",
                    "--no-heading",
                    "--color=never"
                ]
            );
            assert_eq!(
                &args[args.len() - 4..],
                &["--regexp", pattern, "--", "/validated/root"]
            );
        }
    }
    use super::*;
    use crate::tools::ToolStatus;

    fn ctx(root: &Path) -> ToolContext {
        ToolContext {
            secrets: None,
            binding: None,
            workspace: root.to_path_buf(),
            writable_roots: vec![root.to_path_buf()],
            readable_roots: Vec::new(),
        }
    }

    // Given a PNG with a misleading extension, an SVG, and a text file named like a picture
    // Then `read` returns the picture bytes as an image when the bytes (or `.svg`) say it is one,
    //      and text otherwise; the output names the image instead of dumping its bytes
    #[tokio::test]
    async fn read_returns_pictures_as_images_and_text_as_text() {
        let dir = tempfile::tempdir().unwrap();
        let png = crate::session::attachments::fixtures::png(3, 2);
        std::fs::write(dir.path().join("shot.dat"), &png).unwrap();
        std::fs::write(
            dir.path().join("d.svg"),
            "<svg xmlns='http://www.w3.org/2000/svg'/>",
        )
        .unwrap();
        std::fs::write(dir.path().join("fake.png"), "just text").unwrap();
        let read = |path: &str| {
            let cx = ctx(dir.path());
            let args = json!({"path": dir.path().join(path)});
            async move {
                ReadTool
                    .call(args, CancellationToken::new(), &cx)
                    .await
                    .unwrap()
            }
        };
        let picture = read("shot.dat").await;
        assert_eq!(picture.images.len(), 1);
        assert_eq!(picture.images[0].name, "shot.dat");
        assert_eq!(picture.images[0].bytes, png);
        assert!(picture.output.contains("is an image"));
        let svg = read("d.svg").await;
        assert_eq!(svg.images.len(), 1);
        let text = read("fake.png").await;
        assert!(text.images.is_empty());
        assert_eq!(text.output, "just text");
    }

    // Given `.svg` files that hold plain text, a mention of `<svg>`, a truncated document and XML
    //       with another root
    // Then `read` returns each as text, never as an image
    #[tokio::test]
    async fn read_returns_a_svg_named_file_as_text_unless_it_is_an_svg_document() {
        let dir = tempfile::tempdir().unwrap();
        let cases = [
            ("plain.svg", "notes, not a drawing"),
            ("mention.svg", "an <svg> element is drawn like this"),
            ("cut.svg", "<svg xmlns='http://www.w3.org/2000/svg'><rect"),
            ("other.svg", "<html><body>hi</body></html>"),
        ];
        for (name, content) in cases {
            std::fs::write(dir.path().join(name), content).unwrap();
            let cx = ctx(dir.path());
            let result = ReadTool
                .call(
                    json!({"path": dir.path().join(name)}),
                    CancellationToken::new(),
                    &cx,
                )
                .await
                .unwrap();
            assert!(result.images.is_empty(), "{name}");
            assert_eq!(result.output, content, "{name}");
        }
    }

    #[tokio::test]
    async fn write_creates_file_atomically() {
        let tmp = tempfile::tempdir().unwrap();
        let cx = ctx(tmp.path());
        let target = tmp.path().join("out.txt");
        let res = WriteTool
            .call(
                json!({"path": target.to_str().unwrap(), "content": "hello atomic"}),
                CancellationToken::new(),
                &cx,
            )
            .await
            .unwrap();
        assert_eq!(res.status, ToolStatus::Ok);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "hello atomic");
    }

    #[tokio::test]
    async fn write_creates_parent_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let cx = ctx(tmp.path());
        let target = tmp.path().join("new/deep/file.txt");
        WriteTool
            .call(
                json!({"path": target.to_str().unwrap(), "content": "x"}),
                CancellationToken::new(),
                &cx,
            )
            .await
            .unwrap();
        assert!(target.is_file());
    }

    #[tokio::test]
    async fn a_rejected_write_creates_no_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        std::fs::create_dir_all(&root).unwrap();
        let cx = ctx(&root);
        let target = tmp.path().join("outside/deep/file.txt");
        let res = WriteTool
            .call(
                json!({"path": target.to_str().unwrap(), "content": "x"}),
                CancellationToken::new(),
                &cx,
            )
            .await;
        assert!(res.is_err());
        assert!(!tmp.path().join("outside").exists());
    }

    #[tokio::test]
    async fn write_outside_root_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let cx = ctx(&tmp.path().join("root"));
        std::fs::create_dir_all(&cx.workspace).unwrap();
        let target = tmp.path().join("evil.txt");
        let err = WriteTool
            .call(
                json!({"path": target.to_str().unwrap(), "content": "x"}),
                CancellationToken::new(),
                &cx,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, ToolError::PathTraversal(_)));
    }

    #[tokio::test]
    async fn read_reports_original_bytes_on_truncation() {
        let tmp = tempfile::tempdir().unwrap();
        let cx = ctx(tmp.path());
        let f = tmp.path().join("big.txt");
        let line = "a".repeat(99);
        let content = std::iter::repeat_n(line.as_str(), 100)
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(content.len(), 10_000 - 1);
        std::fs::write(&f, &content).unwrap();
        let res = ReadTool
            .call(
                json!({"path": f.to_str().unwrap(), "offset": 1, "limit": 1}),
                CancellationToken::new(),
                &cx,
            )
            .await
            .unwrap();
        assert_eq!(res.truncated.unwrap().original_bytes, content.len());
        for (offset, limit, expected) in [
            (0, 1, line.as_str()),
            (2, u64::MAX, &content[100..]),
            (u64::MAX, u64::MAX, ""),
            (1, 0, ""),
        ] {
            assert_eq!(slice_lines(&content, Some(offset), Some(limit)), expected);
        }
    }

    #[tokio::test]
    async fn edit_replaces_unique_match() {
        let tmp = tempfile::tempdir().unwrap();
        let cx = ctx(tmp.path());
        let f = tmp.path().join("edit.txt");
        std::fs::write(&f, "foo bar baz").unwrap();
        let res = EditTool
            .call(
                json!({"path": f.to_str().unwrap(), "old_string": "bar", "new_string": "QUX"}),
                CancellationToken::new(),
                &cx,
            )
            .await
            .unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "foo QUX baz");
        assert_eq!(res.output, "replaced 1 occurrence(s)");
    }

    #[test]
    fn apply_edit_cases() {
        for (content, old, new, replace_all, expected) in [
            (
                "foo bar baz",
                "bar",
                "QUX",
                false,
                Ok(("foo QUX baz".into(), "replaced 1 occurrence(s)".into())),
            ),
            ("original", "absent", "X", false, Err(ToolError::NoMatch)),
            (
                "abc",
                "",
                "#",
                false,
                Err(ToolError::Denied {
                    code: "invalid_args".into(),
                    message: "old_string cannot be empty".into(),
                }),
            ),
            (
                "abc",
                "",
                "#",
                true,
                Err(ToolError::Denied {
                    code: "invalid_args".into(),
                    message: "old_string cannot be empty".into(),
                }),
            ),
            (
                "x x x",
                "x",
                "Y",
                false,
                Err(ToolError::AmbiguousMatch { count: 3 }),
            ),
            (
                "x x x",
                "x",
                "Y",
                true,
                Ok(("Y Y Y".into(), "replaced 3 occurrence(s)".into())),
            ),
            (
                "aaa",
                "aa",
                "b",
                false,
                Ok(("ba".into(), "replaced 1 occurrence(s)".into())),
            ),
            (
                "é é",
                "é",
                "",
                true,
                Ok((" ".into(), "replaced 2 occurrence(s)".into())),
            ),
        ] {
            assert_eq!(
                apply_edit(content, old, new, replace_all).map_err(|error| error.to_string()),
                expected.map_err(|error| error.to_string()),
                "{content:?}, {old:?}, {new:?}, replace_all={replace_all}",
            );
        }
    }

    #[tokio::test]
    async fn grep_finds_known_line_with_rg() {
        let tmp = tempfile::tempdir().unwrap();
        let cx = ctx(tmp.path());
        std::fs::write(tmp.path().join("a.txt"), "needle here\nother\n").unwrap();
        let res = GrepTool
            .call(
                json!({"pattern": "needle", "path": tmp.path().to_str().unwrap()}),
                CancellationToken::new(),
                &cx,
            )
            .await
            .unwrap();
        assert!(res.output.contains("needle"));
    }

    // Given a sensitive directory holding a plain file and a credential
    // When grep is asked for it, in normal mode and with the host's yolo binding
    // Then only yolo may search the root, and the credential is still filtered
    #[tokio::test]
    async fn grep_trusts_a_sensitive_root_only_with_the_hosts_yolo_binding() {
        let tmp = tempfile::tempdir().unwrap();
        let ssh = tmp.path().join(".ssh");
        std::fs::create_dir(&ssh).unwrap();
        std::fs::write(ssh.join("notes.txt"), "needle in notes\n").unwrap();
        std::fs::write(ssh.join("id_ed25519"), "needle in key\n").unwrap();
        let args = json!({"pattern": "needle", "path": ssh.to_str().unwrap()});
        let mut cx = ctx(tmp.path());
        let refused = GrepTool
            .call(args.clone(), CancellationToken::new(), &cx)
            .await
            .unwrap_err();
        assert!(refused.to_string().contains("sensitive search root"));
        // Arguments cannot ask for the capability.
        let forged = json!({"pattern": "needle", "path": ssh.to_str().unwrap(), "yolo": true});
        assert!(
            GrepTool
                .call(forged, CancellationToken::new(), &cx)
                .await
                .is_err()
        );
        let destination = ssh.canonicalize().unwrap();
        cx.binding = Some(crate::tools::DispatchBinding {
            destination,
            yolo: false,
        });
        assert!(
            GrepTool
                .call(args.clone(), CancellationToken::new(), &cx)
                .await
                .is_err()
        );
        cx.binding.as_mut().unwrap().yolo = true;
        let res = GrepTool
            .call(args, CancellationToken::new(), &cx)
            .await
            .unwrap();
        assert!(res.output.contains("needle in notes"), "{}", res.output);
        assert!(!res.output.contains("needle in key"));
        assert_eq!(res.metadata["sensitive_skipped"], 1);
    }

    #[tokio::test]
    async fn grep_builtin_fallback_same_shape() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("a.txt"), "needle here\nother\n").unwrap();
        let res = super::super::grep::search_with(
            super::super::grep::Engine::Builtin,
            "needle".into(),
            tmp.path().into(),
            CancellationToken::new(),
            false,
        )
        .await
        .unwrap();
        assert!(res.output.contains("needle"));
        assert_eq!(res.metadata["engine"], "builtin");
    }

    // Given a readable root holding a link to a file and a directory outside
    //       it, and a link back to an ancestor
    // When the built-in search runs
    // Then only the real files are searched and the search ends
    #[cfg(unix)]
    #[test]
    fn grep_builtin_does_not_follow_links() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::create_dir_all(outside.join("dir")).unwrap();
        std::fs::write(root.join("sub/real.txt"), "needle real\n").unwrap();
        std::fs::write(outside.join("secret.txt"), "needle secret\n").unwrap();
        std::fs::write(outside.join("dir/deep.txt"), "needle deep\n").unwrap();
        std::os::unix::fs::symlink(outside.join("secret.txt"), root.join("file-link")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("dir-link")).unwrap();
        std::os::unix::fs::symlink(&root, root.join("sub/back")).unwrap();

        let res = grep_builtin("needle", &root).unwrap();
        assert!(res.output.contains("needle real"), "{}", res.output);
        assert!(!res.output.contains("secret"), "{}", res.output);
        assert!(!res.output.contains("deep"), "{}", res.output);
        assert_eq!(res.output.lines().count(), 1, "{}", res.output);
    }

    // Given the tool with the built-in engine forced, a readable root with an
    //       escaping link, and a link cycle
    // When it searches the root
    // Then it ends without reading what the links lead to
    #[cfg(unix)]
    #[tokio::test]
    async fn grep_tool_with_the_builtin_engine_ignores_links() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(root.join("a.txt"), "needle inside\n").unwrap();
        std::fs::write(outside.join("b.txt"), "needle outside\n").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("out")).unwrap();
        std::os::unix::fs::symlink(&root, root.join("loop")).unwrap();
        let res = super::super::grep::search_with(
            super::super::grep::Engine::Builtin,
            "needle".into(),
            root,
            CancellationToken::new(),
            false,
        )
        .await
        .unwrap();
        assert!(res.output.contains("needle inside"), "{}", res.output);
        assert!(!res.output.contains("outside"), "{}", res.output);
    }

    // Given a search root that is itself a link to a directory
    // When the built-in search runs on the validated, canonical root
    // Then its files are searched
    #[cfg(unix)]
    #[tokio::test]
    async fn grep_builtin_searches_a_linked_root_through_validation() {
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("real");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("a.txt"), "needle\n").unwrap();
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let cx = ctx(tmp.path());
        let resolved = validate_path(&cx.read_roots(), &link).unwrap();
        assert!(
            grep_builtin("needle", &resolved)
                .unwrap()
                .output
                .contains("needle")
        );
    }

    #[tokio::test]
    async fn grep_no_match_is_empty_ok_not_error() {
        let tmp = tempfile::tempdir().unwrap();
        let cx = ctx(tmp.path());
        std::fs::write(tmp.path().join("a.txt"), "nothing relevant\n").unwrap();
        let res = GrepTool
            .call(
                json!({"pattern": "zzznotpresent", "path": tmp.path().to_str().unwrap()}),
                CancellationToken::new(),
                &cx,
            )
            .await
            .unwrap();
        assert_eq!(res.status, ToolStatus::Ok);
        assert!(res.output.is_empty());
    }

    // Given a script another program runs (0755)
    // When `edit` replaces part of it
    // Then the script keeps its mode, so `./deploy.sh` still runs
    #[cfg(unix)]
    #[tokio::test]
    async fn edit_keeps_an_executable_script_executable() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("deploy.sh");
        std::fs::write(&path, "#!/bin/sh\necho old\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        EditTool
            .call(
                json!({"path": path, "old_string": "old", "new_string": "new"}),
                CancellationToken::new(),
                &ctx(dir.path()),
            )
            .await
            .unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755, "edit dropped the script's permissions");
    }

    // Given a folder and the process umask
    // When `write` creates a new file there
    // Then its mode is the one `std::fs::write` gives a file in the same folder
    #[cfg(unix)]
    #[tokio::test]
    async fn write_of_a_new_file_matches_std_fs_write_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let via_tool = dir.path().join("tool.txt");
        let via_std = dir.path().join("std.txt");
        WriteTool
            .call(
                json!({"path": via_tool, "content": "x"}),
                CancellationToken::new(),
                &ctx(dir.path()),
            )
            .await
            .unwrap();
        std::fs::write(&via_std, "x").unwrap();
        let tool_mode = std::fs::metadata(&via_tool).unwrap().permissions().mode() & 0o777;
        let std_mode = std::fs::metadata(&via_std).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            tool_mode, std_mode,
            "write should leave the same mode as std::fs::write"
        );
    }
}
