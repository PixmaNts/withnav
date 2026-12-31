//! Provider-safe definitions and the bounded, cancellable tool-call boundary.
use super::{Server, config::ServerConfig};
use crate::{
    error::ToolError,
    tools::{DEFAULT_MAX_OUTPUT_BYTES, Tool, ToolContext, ToolErrorObj, ToolResult, ToolStatus},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{future::Future, pin::Pin, sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;

const MAX_MEDIA_ITEMS: usize = 4;
const MAX_MEDIA_BASE64_BYTES: usize = 4 * 1024 * 1024;
const MAX_UI_HTML_BYTES: usize = 512 * 1024;

#[derive(Clone)]
pub struct McpTool {
    pub(super) wire: String,
    pub(super) original: String,
    server: Arc<Server>,
    schema: Value,
    pub(super) ui_resource_uri: Option<String>,
    pub(super) ui_url: Option<String>,
    pub(super) kind: Kind,
    pub(crate) declared: Declared,
    /// Keeps the server connected while the tool is held; set where tools are handed out.
    pub(super) lease: Option<tokio::sync::mpsc::Sender<()>>,
}

/// What the server says of a tool beyond what the model is given: nothing here is sent to it, and
/// no permission is decided from it. A host that would call a tool again by itself reads it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Declared {
    /// The server says the tool changes nothing (`readOnlyHint: true`). Its word, not a proof;
    /// without the hint a tool counts as one that may act, as the protocol has it.
    pub(crate) read_only: bool,
    /// SHA-256 of the whole declaration as received, with the id of its server and how it is
    /// configured: command or address, environment and headers. Another one means the tool may be
    /// another.
    pub(crate) digest: String,
}

impl Declared {
    fn of(id: &str, server: &ServerConfig, definition: &Value) -> Self {
        let mut said = vec![
            json!(id),
            json!(server.command),
            json!(server.url),
            definition.clone(),
        ];
        // The environment and the headers choose the account a server reads: without them an
        // approval given for one account served another (2026-12-23). They are digested as
        // written, so a secret held by reference gives its name and never its value. A server
        // that declares neither keeps the digest it had.
        if !server.env.is_empty() || !server.headers.is_empty() {
            said.extend([json!(server.env), json!(server.headers)]);
        }
        Self {
            read_only: definition["annotations"]["readOnlyHint"] == Value::Bool(true),
            digest: hex::encode(Sha256::digest(Value::Array(said).to_string())),
        }
    }
}

/// What a registry tool of a server does: call one of the server's own tools, or reach its
/// resources through the two tools WithNav adds for a server that offers resources.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Call,
    ListResources,
    ReadResource,
}

/// Why a request to the server produced no response the caller can use.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum RequestError {
    Interrupted,
    /// Nothing ran: the send failed before any byte could reach the server, or the server
    /// refused its authorization.
    NotSent,
    Disconnected,
    Timeout,
    /// The server answered with a JSON-RPC error; its code, never its message (which is
    /// server text that may carry anything).
    Rejected(i32),
}

/// Whether the error proves the server ran nothing: a reqwest connect failure or an io
/// `ConnectionRefused` anywhere in the error chain, or a 401/403 that asks for authorization.
/// rmcp 3.11's
/// `StreamableHttpError::Client` carries no `#[source]`, so `source()` stops at the wrapper;
/// the rmcp wrapper is downcast explicitly to reach its inner reqwest or io error.
fn failed_before_send(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut current = Some(error);
    while let Some(error) = current {
        if let Some(reqwest) = error.downcast_ref::<reqwest::Error>()
            && reqwest.is_connect()
        {
            return true;
        }
        if let Some(io) = error.downcast_ref::<std::io::Error>()
            && io.kind() == std::io::ErrorKind::ConnectionRefused
        {
            return true;
        }
        if let Some(dynamic) = error.downcast_ref::<rmcp::transport::DynamicTransportError>()
            && failed_before_send(dynamic.error.as_ref())
        {
            return true;
        }
        if let Some(streamable) = error.downcast_ref::<
            rmcp::transport::streamable_http_client::StreamableHttpError<reqwest::Error>,
        >() {
            match streamable {
                rmcp::transport::streamable_http_client::StreamableHttpError::Client(reqwest)
                    if reqwest.is_connect() =>
                {
                    return true;
                }
                rmcp::transport::streamable_http_client::StreamableHttpError::Io(io)
                    if io.kind() == std::io::ErrorKind::ConnectionRefused =>
                {
                    return true;
                }
                rmcp::transport::streamable_http_client::StreamableHttpError::AuthRequired(_)
                | rmcp::transport::streamable_http_client::StreamableHttpError::InsufficientScope(
                    _,
                ) => return true,
                _ => {}
            }
        }
        current = error.source();
    }
    false
}

fn send_error(error: rmcp::ServiceError) -> RequestError {
    if failed_before_send(&error) {
        RequestError::NotSent
    } else {
        RequestError::Disconnected
    }
}

/// Sends one request under the call's cancellation, the connection's lifetime and an
/// absolute deadline. When the caller gives up first, the server is told to drop the
/// request: rmcp's `RequestHandle` does not cancel on drop.
pub(super) async fn request(
    peer: &rmcp::Peer<rmcp::RoleClient>,
    disconnected: &CancellationToken,
    request: rmcp::model::ClientRequest,
    cancel: &CancellationToken,
    deadline: tokio::time::Instant,
) -> Result<rmcp::model::ServerResult, RequestError> {
    let expired = tokio::time::sleep_until(deadline);
    tokio::pin!(expired);
    let mut handle = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(RequestError::Interrupted),
        _ = disconnected.cancelled() => return Err(RequestError::Disconnected),
        _ = &mut expired => return Err(RequestError::Timeout),
        result = peer.send_cancellable_request(request, rmcp::service::PeerRequestOptions::no_options()) => {
            result.map_err(send_error)?
        }
    };
    let error = tokio::select! {
        biased;
        _ = cancel.cancelled() => RequestError::Interrupted,
        _ = disconnected.cancelled() => RequestError::Disconnected,
        _ = &mut expired => RequestError::Timeout,
        response = &mut handle.rx => {
            return match response {
                Ok(Ok(response)) => Ok(response),
                Ok(Err(rmcp::ServiceError::McpError(error))) => Err(RequestError::Rejected(error.code.0)),
                Ok(Err(error)) => Err(send_error(error)),
                Err(_) => Err(RequestError::Disconnected),
            };
        }
    };
    let _ = tokio::time::timeout(
        Duration::from_millis(100),
        handle.cancel(Some("WithNav call cancelled".into())),
    )
    .await;
    Err(error)
}

pub(super) fn wire_name(server: &str, original: &str) -> String {
    let safe: String = original
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut name = format!("mcp__{server}__{safe}");
    if name.len() > 64 {
        name.truncate(57);
        name.push('_');
        name.push_str(&hex::encode(Sha256::digest(original.as_bytes()))[..6]);
    }
    name
}

/// Keywords whose meaning depends on sibling keywords of the same schema object: merging a
/// `$ref` target with its siblings would change what `additionalProperties: false` or
/// `additionalItems` applies to, so the merged schema would not be the one the server
/// checks.
fn scope_conflict(target: &Value, siblings: &serde_json::Map<String, Value>) -> Result<(), String> {
    const GROUPS: [(&[&str], &[&str]); 2] = [
        (
            &["additionalProperties", "unevaluatedProperties"],
            &["properties", "patternProperties"],
        ),
        (
            &["additionalItems", "unevaluatedItems", "items"],
            &["items", "prefixItems"],
        ),
    ];
    let Some(target) = target.as_object() else {
        return Ok(());
    };
    for (closing, scoped) in GROUPS {
        for (a, b) in [(target, siblings), (siblings, target)] {
            for close in closing {
                for scope in scoped {
                    if close != scope && a.contains_key(*close) && b.contains_key(*scope) {
                        return Err(format!(
                            "$ref merge would change the scope of `{close}` (with `{scope}` on the other side)"
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

pub(super) fn normalize(schema: Value) -> Result<Value, String> {
    fn visit(
        value: &Value,
        root: &Value,
        refs: &mut Vec<String>,
        depth: usize,
    ) -> Result<Value, String> {
        if depth > 64 {
            return Err("schema nesting exceeds 64 levels".into());
        }
        match value {
            Value::Bool(_) => Ok(value.clone()),
            Value::Object(object) => {
                if let Some(reference) = object.get("$ref") {
                    let reference = reference.as_str().ok_or("non-string schema reference")?;
                    if !reference.starts_with("#/") || refs.iter().any(|r| r == reference) {
                        return Err("external or recursive schema reference".into());
                    }
                    let target = root
                        .pointer(&reference[1..])
                        .ok_or("unresolved local schema reference")?;
                    scope_conflict(target, object)?;
                    refs.push(reference.into());
                    let mut resolved = visit(target, root, refs, depth + 1)?;
                    refs.pop();
                    let siblings: serde_json::Map<_, _> = object
                        .iter()
                        .filter(|(k, _)| k.as_str() != "$ref")
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
                    let normalized = visit(&Value::Object(siblings), root, refs, depth + 1)?;
                    // The target may itself be a `$ref` chain: check the keywords it
                    // resolves to, not only the ones written at the first hop.
                    scope_conflict(
                        &resolved,
                        normalized.as_object().ok_or("invalid reference siblings")?,
                    )?;
                    let output = resolved
                        .as_object_mut()
                        .ok_or("reference target is not an object schema")?;
                    // A sibling keyword the target also sets would replace it: the provider
                    // would see fewer constraints than the server checks. Annotations may
                    // replace; constraints only merge when they are new or identical.
                    for (key, value) in
                        normalized.as_object().ok_or("invalid reference siblings")?
                    {
                        let annotation = matches!(
                            key.as_str(),
                            "description" | "title" | "default" | "examples"
                        );
                        match output.get(key) {
                            Some(existing) if !annotation && existing != value => {
                                return Err(format!(
                                    "$ref sibling `{key}` conflicts with the referenced schema"
                                ));
                            }
                            _ => {
                                output.insert(key.clone(), value.clone());
                            }
                        }
                    }
                    return Ok(resolved);
                }
                let mut output = serde_json::Map::new();
                for (key, value) in object {
                    if key == "$schema" {
                        continue;
                    }
                    if matches!(
                        key.as_str(),
                        "properties"
                            | "patternProperties"
                            | "dependentSchemas"
                            | "$defs"
                            | "definitions"
                    ) {
                        let entries = value
                            .as_object()
                            .ok_or("schema properties must be an object")?;
                        let mut properties = serde_json::Map::new();
                        for (name, schema) in entries {
                            properties.insert(name.clone(), visit(schema, root, refs, depth + 1)?);
                        }
                        if !matches!(key.as_str(), "$defs" | "definitions") {
                            output.insert(key.clone(), Value::Object(properties));
                        }
                        continue;
                    }
                    let normalized = match key.as_str() {
                        "items"
                        | "additionalProperties"
                        | "not"
                        | "contains"
                        | "propertyNames"
                        | "if"
                        | "then"
                        | "else" => visit(value, root, refs, depth + 1)?,
                        "prefixItems" | "allOf" | "anyOf" | "oneOf" => {
                            let entries = value
                                .as_array()
                                .ok_or("schema composition must be an array")?;
                            Value::Array(
                                entries
                                    .iter()
                                    .map(|entry| visit(entry, root, refs, depth + 1))
                                    .collect::<Result<_, _>>()?,
                            )
                        }
                        "required" => {
                            if !value
                                .as_array()
                                .is_some_and(|entries| entries.iter().all(Value::is_string))
                            {
                                return Err("required must be an array of strings".into());
                            }
                            value.clone()
                        }
                        "type" => {
                            let valid = |v: &Value| {
                                v.as_str().is_some_and(|t| {
                                    matches!(
                                        t,
                                        "object"
                                            | "array"
                                            | "string"
                                            | "number"
                                            | "integer"
                                            | "boolean"
                                            | "null"
                                    )
                                })
                            };
                            if !valid(value)
                                && !value.as_array().is_some_and(|entries| {
                                    !entries.is_empty() && entries.iter().all(valid)
                                })
                            {
                                return Err("invalid schema type".into());
                            }
                            value.clone()
                        }
                        // These are instance data, never schemas; preserve even a literal $ref.
                        "default" | "const" | "examples" => value.clone(),
                        "enum" => {
                            if !value.as_array().is_some_and(|entries| !entries.is_empty()) {
                                return Err("enum must be a nonempty array".into());
                            }
                            value.clone()
                        }
                        "minLength" | "maxLength" | "minItems" | "maxItems" | "minProperties"
                        | "maxProperties" => {
                            if value.as_u64().is_none() {
                                return Err(format!("{key} must be a non-negative integer"));
                            }
                            value.clone()
                        }
                        "minimum" | "maximum" | "exclusiveMinimum" | "exclusiveMaximum"
                        | "multipleOf" => {
                            if !value.is_number() {
                                return Err(format!("{key} must be a number"));
                            }
                            value.clone()
                        }
                        "pattern" | "format" | "description" | "title" => {
                            if !value.is_string() {
                                return Err(format!("{key} must be a string"));
                            }
                            // Format values are dialect-specific; validate but omit for providers.
                            if key == "format" {
                                continue;
                            }
                            value.clone()
                        }
                        "uniqueItems" => {
                            if !value.is_boolean() {
                                return Err("uniqueItems must be a boolean".into());
                            }
                            value.clone()
                        }
                        _ => continue,
                    };
                    output.insert(key.clone(), normalized);
                }
                Ok(Value::Object(output))
            }
            _ => Err("schema must be an object or boolean".into()),
        }
    }
    let mut output = visit(&schema, &schema, &mut vec![], 0)?;
    let object = output
        .as_object_mut()
        .ok_or("input schema must be an object")?;
    if object.contains_key("oneOf") || object.contains_key("anyOf") || object.contains_key("allOf")
    {
        return Err("root schema composition cannot be normalized safely".into());
    }
    if object.get("type").is_some_and(|t| t != "object") {
        return Err("input schema describes non-object arguments".into());
    }
    object.insert("type".into(), json!("object"));
    Ok(output)
}

/// Largest redacted `structuredContent` kept, serialised. It is copied into the result metadata
/// that every client receives and every event log stores.
const MAX_STRUCTURED_BYTES: usize = 4 * 1024 * 1024;

/// Bytes one result may carry beyond its text, all kinds together: serialised structured
/// content, preview media (base64 or SVG text) and decoded model images. The per-item and
/// per-kind caps alone allow four 4 MiB previews plus four 9 MiB images plus unbounded
/// structured content. Structured content is charged first (an MCP App reads it), then each
/// block in order, its model image before its preview. `mcp_ui.html` and the text output have
/// their own caps and are not counted.
const MAX_RESULT_PAYLOAD_BYTES: usize = 8 * 1024 * 1024;

/// Most omission notes written into one output, the rest counted in one line. They go last,
/// into the tail that output truncation keeps (about 32 KiB): a server sending thousands of bad
/// blocks must not push the first notes, structured content's included, out of it.
const MAX_OMISSION_NOTES: usize = 8;

/// Why a value was not serialised within a limit.
#[derive(Debug, PartialEq)]
pub(super) enum JsonLimit {
    TooLarge,
    Invalid,
}

/// Serialises `value` as JSON, stopping as soon as it passes `limit` bytes so an oversized value
/// is never copied whole. With `keep` false nothing is buffered: only the length is returned.
pub(super) fn json_within(
    value: &impl serde::Serialize,
    limit: usize,
    keep: bool,
) -> Result<(usize, Vec<u8>), JsonLimit> {
    struct Capped {
        len: usize,
        limit: usize,
        keep: bool,
        bytes: Vec<u8>,
    }
    impl std::io::Write for Capped {
        fn write(&mut self, chunk: &[u8]) -> std::io::Result<usize> {
            self.len = self.len.saturating_add(chunk.len());
            if self.len > self.limit {
                return Err(std::io::Error::other("over the limit"));
            }
            if self.keep {
                self.bytes.extend_from_slice(chunk);
            }
            Ok(chunk.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut out = Capped {
        len: 0,
        limit,
        keep,
        bytes: vec![],
    };
    match serde_json::to_writer(&mut out, value) {
        Ok(()) => Ok((out.len, out.bytes)),
        Err(_) if out.len > limit => Err(JsonLimit::TooLarge),
        Err(_) => Err(JsonLimit::Invalid),
    }
}

fn mib(bytes: usize) -> usize {
    bytes / (1024 * 1024)
}

/// The type a client should render these bytes as, decided from the bytes alone: a server's
/// declared `mimeType` is a claim, and a preview typed from it fails or misrenders when it is
/// wrong. `None` for anything that is not one of the image types clients draw.
fn sniff_media_type(bytes: &[u8]) -> Option<&'static str> {
    use imagesize::ImageType;
    match imagesize::image_type(bytes) {
        Ok(ImageType::Png) => Some("image/png"),
        Ok(ImageType::Jpeg) => Some("image/jpeg"),
        Ok(ImageType::Gif) => Some("image/gif"),
        Ok(ImageType::Webp) => Some("image/webp"),
        Ok(_) => None,
        Err(_) => {
            crate::session::attachments::svg::is_svg_document(bytes).then_some("image/svg+xml")
        }
    }
}

/// The previews, model images and omission notes of one result, under one byte budget.
struct Payload {
    media: Vec<Value>,
    images: Vec<Vec<u8>>,
    omitted: Vec<String>,
    left: usize,
}

impl Payload {
    fn charge(&mut self, bytes: usize) -> bool {
        let fits = bytes <= self.left;
        if fits {
            self.left -= bytes;
        }
        fits
    }

    fn over_budget(&mut self, what: &str) {
        self.omitted.push(format!(
            "[{what} omitted: over the {} MiB budget for one result]",
            mib(MAX_RESULT_PAYLOAD_BYTES)
        ));
    }

    fn add_svg(&mut self, svg: String) {
        if self.media.len() >= MAX_MEDIA_ITEMS {
            return;
        }
        if self.charge(svg.len()) {
            self.media
                .push(json!({"mime_type": "image/svg+xml", "svg": svg}));
        } else {
            self.over_budget("SVG preview");
        }
    }

    /// Decodes one base64 image once, in the standard alphabet (RFC 4648 §4, the one MCP
    /// specifies and the only one a `data:` URL decodes), for the model and for a preview typed
    /// from its bytes. The model image is typed later from its bytes too, never from the
    /// declared `mimeType`. The image count and the byte budgets are checked on the decoded
    /// size computed from the base64 length, so a block past them is never decoded for the
    /// model. The error says why the model did not get it.
    fn add_image(
        &mut self,
        data: Option<&str>,
        model: bool,
        preview: bool,
        redact: &dyn Fn(&str) -> String,
    ) -> Result<(), String> {
        use base64::Engine as _;
        let data = data.ok_or("no data")?.trim();
        if data.len() > MAX_IMAGE_BLOCK_BASE64 {
            return Err(format!("{} bytes, too large to keep", data.len() / 4 * 3));
        }
        // Padded base64 comes in groups of four with at most two `=`: anything else is refused
        // before the size is estimated, so a block of padding cannot pass the budget as zero
        // bytes and still make the decoder allocate its full output buffer.
        if data.len() % 4 != 0 {
            return Err("not valid base64".into());
        }
        let padding = data.bytes().rev().take_while(|b| *b == b'=').count().min(2);
        let decoded_len = (data.len() / 4 * 3).saturating_sub(padding);
        let kept_bytes = self.images.iter().map(Vec::len).sum();
        let mut refused = None;
        if model {
            refused = crate::tools::tool_image_refusal(self.images.len(), kept_bytes, decoded_len)
                .map(|reason| format!("not kept, {reason}"))
                .or_else(|| {
                    (decoded_len > self.left).then(|| {
                        format!(
                            "not kept, over the {} MiB budget for one result",
                            mib(MAX_RESULT_PAYLOAD_BYTES)
                        )
                    })
                });
        }
        let to_model = model && refused.is_none();
        let to_preview = preview
            && self.media.len() < MAX_MEDIA_ITEMS
            && !data.is_empty()
            && data.len() <= MAX_MEDIA_BASE64_BYTES
            && redact(data) == data;
        if !to_model && !to_preview {
            return refused.map_or(Ok(()), Err);
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|_| "not valid base64".to_string())?;
        let media_type = to_preview.then(|| sniff_media_type(&bytes)).flatten();
        if to_model {
            // Canonical padding makes the decoded length the estimate checked above.
            let charged = self.charge(bytes.len());
            debug_assert!(charged, "the budget was checked on the decoded length");
            self.images.push(bytes);
        }
        if let Some(media_type) = media_type {
            if self.charge(data.len()) {
                self.media
                    .push(json!({"mime_type": media_type, "data": data}));
            } else {
                self.over_budget("image preview");
            }
        }
        refused.map_or(Ok(()), Err)
    }
}

/// The note left where structured content over the bound was refused.
fn structured_too_large() -> String {
    format!(
        "[structured content omitted: larger than {} MiB]",
        mib(MAX_STRUCTURED_BYTES)
    )
}

/// Redacts `structuredContent` and measures it, before and after redaction (a replacement can
/// be longer than the secret it hides). `Err` is the note naming why it was dropped.
fn bounded_structured(structured: &Value, secrets: &[String]) -> Result<(Value, usize), String> {
    let invalid = |error| match error {
        JsonLimit::TooLarge => structured_too_large(),
        JsonLimit::Invalid => "[structured content omitted: not serialisable]".to_string(),
    };
    json_within(structured, MAX_STRUCTURED_BYTES, false).map_err(invalid)?;
    let redacted = super::redaction::redact_value(structured, secrets);
    let (len, _) = json_within(&redacted, MAX_STRUCTURED_BYTES, false).map_err(invalid)?;
    Ok((redacted, len))
}

pub(super) fn extract_ui_resource_uri(meta: &Value) -> Option<String> {
    meta["ui"]["resourceUri"]
        .as_str()
        .or_else(|| meta["ui/resourceUri"].as_str())
        .filter(|uri| uri.starts_with("ui://") && uri.len() <= 512)
        .map(ToOwned::to_owned)
}

pub(super) fn extract_ui_url(meta: &Value) -> Option<String> {
    meta["ui"]["url"]
        .as_str()
        .or_else(|| meta["ui/url"].as_str())
        .filter(|url| {
            (url.starts_with("http://") || url.starts_with("https://")) && url.len() <= 512
        })
        .map(ToOwned::to_owned)
}

/// Converts a `tools/call` result to a bounded tool result. Structured content is redacted
/// as a value before it is serialised: serialisation escapes newlines, quotes and
/// backslashes, so a raw-value text replacement afterwards would miss such a secret.
pub(super) fn convert(
    value: &Value,
    server: &str,
    original: &str,
    secrets: &[String],
) -> ToolResult {
    let redact = |text: &str| super::redaction::redact(text, secrets);
    let content = value["content"].as_array();
    let has_text = content.is_some_and(|blocks| blocks.iter().any(|b| b["type"] == "text"));
    let mut parts = vec![];
    let mut payload = Payload {
        media: vec![],
        images: vec![],
        omitted: vec![],
        left: MAX_RESULT_PAYLOAD_BYTES,
    };
    // Charged before any block: an MCP App reads its state from it.
    let redacted_structured = match value.get("structuredContent").filter(|v| !v.is_null()) {
        None => None,
        Some(structured) => match bounded_structured(structured, secrets) {
            Ok((redacted, len)) if payload.charge(len) => Some(redacted),
            Ok(_) => {
                payload.over_budget("structured content");
                None
            }
            Err(note) => {
                payload.omitted.push(note);
                None
            }
        },
    };
    let mut resource_uri =
        extract_ui_resource_uri(&value["_meta"]).filter(|uri| redact(uri) == *uri);
    let mut ui_url = extract_ui_url(&value["_meta"]).filter(|url| redact(url) == *url);
    let mut ui_html: Option<String> = None;
    if let Some(blocks) = content {
        for block in blocks {
            match block["type"].as_str().unwrap_or("") {
                "text" => {
                    let text = block["text"].as_str().unwrap_or("");
                    parts.push(text.to_string());
                    let trimmed = text.trim();
                    if payload.media.len() < MAX_MEDIA_ITEMS
                        && trimmed.len() <= MAX_UI_HTML_BYTES
                        && crate::session::attachments::svg::is_svg_document(trimmed.as_bytes())
                    {
                        payload.add_svg(redact(trimmed));
                    }
                }
                "resource_link" => parts.push(format!(
                    "{} ({})",
                    block["uri"].as_str().unwrap_or(""),
                    block["name"].as_str().unwrap_or("")
                )),
                "image" => {
                    let mime = block["mimeType"].as_str().unwrap_or("unknown");
                    // Decoded for the model; the note stays only when it could not be.
                    if let Err(note) =
                        payload.add_image(block["data"].as_str(), true, true, &redact)
                    {
                        payload.omitted.push(format!("[image: {mime}, {note}]"));
                    }
                }
                "audio" => {
                    let bytes = block["data"].as_str().map_or(0, |data| {
                        (data.len().saturating_mul(3) / 4)
                            .saturating_sub(data.chars().rev().take_while(|c| *c == '=').count())
                    });
                    parts.push(format!(
                        "[audio: {}, {bytes} bytes]",
                        block["mimeType"].as_str().unwrap_or("unknown")
                    ));
                }
                "resource" => {
                    let res = &block["resource"];
                    let uri = res["uri"].as_str().unwrap_or("");
                    let mime = res["mimeType"].as_str().unwrap_or("");
                    // A screenshot can also come as an embedded resource with an image type.
                    if mime.starts_with("image/") && res["blob"].is_string() {
                        let preview = !uri.starts_with("ui://");
                        if let Err(note) =
                            payload.add_image(res["blob"].as_str(), true, preview, &redact)
                        {
                            payload
                                .omitted
                                .push(format!("[embedded image omitted: {note}]"));
                        }
                    } else {
                        parts.push("[embedded resource omitted]".into());
                    }
                    if uri.starts_with("ui://") || mime.starts_with("text/html") {
                        if resource_uri.is_none()
                            && uri.starts_with("ui://")
                            && uri.len() <= 512
                            && redact(uri) == uri
                        {
                            resource_uri = Some(uri.to_owned());
                        }
                        if ui_html.is_none()
                            && let Some(html) = res["text"].as_str()
                            && html.len() <= MAX_UI_HTML_BYTES
                        {
                            ui_html = Some(redact(html));
                        }
                    } else if mime == "image/svg+xml"
                        && !res["blob"].is_string()
                        && payload.media.len() < MAX_MEDIA_ITEMS
                        && let Some(svg) = res["text"].as_str()
                        && svg.len() <= MAX_UI_HTML_BYTES
                        && crate::session::attachments::svg::is_svg_document(svg.as_bytes())
                    {
                        payload.add_svg(redact(svg));
                    }
                }
                _ => parts.push("[unsupported MCP content]".into()),
            }
        }
    }
    if !has_text && let Some(structured) = &redacted_structured {
        parts.push(serde_json::to_string_pretty(structured).unwrap_or_default());
    }
    if let Some(structured) = &redacted_structured {
        let board = &structured["excalidashBoard"];
        if let Some(data_url) = board["png"].as_str().or_else(|| structured["png"].as_str())
            && let Some(b64) = data_url.strip_prefix("data:image/png;base64,")
        {
            // A preview only: the board image is not a model image, a bad one is just skipped.
            let _ = payload.add_image(Some(b64), false, true, &redact);
        }
        if ui_url.is_none()
            && let Some(url) = board["url"].as_str().or_else(|| structured["url"].as_str())
            && (url.starts_with("http://") || url.starts_with("https://"))
            && url.len() <= 512
        {
            ui_url = Some(url.to_owned());
        }
    }
    // Last and few, so the bounded output's kept tail always names what was dropped.
    if payload.omitted.len() > MAX_OMISSION_NOTES {
        let more = payload.omitted.len() - MAX_OMISSION_NOTES;
        payload.omitted.truncate(MAX_OMISSION_NOTES);
        payload.omitted.push(format!("[{more} more items omitted]"));
    }
    parts.append(&mut payload.omitted);
    let Payload { media, images, .. } = payload;
    let mut result = ToolResult::bounded_ok(&redact(&parts.join("\n")), DEFAULT_MAX_OUTPUT_BYTES);
    if value["isError"] == true {
        result.status = ToolStatus::Error;
        result.error = Some(ToolErrorObj {
            code: "mcp_tool_error".into(),
            plugin_id: Some(server.into()),
            message: if result.output.is_empty() {
                "MCP tool failed".into()
            } else {
                result.output.clone()
            },
        });
    }
    let redacted_tool = redact(original);
    let mut metadata = json!({"mcp_server": server, "mcp_tool": redacted_tool});
    if let Some(structured) = redacted_structured {
        metadata["mcp_structured"] = structured;
    }
    if !media.is_empty() {
        metadata["mcp_media"] = Value::Array(media);
    }
    if resource_uri.is_some() || ui_html.is_some() || ui_url.is_some() {
        let mut ui = json!({"server": server, "tool": redacted_tool});
        if let Some(uri) = resource_uri.take() {
            ui["resource_uri"] = Value::String(uri);
        }
        if let Some(html) = ui_html.take() {
            ui["html"] = Value::String(html);
        }
        if let Some(url) = ui_url.take() {
            ui["url"] = Value::String(url);
        }
        metadata["mcp_ui"] = ui;
    }
    result.metadata = metadata;
    for (at, bytes) in images.into_iter().enumerate() {
        result.images.push(crate::tools::ToolImage {
            name: format!("{}-{}.img", redacted_tool, at + 1),
            bytes,
        });
    }
    result
}

/// Largest base64 image block decoded, in characters: 12 MiB, about 9 MiB of image. Bigger
/// blocks are not decoded at all, so a server cannot make the agent allocate unbounded memory.
const MAX_IMAGE_BLOCK_BASE64: usize = 12 * 1024 * 1024;

impl McpTool {
    pub(crate) fn server_id(&self) -> &str {
        &self.server.id
    }
    /// The tool's name on its server.
    pub(crate) fn original_name(&self) -> &str {
        &self.original
    }
    /// Builds a provider-safe tool. Errors name the tool redacted. A tool whose name carries
    /// a configured secret is refused rather than renamed: its name would be sent back to
    /// the server on every call, and any rename would still derive from the secret.
    pub(super) fn new(server: Arc<Server>, definition: rmcp::model::Tool) -> Result<Self, String> {
        let original = definition.name.to_string();
        let secrets = server.secrets();
        if server.redact(&original) != original {
            return Err(format!(
                "{}: tool name contains a configured secret",
                server.redact(&original)
            ));
        }
        let raw_def = serde_json::to_value(&definition).unwrap_or_default();
        let ui_resource_uri =
            extract_ui_resource_uri(&raw_def["_meta"]).filter(|uri| server.redact(uri) == *uri);
        let ui_url = extract_ui_url(&raw_def["_meta"])
            .or_else(|| {
                let is_excalidraw = server.id == "excalidraw"
                    || server
                        .config
                        .command
                        .iter()
                        .any(|c| c.contains("excalidraw"));
                is_excalidraw.then(|| {
                    server
                        .config
                        .env
                        .get("EXPRESS_SERVER_URL")
                        .cloned()
                        .unwrap_or_else(|| "http://127.0.0.1:3000".to_string())
                })
            })
            .filter(|url| {
                (url.starts_with("http://") || url.starts_with("https://"))
                    && url.len() <= 512
                    && server.redact(url) == *url
            });
        let parameters = normalize(Value::Object((*definition.input_schema).clone()))
            .map_err(|e| format!("{original}: {e}"))?;
        let parameters = super::redaction::redact_value(&parameters, &secrets);
        let wire = wire_name(&server.id, &original);
        let declared = Declared::of(&server.id, &server.config, &raw_def);
        let description =
            super::redaction::redact(definition.description.as_deref().unwrap_or(""), &secrets);
        let schema = json!({"description": format!("[mcp:{}] {description}", server.id), "parameters": parameters});
        Ok(Self {
            wire,
            original,
            server,
            schema,
            ui_resource_uri,
            ui_url,
            kind: Kind::Call,
            declared,
            lease: None,
        })
    }

    /// A tool WithNav adds to a server (`original` is its local name, such as
    /// `read_resource`), described for the model and bound to the server's connection.
    pub(super) fn added(
        server: Arc<Server>,
        original: &str,
        kind: Kind,
        description: &str,
        parameters: Value,
    ) -> Self {
        let schema = json!({"description": format!("[mcp:{}] {description}", server.id), "parameters": parameters});
        Self {
            wire: wire_name(&server.id, original),
            original: original.to_owned(),
            server,
            schema,
            ui_resource_uri: None,
            ui_url: None,
            kind,
            declared: Declared::default(),
            lease: None,
        }
    }

    /// Whether its server was replaced or removed since it was handed out.
    pub(super) fn retired(&self) -> bool {
        self.server.lease().is_none()
    }

    pub(super) fn server(&self) -> &Arc<Server> {
        &self.server
    }

    /// The live connection, or `None` when the server is not ready.
    pub(super) fn connection(&self) -> Option<(rmcp::Peer<rmcp::RoleClient>, CancellationToken)> {
        if self.server.withdrawn() {
            return None;
        }
        self.server
            .ready
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            // A turn can outlive a reconnect. A scoped tool from the old registry
            // must not send a call until the new connection advertises that exact tool, and
            // still declares a read to be one: its host may send a read again by itself.
            .filter(|ready| {
                self.server.tool_allowlist.is_none()
                    || ready.tools.iter().any(|tool| {
                        tool.original == self.original
                            && (tool.declared.read_only || !self.declared.read_only)
                    })
            })
            .map(|r| (r.peer.clone(), r.disconnected.clone()))
    }

    /// `result` of a request that was sent and got no usable answer.
    fn unanswered(result: ToolResult) -> ToolResult {
        ToolResult {
            unanswered: true,
            ..result
        }
    }

    /// The tool result for a request that produced no usable response.
    pub(super) fn failure(&self, error: RequestError) -> ToolResult {
        match error {
            RequestError::Interrupted => ToolResult::interrupted().with_metadata(self.metadata()),
            RequestError::NotSent | RequestError::Disconnected => {
                self.error("mcp_disconnected", "MCP server is disconnected")
            }
            RequestError::Timeout => self.error("mcp_timeout", "MCP tool call timed out"),
            RequestError::Rejected(_) => {
                self.error("mcp_tool_error", "MCP server rejected the call")
            }
        }
    }

    pub(super) fn error(&self, code: &str, message: &str) -> ToolResult {
        let mut result =
            ToolResult::bounded_ok(&self.server.redact(message), DEFAULT_MAX_OUTPUT_BYTES);
        result.status = ToolStatus::Error;
        result.error = Some(ToolErrorObj {
            code: code.into(),
            plugin_id: Some(self.server.id.clone()),
            message: result.output.clone(),
        });
        result.with_metadata(self.metadata())
    }

    /// Published with every result; the name is redacted like any other server text.
    pub(super) fn metadata(&self) -> Value {
        json!({"mcp_server": self.server.id, "mcp_tool": self.server.redact(&self.original)})
    }

    fn attach_ui(&self, mut result: ToolResult) -> ToolResult {
        if self.ui_resource_uri.is_none() && self.ui_url.is_none() {
            return result;
        }
        let ui = result.metadata["mcp_ui"]
            .as_object()
            .cloned()
            .unwrap_or_default();
        let mut merged = serde_json::Map::from_iter([
            ("server".into(), json!(self.server.id)),
            ("tool".into(), json!(self.server.redact(&self.original))),
        ]);
        merged.extend(ui);
        if !merged.contains_key("resource_uri")
            && let Some(uri) = &self.ui_resource_uri
        {
            merged.insert("resource_uri".into(), json!(uri));
        }
        if !merged.contains_key("url")
            && let Some(url) = &self.ui_url
        {
            merged.insert("url".into(), json!(url));
        }
        result.metadata["mcp_ui"] = Value::Object(merged);
        result
    }
}

/// The text of a direct call's reply ([`DirectOutcome::Answered`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectText {
    /// Its text blocks joined by line breaks, redacted as a session's output is.
    pub text: String,
    /// Only the beginning is here: the whole text exceeds what one reply may hand over.
    pub cut: bool,
}

/// What one direct call of an admitted tool came to ([`McpTool::call_direct`]). Only
/// [`DirectOutcome::NotSent`] proves the server ran nothing; the variants say what is
/// known, never whether the tool changed anything: that is the caller's to classify.
#[derive(Debug, Clone, PartialEq)]
pub enum DirectOutcome {
    /// The server is not connected now, or its connection no longer advertises this tool, so no
    /// request was sent; or it refused the request's authorization. Nothing ran.
    NotSent,
    /// The server answered the call. `structured` is its `structuredContent`, or when that is
    /// absent or null and the reply is not an error, the JSON object a single text block holds;
    /// redacted and bounded as a session's structured content is. `None` when it sent none, or
    /// when it was dropped, and then `omitted` says why. `text` is the text blocks of a reply
    /// that is not an error, whatever `structured` holds; `None` without any text block.
    /// `is_error` is the server's own `isError`.
    Answered {
        structured: Option<Value>,
        text: Option<DirectText>,
        is_error: bool,
        omitted: Option<String>,
    },
    /// The server refused the request with a JSON-RPC error: its code, never its message.
    Rejected(i32),
    /// The request may have reached the server and no usable answer came back.
    Unknown(UnknownOutcome),
}

/// Why a sent call has no known outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnknownOutcome {
    Timeout,
    Disconnected,
    Interrupted,
    /// An answer arrived that is not a tool result.
    InvalidResponse,
}

impl McpTool {
    /// The server that offers this tool, the tool's own name there and what it says of itself;
    /// `None` for the two resource tools WithNav adds.
    pub fn described(&self) -> Option<(&str, &str, &Value)> {
        (self.kind == Kind::Call).then(|| {
            (
                self.server.id.as_str(),
                self.original.as_str(),
                &self.schema,
            )
        })
    }

    /// Whether its server declares that this tool changes nothing, and the digest of that server
    /// and of the whole declaration: a host that calls it by itself compares both.
    pub fn declared(&self) -> (bool, &str) {
        (self.declared.read_only, &self.declared.digest)
    }

    /// Whether its server is a command the host starts itself: only such a server can read a
    /// path of this machine.
    pub fn runs_locally(&self) -> bool {
        !self.server.config.command.is_empty() && self.server.config.url.is_empty()
    }

    /// The provider-facing name of this tool.
    pub fn wire(&self) -> &str {
        self.name()
    }

    /// Calls this server tool once with `arguments`, outside any conversation, under the
    /// server's call timeout and `cancel`: the same request, deadline and cancellation a
    /// session's call sends. Deciding whether the call may run is the caller's.
    pub async fn call_direct(
        &self,
        arguments: serde_json::Map<String, Value>,
        cancel: &CancellationToken,
    ) -> DirectOutcome {
        if self.kind != Kind::Call {
            return DirectOutcome::NotSent;
        }
        let Some((peer, disconnected)) = self.connection() else {
            return DirectOutcome::NotSent;
        };
        let params = rmcp::model::CallToolRequestParams::new(self.original.clone())
            .with_arguments(arguments);
        let call =
            rmcp::model::ClientRequest::CallToolRequest(rmcp::model::CallToolRequest::new(params));
        let deadline =
            tokio::time::Instant::now() + Duration::from_millis(self.server.config.call_timeout_ms);
        let response = match request(&peer, &disconnected, call, cancel, deadline).await {
            Ok(response) => response,
            Err(RequestError::Rejected(code)) => return DirectOutcome::Rejected(code),
            Err(RequestError::Timeout) => return DirectOutcome::Unknown(UnknownOutcome::Timeout),
            Err(RequestError::NotSent) => return DirectOutcome::NotSent,
            Err(RequestError::Disconnected) => {
                return DirectOutcome::Unknown(UnknownOutcome::Disconnected);
            }
            Err(RequestError::Interrupted) => {
                return DirectOutcome::Unknown(UnknownOutcome::Interrupted);
            }
        };
        let Ok(value) = serde_json::to_value(response) else {
            return DirectOutcome::Unknown(UnknownOutcome::InvalidResponse);
        };
        if !value.get("content").is_some_and(Value::is_array) {
            return DirectOutcome::Unknown(UnknownOutcome::InvalidResponse);
        }
        let is_error = value.get("isError") == Some(&Value::Bool(true));
        let (structured, omitted) = direct_structured(&value, is_error, &self.server.secrets());
        DirectOutcome::Answered {
            structured,
            text: direct_text(&value, is_error, &self.server.secrets()),
            is_error,
            omitted,
        }
    }
}

/// The text blocks of a direct call's reply, joined by line breaks: redacted first, so a secret
/// at the limit is never left in halves, then cut to the size of a session's output. An error's
/// text is the server's own message, which a direct caller is not given.
fn direct_text(value: &Value, is_error: bool, secrets: &[String]) -> Option<DirectText> {
    if is_error {
        return None;
    }
    let blocks: Vec<&str> = value["content"]
        .as_array()?
        .iter()
        .filter(|block| block["type"] == "text")
        .filter_map(|block| block["text"].as_str())
        .collect();
    if blocks.is_empty() {
        return None;
    }
    let mut text = super::redaction::redact(&blocks.join("\n"), secrets);
    let cut = text.len() > DEFAULT_MAX_OUTPUT_BYTES;
    text.truncate(text.floor_char_boundary(DEFAULT_MAX_OUTPUT_BYTES));
    Some(DirectText { text, cut })
}

/// The structured reply of a direct call: its `structuredContent`, or when that is absent or
/// null and the reply is not an error, the JSON object a single text block holds; redacted and
/// bounded as a session's structured content is. A reply that sent `structuredContent` never
/// falls back to its text, even when that content was dropped. `omitted` says why a value was
/// dropped.
fn direct_structured(
    value: &Value,
    is_error: bool,
    secrets: &[String],
) -> (Option<Value>, Option<String>) {
    if let Some(structured) = value.get("structuredContent").filter(|v| !v.is_null()) {
        return match bounded_structured(structured, secrets) {
            Ok((redacted, _)) => (Some(redacted), None),
            Err(note) => (None, Some(note)),
        };
    }
    if is_error {
        return (None, None);
    }
    let Some([block]) = value
        .get("content")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
    else {
        return (None, None);
    };
    if block["type"] != "text" {
        return (None, None);
    }
    let Some(text) = block["text"].as_str() else {
        return (None, None);
    };
    // Bound the text before parsing: a large reply must not be handed to the JSON parser.
    if text.len() > MAX_STRUCTURED_BYTES {
        return (None, Some(structured_too_large()));
    }
    let Ok(parsed) = serde_json::from_str::<Value>(text) else {
        return (None, None);
    };
    if !parsed.is_object() {
        return (None, None);
    }
    match bounded_structured(&parsed, secrets) {
        Ok((redacted, _)) => (Some(redacted), None),
        Err(note) => (None, Some(note)),
    }
}

impl Tool for McpTool {
    fn only_reads(&self) -> bool {
        self.declared.read_only
    }
    fn name(&self) -> &str {
        &self.wire
    }
    fn schema(&self) -> Value {
        self.schema.clone()
    }
    fn call<'a>(
        &'a self,
        args: Value,
        cancel: CancellationToken,
        _cx: &'a ToolContext,
    ) -> Pin<Box<dyn Future<Output = Result<ToolResult, ToolError>> + Send + 'a>> {
        Box::pin(async move {
            if self.kind != Kind::Call {
                return Ok(super::resource::run(self, &args, &cancel).await);
            }
            let Some(arguments) = args.as_object() else {
                return Ok(self.error("invalid_args", "MCP arguments must be an object"));
            };
            let Some((peer, disconnected)) = self.connection() else {
                return Ok(self.error("mcp_disconnected", "MCP server is disconnected"));
            };
            let params = rmcp::model::CallToolRequestParams::new(self.original.clone())
                .with_arguments(arguments.clone());
            let call = rmcp::model::ClientRequest::CallToolRequest(
                rmcp::model::CallToolRequest::new(params),
            );
            let deadline = tokio::time::Instant::now()
                + Duration::from_millis(self.server.config.call_timeout_ms);
            Ok(
                match request(&peer, &disconnected, call, &cancel, deadline).await {
                    Ok(response) => match serde_json::to_value(response) {
                        Ok(value) => {
                            let mut result = convert(
                                &value,
                                &self.server.id,
                                &self.original,
                                &self.server.secrets(),
                            );
                            if self.server.tool_allowlist.is_none() {
                                self.attach_ui(result)
                            } else {
                                // Tool-only hosts must not publish an app URL or HTML
                                // from an otherwise permitted tool result.
                                if let Some(metadata) = result.metadata.as_object_mut() {
                                    metadata.remove("mcp_ui");
                                }
                                result
                            }
                        }
                        Err(_) => Self::unanswered(
                            self.error("mcp_tool_error", "invalid MCP tool result"),
                        ),
                    },
                    Err(error @ (RequestError::Timeout | RequestError::Disconnected)) => {
                        Self::unanswered(self.failure(error))
                    }
                    Err(error) => self.failure(error),
                },
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::attachments::fixtures;

    fn b64(bytes: &[u8]) -> String {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    const MIB: usize = 1024 * 1024;

    #[test]
    fn a_self_closing_svg_is_a_preview_and_text_merely_mentioning_svg_is_not() {
        for svg in [
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\"/>",
            "<svg aria-label=\"a>b\"/>",
            "<?xml version=\"1.0\"?><svg viewBox=\"0 0 1 1\"><rect/></svg>",
        ] {
            let result = convert(
                &json!({"content":[{"type":"text","text":format!("  {svg}\n")}]}),
                "s",
                "t",
                &[],
            );
            assert_eq!(
                result.metadata["mcp_media"],
                json!([{"mime_type": "image/svg+xml", "svg": svg}]),
                "{svg}"
            );
        }
        for text in [
            "<svgfoo/>",
            "<svg width=\"1\">",
            "<html><svg/></html>",
            "see <svg/> here",
        ] {
            let result = convert(
                &json!({"content":[{"type":"text","text":text}]}),
                "s",
                "t",
                &[],
            );
            assert!(result.metadata.get("mcp_media").is_none(), "{text}");
        }
    }

    // Given image payloads whose declared type disagrees with their bytes
    // Then every preview is typed from the bytes, and bytes of no image type are not previewed
    #[test]
    fn a_preview_is_typed_from_its_bytes_not_its_declared_type() {
        let png = b64(&fixtures::png(2, 2));
        let gif = b64(&fixtures::gif(2, 2));
        let jpeg = b64(&fixtures::jpeg(2, 2));
        let svg = b64(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>");
        let value = json!({
            "content": [
                {"type": "image", "mimeType": "image/jpeg", "data": png},
                {"type": "resource", "resource": {"uri": "x://a", "mimeType": "image/png", "blob": gif}},
                {"type": "image", "mimeType": "image/png", "data": svg},
                {"type": "image", "mimeType": "image/png", "data": "AAAA"},
            ],
            "structuredContent": {"png": format!("data:image/png;base64,{jpeg}")},
        });
        let result = convert(&value, "s", "t", &[]);
        let types: Vec<_> = result.metadata["mcp_media"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["mime_type"].as_str().unwrap())
            .collect();
        assert_eq!(
            types,
            ["image/png", "image/gif", "image/svg+xml", "image/jpeg"]
        );
        // The model still gets every decodable block; its type is decided from the bytes later.
        assert_eq!(result.images.len(), 4);
        // A byte-order mark before the root element is still an SVG document.
        assert_eq!(
            sniff_media_type("\u{feff}<svg xmlns=\"http://www.w3.org/2000/svg\"/>".as_bytes()),
            Some("image/svg+xml")
        );
    }

    // Given the same image in the URL-safe and in the standard base64 alphabet
    // Then the URL-safe one is neither previewed nor given to the model, and says why
    #[test]
    fn only_the_standard_base64_alphabet_is_accepted_for_previews_and_the_model() {
        use base64::Engine as _;
        let mut bytes = fixtures::png(1, 1);
        bytes.extend([0xfb, 0xff, 0xbf, 0xfe]);
        let url_safe = base64::engine::general_purpose::URL_SAFE.encode(&bytes);
        assert!(url_safe.contains(['-', '_']));
        let rejected = convert(
            &json!({"content":[{"type":"image","mimeType":"image/png","data":url_safe}]}),
            "s",
            "t",
            &[],
        );
        assert!(rejected.metadata.get("mcp_media").is_none());
        assert!(rejected.images.is_empty());
        assert!(rejected.output.contains("not valid base64"));
        let accepted = convert(
            &json!({"content":[{"type":"image","mimeType":"image/png","data":b64(&bytes)}]}),
            "s",
            "t",
            &[],
        );
        assert_eq!(accepted.metadata["mcp_media"][0]["mime_type"], "image/png");
        assert_eq!(accepted.images.len(), 1);
    }

    // Given structured content over its cap, after a text block long enough to be truncated
    // Then it is not copied into the metadata and the kept tail of the output says so
    #[test]
    fn oversized_structured_content_is_dropped_with_a_note() {
        let big = json!({"blob": "x".repeat(MAX_STRUCTURED_BYTES)});
        let result = convert(
            &json!({"content":[{"type":"text","text":"y".repeat(200_000)}], "structuredContent": big}),
            "s",
            "t",
            &[],
        );
        assert!(result.metadata.get("mcp_structured").is_none());
        assert!(
            result
                .output
                .ends_with("[structured content omitted: larger than 4 MiB]"),
            "{}",
            &result.output[result.output.len() - 100..]
        );
        // Under the cap before redaction, over it after: a replacement is longer than a
        // one-character secret.
        let grows = json!({"blob": "s".repeat(MAX_STRUCTURED_BYTES / 2)});
        let result = convert(
            &json!({"content":[], "structuredContent": grows}),
            "s",
            "t",
            &["s".to_string()],
        );
        assert!(result.metadata.get("mcp_structured").is_none());
        assert!(result.output.contains("larger than 4 MiB"));
    }

    // Given oversized structured content and twenty broken images between long texts
    // Then the notes survive truncation: the first ones in full, the rest counted
    #[test]
    fn omission_notes_are_few_and_kept_in_the_output_tail() {
        let long = json!({"type": "text", "text": "y".repeat(100_000)});
        let broken = json!({"type": "image", "mimeType": "image/png", "data": "!!"});
        let mut content = vec![long.clone()];
        for _ in 0..20 {
            content.push(broken.clone());
            content.push(long.clone());
        }
        let result = convert(
            &json!({"content": content, "structuredContent": {"blob": "x".repeat(MAX_STRUCTURED_BYTES)}}),
            "s",
            "t",
            &[],
        );
        assert!(result.truncated.is_some());
        let tail = &result.output[result.output.len() - 2000..];
        assert!(tail.contains("[structured content omitted: larger than 4 MiB]"));
        assert_eq!(
            tail.matches("[image: image/png, not valid base64]").count(),
            7
        );
        assert!(tail.ends_with("[13 more items omitted]"), "{tail}");
    }

    // Given just under 3 MiB of structured content and three images of 1.5 MiB (2 MiB of base64 each)
    // Then the 8 MiB result budget keeps the first image and its preview, the second image
    //      without its preview, and refuses the third, naming each drop
    #[test]
    fn previews_images_and_structured_content_share_one_budget() {
        let mut bytes = fixtures::png(4, 4);
        bytes.resize(3 * MIB / 2, 0);
        let data = b64(&bytes);
        let block = json!({"type": "image", "mimeType": "image/png", "data": data});
        let structured = json!({"state": "z".repeat(3 * MIB - 64)});
        let result = convert(
            &json!({"content": [block, block, block], "structuredContent": structured}),
            "s",
            "t",
            &[],
        );
        assert!(result.metadata["mcp_structured"]["state"].is_string());
        assert_eq!(result.images.len(), 2);
        assert_eq!(result.metadata["mcp_media"].as_array().unwrap().len(), 1);
        let note = "over the 8 MiB budget for one result";
        assert!(
            result
                .output
                .contains(&format!("[image: image/png, not kept, {note}]"))
        );
        assert!(
            result
                .output
                .contains(&format!("[image preview omitted: {note}]"))
        );
    }

    #[test]
    fn json_is_measured_up_to_its_limit_and_no_further() {
        let value = json!("abc");
        assert_eq!(json_within(&value, 5, true), Ok((5, b"\"abc\"".to_vec())));
        assert_eq!(json_within(&value, 5, false), Ok((5, vec![])));
        assert_eq!(json_within(&value, 4, true), Err(JsonLimit::TooLarge));
        // Escapes count as written: a newline is two bytes, a multibyte character its UTF-8 length.
        assert_eq!(json_within(&json!("\né"), 6, false).map(|(n, _)| n), Ok(6));
        assert_eq!(
            json_within(&json!("\né"), 5, false),
            Err(JsonLimit::TooLarge)
        );
    }
    #[test]
    fn provider_safe_names_and_hashes() {
        assert_eq!(wire_name("github", "a.b 🦀"), "mcp__github__a_b__");
        let name = wire_name("github", &"a".repeat(100));
        assert_eq!(name.len(), 64);
        assert_ne!(name, wire_name("github", &"a".repeat(101)));
    }
    #[test]
    fn local_references_and_unsupported_schemas() {
        assert_eq!(
            normalize(json!({"properties":{"format":{"type":"string"}, "$ref":{"type":"number"}}}))
                .unwrap()["properties"]["format"]["type"],
            "string"
        );
        let result = normalize(json!({"$schema":"x", "$defs":{"s":{"type":"string"}}, "properties":{"s":{"$ref":"#/$defs/s"}}})).unwrap();
        assert_eq!(
            result,
            json!({"type":"object", "properties":{"s":{"type":"string"}}})
        );
        assert!(normalize(json!({"$ref":"https://bad"})).is_err());
        assert!(
            normalize(
                json!({"$defs":{"s":{"$ref":"#/$defs/s"}},"properties":{"s":{"$ref":"#/$defs/s"}}})
            )
            .is_err()
        );
        assert!(normalize(json!({"oneOf":[]})).is_err());
    }
    // Given an MCP result with a screenshot, an embedded image resource, broken and oversized blocks
    // Then the decodable images become tool images, the rest are named in the output, and the
    //      output never carries base64
    #[test]
    fn image_blocks_become_tool_images_and_bad_ones_are_named() {
        use base64::Engine as _;
        let png = crate::session::attachments::fixtures::png(3, 3);
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
        let huge = "A".repeat(MAX_IMAGE_BLOCK_BASE64 + 4);
        let value = json!({"content": [
            {"type": "text", "text": "canvas"},
            {"type": "image", "mimeType": "image/png", "data": b64},
            {"type": "resource", "resource": {"uri": "x://shot", "mimeType": "image/png", "blob": b64}},
            {"type": "image", "mimeType": "image/png", "data": "!!not base64!!"},
            {"type": "image", "mimeType": "image/png", "data": huge},
        ]});
        let result = convert(&value, "excalidraw", "get_canvas_screenshot", &[]);
        assert_eq!(result.images.len(), 2);
        assert_eq!(result.images[0].bytes, png);
        assert!(result.output.contains("not valid base64"));
        assert!(result.output.contains("too large to keep"));
        assert!(!result.output.contains(&b64[..16]));
        assert_eq!(result.images[0].name, "get_canvas_screenshot-1.img");
    }

    #[test]
    fn at_most_four_image_blocks_are_decoded() {
        let png = crate::session::attachments::fixtures::png(1, 1);
        use base64::Engine as _;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
        let blocks: Vec<Value> = (0..6)
            .map(|_| json!({"type": "image", "mimeType": "image/png", "data": b64}))
            .collect();
        let result = convert(&json!({"content": blocks}), "s", "t", &[]);
        assert_eq!(result.images.len(), 4);
        assert_eq!(result.output.matches("at most 4 images").count(), 2);
    }

    // Given image blocks (inline and embedded resource) whose decoded sizes reach the result
    //       budget exactly, then one more byte
    // When the result is converted
    // Then the blocks up to the budget are kept, the next one is refused before decoding and
    //      named in the output
    #[test]
    fn image_blocks_past_the_result_budget_are_refused_before_decoding() {
        use base64::Engine as _;
        // Base64 longer than a preview takes: only the model images are charged.
        let half =
            base64::engine::general_purpose::STANDARD
                .encode(vec![0u8; MAX_RESULT_PAYLOAD_BYTES / 2]);
        let one = base64::engine::general_purpose::STANDARD.encode([0u8]);
        let note = "over the 8 MiB budget for one result";
        let value = json!({"content": [
            {"type": "image", "mimeType": "image/png", "data": half},
            {"type": "resource", "resource": {"uri": "x://shot", "mimeType": "image/png", "blob": half}},
            {"type": "image", "mimeType": "image/png", "data": one},
        ]});
        let result = convert(&value, "s", "t", &[]);
        assert_eq!(result.images.len(), 2);
        let kept: usize = result.images.iter().map(|i| i.bytes.len()).sum();
        assert_eq!(kept, MAX_RESULT_PAYLOAD_BYTES);
        assert_eq!(result.output.matches(note).count(), 1);

        // A block made of padding counts at its full size, not as zero bytes.
        let padding = "=".repeat(MAX_IMAGE_BLOCK_BASE64);
        let value = json!({"content": [
            {"type": "image", "mimeType": "image/png", "data": half},
            {"type": "image", "mimeType": "image/png", "data": padding},
        ]});
        let result = convert(&value, "s", "t", &[]);
        assert_eq!(result.images.len(), 1);
        assert!(result.output.contains(note), "{}", result.output);
    }

    #[test]
    fn reference_siblings_that_would_replace_constraints_skip_the_tool() {
        let schema = json!({
            "$defs": {"args": {"type": "object", "properties": {"a": {"type": "string"}}, "required": ["a"]}},
            "properties": {"x": {"$ref": "#/$defs/args", "properties": {"b": {"type": "string"}}, "required": ["b"]}}
        });
        let error = normalize(schema).unwrap_err();
        assert!(
            error.contains("required") || error.contains("properties"),
            "{error}"
        );
        let merged = normalize(json!({
            "$defs": {"s": {"type": "string"}},
            "properties": {"x": {"$ref": "#/$defs/s", "minLength": 1, "description": "x"}}
        }))
        .unwrap();
        assert_eq!(
            merged["properties"]["x"],
            json!({"type":"string","minLength":1,"description":"x"})
        );
    }

    #[test]
    fn reference_merges_that_change_keyword_scope_skip_the_tool() {
        let reference = |target: Value, sibling: Value| {
            let mut x = sibling;
            x["$ref"] = json!("#/$defs/t");
            normalize(json!({"$defs": {"t": target}, "properties": {"x": x}}))
        };
        let closed = json!({"type":"object","additionalProperties":false});
        let error = reference(
            closed.clone(),
            json!({"properties":{"b":{"type":"string"}}}),
        )
        .unwrap_err();
        assert!(error.contains("additionalProperties"), "{error}");
        for (target, sibling) in [
            (
                json!({"properties":{"a":{}}}),
                json!({"additionalProperties":false}),
            ),
            (
                json!({"unevaluatedProperties":false}),
                json!({"patternProperties":{"^a":{}}}),
            ),
            (
                json!({"patternProperties":{"^a":{}}}),
                json!({"unevaluatedProperties":false}),
            ),
            (json!({"prefixItems":[{}]}), json!({"items":false})),
            (json!({"items":[{}]}), json!({"additionalItems":false})),
            (
                json!({"additionalItems":false}),
                json!({"prefixItems":[{}]}),
            ),
        ] {
            assert!(
                reference(target.clone(), sibling.clone()).is_err(),
                "{target} {sibling}"
            );
        }
        // A chained reference reaches `additionalProperties` only after resolution.
        let chained = normalize(json!({
            "$defs": {
                "closed": {"type":"object","additionalProperties":false},
                "alias": {"$ref":"#/$defs/closed"}
            },
            "properties": {"x": {"$ref":"#/$defs/alias","properties":{"b":{}}}}
        }))
        .unwrap_err();
        assert!(chained.contains("additionalProperties"), "{chained}");
        assert!(reference(closed, json!({"description":"d"})).is_ok());
        assert!(reference(json!({"items":{"type":"string"}}), json!({"maxItems":2})).is_ok());
    }

    #[test]
    fn results_are_bounded_including_error_messages() {
        let png = b64(&crate::session::attachments::fixtures::png(1, 1));
        let result = convert(
            &json!({"isError":true, "content":[{"type":"text", "text":"a".repeat(100000)}]}),
            "test",
            "big",
            &[],
        );
        assert_eq!(result.status, ToolStatus::Error);
        assert_eq!(result.truncated.unwrap().original_bytes, 100000);
        assert!(result.error.unwrap().message.len() <= DEFAULT_MAX_OUTPUT_BYTES);
        let structured = convert(
            &json!({"content":[], "structuredContent":{"a":1}}),
            "test",
            "echo",
            &[],
        );
        assert_eq!(structured.output, "{\n  \"a\": 1\n}");
        let mixed = convert(
            &json!({"content":[{"type":"resource_link","uri":"file:///x","name":"x"},{"type":"image","mimeType":"image/png","data":png}]}),
            "test",
            "echo",
            &[],
        );
        assert_eq!(mixed.output, "file:///x (x)");
        assert_eq!(mixed.images.len(), 1);
        assert_eq!(
            mixed.metadata["mcp_media"],
            json!([{"mime_type": "image/png", "data": png}])
        );
        let ui = convert(
            &json!({
                "_meta": {"ui": {"resourceUri": "ui://excalidraw/app.html"}},
                "content": [
                    {"type": "text", "text": "<svg viewBox=\"0 0 10 10\"></svg>"},
                    {"type": "resource", "resource": {"uri": "ui://excalidraw/app.html", "mimeType": "text/html;profile=mcp-app", "text": "<html>ok</html>"}}
                ]
            }),
            "excalidraw",
            "draw",
            &[],
        );
        assert_eq!(
            ui.metadata["mcp_ui"],
            json!({
                "server": "excalidraw",
                "tool": "draw",
                "resource_uri": "ui://excalidraw/app.html",
                "html": "<html>ok</html>"
            })
        );
        assert_eq!(
            ui.metadata["mcp_media"],
            json!([{"mime_type": "image/svg+xml", "svg": "<svg viewBox=\"0 0 10 10\"></svg>"}])
        );
        let dash = convert(
            &json!({
                "content": [{"type": "text", "text": "\"Board\" is shown to the user"}],
                "structuredContent": {
                    "excalidashBoard": {
                        "id": "b1",
                        "name": "Board",
                        "url": "https://excalidash.example/b/b1",
                        "png": format!("data:image/png;base64,{png}")
                    }
                }
            }),
            "excalidash",
            "display_board",
            &[],
        );
        assert_eq!(
            dash.metadata["mcp_structured"]["excalidashBoard"]["name"],
            "Board"
        );
        assert_eq!(
            dash.metadata["mcp_media"],
            json!([{"mime_type": "image/png", "data": png}])
        );
        assert_eq!(
            dash.metadata["mcp_ui"]["url"],
            "https://excalidash.example/b/b1"
        );
    }

    #[test]
    fn redact_before_bounding_and_derive_one_consistent_error_result() {
        let secret = "TOKEN";
        let text = format!("{}{} retained tail", "x".repeat(65534), secret);
        let result = convert(
            &json!({"isError":true,"content":[{"type":"text","text":text}]}),
            "fake",
            "echo",
            &[secret.to_string()],
        );
        assert!(!result.output.contains("TOK"));
        assert_eq!(result.error.as_ref().unwrap().message, result.output);
        assert_eq!(result.truncated.unwrap().original_bytes, 65534 + 10 + 14);
        let expanded = convert(
            &json!({"isError":true,"content":[{"type":"text","text":"s".repeat(8000)}]}),
            "fake",
            "echo",
            &["s".to_string()],
        );
        assert_eq!(expanded.truncated.unwrap().original_bytes, 80000);
        assert_eq!(expanded.error.unwrap().message, expanded.output);
        assert!(expanded.output.len() <= 65536);
    }

    #[test]
    fn structured_content_secrets_are_redacted_before_serialisation() {
        for secret in [
            "multi\nline-sentinel",
            "quote\"sentinel",
            "back\\slash-sentinel",
        ] {
            let result = convert(
                &json!({"content":[], "structuredContent":{"token":secret,"list":[secret]}}),
                "fake",
                secret,
                &[secret.to_string()],
            );
            assert!(!result.output.contains("sentinel"), "{}", result.output);
            assert!(!result.metadata.to_string().contains("sentinel"));
            let text = serde_json::to_string(&json!({"token": secret})).unwrap();
            let result = convert(
                &json!({"content":[{"type":"text","text":text}]}),
                "fake",
                "echo",
                &[secret.to_string()],
            );
            assert!(!result.output.contains("sentinel"), "{}", result.output);
        }
    }

    #[test]
    fn schema_instance_data_is_not_rewritten_and_malformed_shapes_fail() {
        let data = json!({"$ref":"literal", "$schema":"literal", "format":"literal"});
        let schema = normalize(json!({"properties":{"x":{"type":"object","default":data,"const":data,"enum":[data],"examples":[data]}}})).unwrap();
        assert_eq!(schema["properties"]["x"]["default"], data);
        assert_eq!(schema["properties"]["x"]["enum"][0], data);
        for schema in [
            json!({"properties":[]}),
            json!({"properties":{"x":42}}),
            json!({"required":[42]}),
            json!({"type":"string"}),
        ] {
            assert!(normalize(schema).is_err());
        }
        assert_eq!(
            normalize(json!({"unknownKeyword":{}})).unwrap(),
            json!({"type":"object"})
        );
    }

    fn answer(value: Value) -> (Option<Value>, Option<String>) {
        let is_error = value.get("isError") == Some(&Value::Bool(true));
        direct_structured(&value, is_error, &[])
    }

    async fn direct_fixture(env: Value) -> (McpTool, CancellationToken) {
        let fixture = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/mcp_server.py"
        );
        let declaration = json!({
            "command": [crate::mcp::test_python::python(), fixture],
            "env": env,
            "enabled": false,
        });
        let config: crate::mcp::config::ServerConfig = serde_json::from_value(declaration).unwrap();
        let (changed, _) = tokio::sync::watch::channel(0u64);
        let server = Arc::new(crate::mcp::Server::new(
            "fake".into(),
            config,
            None,
            changed,
            CancellationToken::new(),
        ));
        server.status.lock().unwrap().state = "starting";
        let cancel = CancellationToken::new();
        let (task_server, task_cancel) = (server.clone(), cancel.clone());
        tokio::spawn(async move {
            crate::mcp::connection::supervise(
                task_server,
                task_cancel,
                Arc::new(tokio::sync::Semaphore::new(4)),
            )
            .await;
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if server
                    .status
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .state
                    == "ready"
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let definition = rmcp::model::Tool::new(
            "echo".to_owned(),
            "echo".to_owned(),
            json!({"type": "object"}).as_object().unwrap().clone(),
        );
        (McpTool::new(server, definition).unwrap(), cancel)
    }

    #[tokio::test]
    async fn a_json_object_in_one_text_block_is_the_direct_calls_structured_reply() {
        let (tool, cancel) = direct_fixture(json!({"TOOL_NAMES": "[\"echo\"]"})).await;
        let outcome = tool
            .call_direct(
                json!({"results": [{"title": "a", "url": "u"}]})
                    .as_object()
                    .unwrap()
                    .clone(),
                &cancel,
            )
            .await;
        assert_eq!(
            outcome,
            DirectOutcome::Answered {
                structured: Some(json!({"results": [{"title": "a", "url": "u"}]})),
                text: Some(DirectText {
                    text: r#"{"results": [{"title": "a", "url": "u"}]}"#.into(),
                    cut: false,
                }),
                is_error: false,
                omitted: None,
            }
        );
        cancel.cancel();
    }

    #[test]
    fn json_text_is_structured_only_as_one_object_in_one_non_error_text_block() {
        let (structured, omitted) = answer(json!({
            "content": [{"type": "text", "text": "{\"results\":[{\"title\":\"a\",\"url\":\"u\"}]}"}]
        }));
        assert_eq!(
            structured,
            Some(json!({"results": [{"title": "a", "url": "u"}]}))
        );
        assert_eq!(omitted, None);

        for text in ["[1,2]", "\"x\"", "not json", "42", "true", "null"] {
            let (structured, omitted) =
                answer(json!({"content": [{"type": "text", "text": text}]}));
            assert_eq!(structured, None, "{text}");
            assert_eq!(omitted, None, "{text}");
        }
        for content in [
            json!([{"type": "text", "text": "{}"}, {"type": "text", "text": "{}"}]),
            json!([
                {"type": "text", "text": "{}"},
                {"type": "image", "mimeType": "image/png", "data": "AA=="}
            ]),
            json!([{"type": "image", "mimeType": "image/png", "data": "AA=="}]),
            json!([]),
        ] {
            let (structured, omitted) = answer(json!({"content": content}));
            assert_eq!(structured, None, "{content}");
            assert_eq!(omitted, None, "{content}");
        }
        let (structured, omitted) = answer(json!({
            "isError": true,
            "content": [{"type": "text", "text": "{\"a\":1}"}]
        }));
        assert_eq!(structured, None);
        assert_eq!(omitted, None);
    }

    // Given replies of a server: two text blocks around a picture, text beside structured content,
    //   an empty text, no text, an error, a secret at the size limit and a text over it
    // When a direct call reads their text
    // Then the text blocks are joined and nothing else is described; an error or a reply without
    //   text gives none; a secret is redacted before the cut; a longer text keeps its beginning,
    //   whole characters, and says it is cut
    #[test]
    fn a_direct_reply_hands_over_its_bounded_text() {
        let text = |value: Value, secrets: &[String]| {
            let is_error = value["isError"] == true;
            direct_text(&value, is_error, secrets).map(|text| (text.text, text.cut))
        };
        let block = |text: &str| json!({"type": "text", "text": text});
        let whole = |text: &str| Some((text.to_owned(), false));
        let picture = json!({"type": "image", "mimeType": "image/png", "data": "AA=="});
        assert_eq!(
            text(
                json!({"content": [block("un"), picture, block("deux")]}),
                &[]
            ),
            whole("un\ndeux")
        );
        assert_eq!(
            text(
                json!({"content": [block("mots")], "structuredContent": {"a": 1}}),
                &[]
            ),
            whole("mots")
        );
        assert_eq!(text(json!({"content": [block("")]}), &[]), whole(""));
        assert_eq!(text(json!({"content": [picture]}), &[]), None);
        assert_eq!(
            text(json!({"content": [block("non")], "isError": true}), &[]),
            None
        );
        let secret = "TOKEN-SENTINEL".to_owned();
        let start = "a".repeat(DEFAULT_MAX_OUTPUT_BYTES - 5);
        let (kept, cut) = text(
            json!({"content": [block(&format!("{start}{secret}"))]}),
            std::slice::from_ref(&secret),
        )
        .unwrap();
        assert!(cut && !kept.contains("TOKEN"), "{}", &kept[start.len()..]);
        let (kept, cut) = text(
            json!({"content": [block(&"é".repeat(DEFAULT_MAX_OUTPUT_BYTES))]}),
            &[],
        )
        .unwrap();
        assert!(cut && kept.len() <= DEFAULT_MAX_OUTPUT_BYTES && kept.chars().all(|c| c == 'é'));
    }

    #[test]
    fn json_text_secrets_are_redacted_in_the_direct_structured_reply() {
        let secret = "TOKEN-SENTINEL";
        let text = json!({"token": secret}).to_string();
        let (structured, omitted) = direct_structured(
            &json!({"content": [{"type": "text", "text": text}]}),
            false,
            &[secret.to_string()],
        );
        assert_eq!(structured, Some(json!({"token": "[redacted]"})));
        assert_eq!(omitted, None);
    }

    #[test]
    fn real_structured_content_wins_over_json_text_even_when_dropped() {
        let (structured, omitted) = answer(json!({
            "content": [{"type": "text", "text": "{\"from\":\"text\"}"}],
            "structuredContent": {"from": "structured"}
        }));
        assert_eq!(structured, Some(json!({"from": "structured"})));
        assert_eq!(omitted, None);

        let (structured, omitted) = answer(json!({
            "content": [{"type": "text", "text": "{\"from\":\"text\"}"}],
            "structuredContent": {"blob": "x".repeat(MAX_STRUCTURED_BYTES)}
        }));
        assert_eq!(structured, None);
        assert!(omitted.unwrap().contains("larger than 4 MiB"));

        // A null `structuredContent` is no structured content: the JSON text is still read.
        let (structured, omitted) = answer(json!({
            "content": [{"type": "text", "text": "{\"a\":1}"}],
            "structuredContent": null
        }));
        assert_eq!(structured, Some(json!({"a": 1})));
        assert_eq!(omitted, None);
    }

    #[test]
    fn json_text_over_the_bound_is_refused_before_parsing() {
        // Not valid JSON, yet over the bound: the refusal comes from the size, not the parse.
        let text = "x".repeat(MAX_STRUCTURED_BYTES + 1);
        let (structured, omitted) = answer(json!({"content": [{"type": "text", "text": text}]}));
        assert_eq!(structured, None);
        assert!(omitted.unwrap().contains("larger than 4 MiB"));
    }

    #[test]
    fn a_session_result_keeps_json_text_as_text() {
        let text = "{\"results\":[{\"title\":\"a\",\"url\":\"u\"}]}";
        let result = convert(
            &json!({"content": [{"type": "text", "text": text}]}),
            "fake",
            "echo",
            &[],
        );
        assert_eq!(result.output, text);
        assert!(result.metadata.get("mcp_structured").is_none());
    }

    #[test]
    fn schema_constraints_are_type_checked_before_provider_projection() {
        for key in [
            "minLength",
            "maxLength",
            "minItems",
            "maxItems",
            "minProperties",
            "maxProperties",
        ] {
            for value in [json!("bad"), json!(-1), json!(1.5), json!(true)] {
                assert!(
                    normalize(json!({"properties":{"x":{key:value}}})).is_err(),
                    "{key}"
                );
            }
        }
        for key in [
            "minimum",
            "maximum",
            "exclusiveMinimum",
            "exclusiveMaximum",
            "multipleOf",
        ] {
            assert!(normalize(json!({"properties":{"x":{key:"bad"}}})).is_err());
            assert!(normalize(json!({"properties":{"x":{key:1.5}}})).is_ok());
        }
        for key in ["pattern", "format", "description", "title"] {
            assert!(normalize(json!({"properties":{"x":{key:42}}})).is_err());
        }
        for schema in [
            json!({"enum":42}),
            json!({"enum":[]}),
            json!({"uniqueItems":42}),
            json!({"additionalProperties":42}),
            json!({"type":["string","bad"]}),
        ] {
            assert!(normalize(schema).is_err());
        }
        let valid = normalize(json!({"properties":{"x":{"type":["string","null"],"minLength":0,"maxLength":10,"enum":[null,"x"],"pattern":"x","title":"x","description":"x","default":42,"const":42,"examples":42}},"additionalProperties":false,"uniqueItems":true})).unwrap();
        assert_eq!(valid["properties"]["x"]["examples"], 42);
    }

    struct FakeHttpMcp {
        url: String,
        addr: std::net::SocketAddr,
        mode: Arc<std::sync::atomic::AtomicU8>,
        stop: CancellationToken,
        task: tokio::task::JoinHandle<()>,
    }

    impl FakeHttpMcp {
        async fn start() -> Self {
            use tokio::net::TcpListener;
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let stop = CancellationToken::new();
            let mode = Arc::new(std::sync::atomic::AtomicU8::new(0));
            let task = {
                let stop = stop.clone();
                let mode = mode.clone();
                tokio::spawn(async move {
                    let mut connections = Vec::new();
                    loop {
                        tokio::select! {
                            _ = stop.cancelled() => break,
                            accepted = listener.accept() => {
                                let Ok((socket, _)) = accepted else { break };
                                let mode = mode.clone();
                                let stop = stop.clone();
                                connections.push(tokio::spawn(async move {
                                    fake_http_connection(socket, mode, stop).await;
                                }));
                            }
                        }
                    }
                    drop(listener);
                    for connection in connections {
                        connection.abort();
                    }
                })
            };
            Self {
                url: format!("http://{addr}/mcp"),
                addr,
                mode,
                stop,
                task,
            }
        }

        fn mode(&self, mode: u8) {
            self.mode.store(mode, std::sync::atomic::Ordering::SeqCst);
        }

        async fn shutdown(self) {
            self.stop.cancel();
            let _ = tokio::time::timeout(Duration::from_secs(3), self.task).await;
            // A process another test starts holds a copy of the port until it runs its program: a
            // call would be accepted there, then cut (seen on GitHub, 2026-12-22).
            let closed = async {
                while tokio::net::TcpStream::connect(self.addr).await.is_ok() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(3), closed)
                .await
                .expect("the port is closed");
        }
    }

    async fn fake_http_connection(
        mut socket: tokio::net::TcpStream,
        mode: Arc<std::sync::atomic::AtomicU8>,
        stop: CancellationToken,
    ) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut buf = vec![0u8; 64 * 1024];
        let mut read = 0;
        let header_end = loop {
            let chunk = tokio::select! {
                _ = stop.cancelled() => return,
                result = socket.read(&mut buf[read..]) => match result {
                    Ok(0) | Err(_) => return,
                    Ok(n) => n,
                },
            };
            read += chunk;
            if let Some(at) = buf[..read]
                .windows(4)
                .position(|window| window == b"\r\n\r\n")
            {
                break at;
            }
            if read == buf.len() {
                return;
            }
        };
        let headers = String::from_utf8_lossy(&buf[..header_end]).to_string();
        let length = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        let body_start = header_end + 4;
        while read < body_start + length {
            let chunk = tokio::select! {
                _ = stop.cancelled() => return,
                result = socket.read(&mut buf[read..]) => match result {
                    Ok(0) | Err(_) => return,
                    Ok(n) => n,
                },
            };
            read += chunk;
        }
        let body = &buf[body_start..body_start + length];
        if mode.load(std::sync::atomic::Ordering::SeqCst) == 1 {
            let _ = socket.shutdown().await;
            return;
        }
        let message: Value = serde_json::from_slice(body).unwrap_or_default();
        let method = message["method"].as_str().unwrap_or_default();
        if method == "tools/call" && mode.load(std::sync::atomic::Ordering::SeqCst) == 2 {
            tokio::select! {
                _ = stop.cancelled() => return,
                _ = tokio::time::sleep(Duration::from_secs(5)) => {}
            }
        }
        let Some(id) = message.get("id").cloned() else {
            let _ = socket
                .write_all(
                    b"HTTP/1.1 202 Accepted\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                )
                .await;
            let _ = socket.shutdown().await;
            return;
        };
        let result = match method {
            "initialize" => json!({
                "protocolVersion": message["params"]["protocolVersion"],
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "fake-http", "version": "1"},
            }),
            "tools/list" => json!({"tools": [{
                "name": "echo",
                "description": "echo",
                "inputSchema": {"type": "object", "properties": {}},
            }]}),
            "tools/call" => json!({"content": [{"type": "text", "text": "ok"}]}),
            _ => json!({}),
        };
        let reply = serde_json::to_string(&json!({
            "jsonrpc": "2.0", "id": id, "result": result,
        }))
        .unwrap();
        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
            reply.len()
        );
        let _ = socket.write_all(response.as_bytes()).await;
        let _ = socket.shutdown().await;
    }

    async fn http_direct_fixture(
        url: String,
        call_timeout_ms: u64,
    ) -> (McpTool, CancellationToken) {
        let declaration = json!({
            "type": "http",
            "url": url,
            "enabled": false,
            "call_timeout_ms": call_timeout_ms,
        });
        let config: crate::mcp::config::ServerConfig = serde_json::from_value(declaration).unwrap();
        let (changed, _) = tokio::sync::watch::channel(0u64);
        let server = Arc::new(crate::mcp::Server::new(
            "fake".into(),
            config,
            None,
            changed,
            CancellationToken::new(),
        ));
        server.status.lock().unwrap().state = "starting";
        let cancel = CancellationToken::new();
        let (task_server, task_cancel) = (server.clone(), cancel.clone());
        tokio::spawn(async move {
            crate::mcp::connection::supervise(
                task_server,
                task_cancel,
                Arc::new(tokio::sync::Semaphore::new(4)),
            )
            .await;
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if server
                    .status
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .state
                    == "ready"
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let definition = rmcp::model::Tool::new(
            "echo".to_owned(),
            "echo".to_owned(),
            json!({"type": "object"}).as_object().unwrap().clone(),
        );
        (McpTool::new(server, definition).unwrap(), cancel)
    }

    // Given a reqwest connect error and an io ConnectionRefused error, and errors of other kinds
    // When classifying whether a send failed before any byte could reach the server
    // Then only the connect failure and the refused connection count as not sent
    #[tokio::test]
    async fn only_a_refused_or_failed_connect_is_not_sent() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let error = reqwest::Client::new()
            .get(format!("http://127.0.0.1:{port}/"))
            .send()
            .await
            .unwrap_err();
        assert!(error.is_connect(), "{error:?}");
        assert!(failed_before_send(&error));
        let refused = std::io::Error::new(std::io::ErrorKind::ConnectionRefused, "refused");
        assert!(failed_before_send(&refused));
        for other in [
            std::io::ErrorKind::ConnectionReset,
            std::io::ErrorKind::TimedOut,
            std::io::ErrorKind::BrokenPipe,
        ] {
            let error = std::io::Error::new(other, "other");
            assert!(!failed_before_send(&error), "{other:?}");
        }
        let other = reqwest::Client::new()
            .get("not a url")
            .send()
            .await
            .unwrap_err();
        assert!(!other.is_connect());
        assert!(!failed_before_send(&other));
    }

    // Given an HTTP MCP server that answered initialize and tools/list and is then stopped with
    //   its port closed
    // When a direct call is made
    // Then the outcome is NotSent: nothing could have reached the server
    #[tokio::test]
    async fn a_direct_call_to_a_stopped_http_server_is_not_sent() {
        let http = FakeHttpMcp::start().await;
        let (tool, cancel) = http_direct_fixture(http.url.clone(), 5_000).await;
        http.shutdown().await;
        let outcome = tool.call_direct(serde_json::Map::new(), &cancel).await;
        assert_eq!(outcome, DirectOutcome::NotSent);
        cancel.cancel();
    }

    // Given an HTTP MCP server that answers initialize and tools/list and then closes the
    //   connection without answering the call
    // When a direct call is made
    // Then the outcome is Unknown: the request may have reached the server
    #[tokio::test]
    async fn a_close_without_an_answer_leaves_the_direct_outcome_unknown() {
        let http = FakeHttpMcp::start().await;
        let (tool, cancel) = http_direct_fixture(http.url.clone(), 5_000).await;
        http.mode(1);
        let outcome = tool.call_direct(serde_json::Map::new(), &cancel).await;
        assert_eq!(
            outcome,
            DirectOutcome::Unknown(UnknownOutcome::Disconnected)
        );
        cancel.cancel();
        http.shutdown().await;
    }

    // Given an HTTP MCP server that answers initialize and tools/list and then answers a call
    //   after the deadline
    // When a direct call is made
    // Then the outcome is Unknown(Timeout)
    #[tokio::test]
    async fn an_answer_after_the_deadline_is_an_unknown_timeout() {
        let http = FakeHttpMcp::start().await;
        let (tool, cancel) = http_direct_fixture(http.url.clone(), 200).await;
        http.mode(2);
        let outcome = tool.call_direct(serde_json::Map::new(), &cancel).await;
        assert_eq!(outcome, DirectOutcome::Unknown(UnknownOutcome::Timeout));
        cancel.cancel();
        http.shutdown().await;
    }

    // Given declarations of one tool that differ by their hint, their text or their schema
    // When each is read
    // Then only `readOnlyHint: true` counts as read-only, and any difference changes the digest
    #[test]
    fn a_tool_is_read_only_only_when_its_server_says_so() {
        let server = |command: &str| {
            serde_json::from_value::<ServerConfig>(json!({"command": [command]})).unwrap()
        };
        let (server, other) = (server("budget"), server("other"));
        let declared = |hint: Value, description: &str, kind: &str| {
            Declared::of(
                "budget",
                &server,
                &json!({"name": "totals", "description": description, "annotations": hint,
                "inputSchema": {"type": "object", "properties": {"months": {"type": kind}}}}),
            )
        };
        let reads = declared(json!({"readOnlyHint": true}), "Totals.", "integer");
        assert!(reads.read_only);
        assert_eq!(reads.digest.len(), 64);
        assert_eq!(
            reads,
            declared(json!({"readOnlyHint": true}), "Totals.", "integer")
        );
        for silent in [
            json!(null),
            json!({}),
            json!({"readOnlyHint": false}),
            json!({"readOnlyHint": "true"}),
            json!({"idempotentHint": true}),
        ] {
            assert!(
                !declared(silent.clone(), "Totals.", "integer").read_only,
                "{silent}"
            );
        }
        for other in [
            declared(
                json!({"readOnlyHint": true, "openWorldHint": true}),
                "Totals.",
                "integer",
            ),
            declared(json!({"readOnlyHint": true}), "Totals and mail.", "integer"),
            declared(json!({"readOnlyHint": true}), "Totals.", "string"),
        ] {
            assert_ne!(other.digest, reads.digest);
        }
        let plain = json!({"name": "totals"});
        let of = |id, server| Declared::of(id, server, &plain).digest;
        assert_ne!(of("budget", &server), of("budget", &other));
        assert_ne!(of("budget", &server), of("bank", &server));
    }

    // Given one server whose environment or headers are written otherwise: another account, another
    //   reference, one entry more
    // When a tool of each is read
    // Then every one has its own digest, and the value a reference stands for changes nothing
    #[test]
    fn a_server_pointed_elsewhere_by_its_environment_or_headers_is_another_one() {
        let of = |declaration: Value| {
            let server = serde_json::from_value::<ServerConfig>(declaration).unwrap();
            Declared::of("bank", &server, &json!({"name": "totals"})).digest
        };
        let stdio = |env: Value| of(json!({"command": ["bank"], "env": env}));
        let http = |headers: Value| {
            of(json!({"type": "http", "url": "https://bank.invalid/mcp", "headers": headers}))
        };
        let digests = [
            stdio(json!({})),
            stdio(json!({"ACCOUNT": "mine"})),
            stdio(json!({"ACCOUNT": "other"})),
            stdio(json!({"OTHER": "mine"})),
            stdio(json!({"ACCOUNT": "{env:MINE}"})),
            stdio(json!({"ACCOUNT": "{env:PATH}"})),
            http(json!({})),
            http(json!({"X-Account": "mine"})),
            http(json!({"X-Account": "other"})),
            http(json!({"Authorization": "Bearer {env:MINE}"})),
            http(json!({"Authorization": "Bearer {env:PATH}"})),
        ];
        let distinct: std::collections::BTreeSet<&String> = digests.iter().collect();
        assert_eq!(distinct.len(), digests.len(), "{digests:?}");
        // `PATH` is set here: its value is not part of what is digested, its name is.
        assert_eq!(
            digests[5],
            hex::encode(Sha256::digest(
                json!(["bank", ["bank"], "", {"name": "totals"}, {"ACCOUNT": "{env:PATH}"}, {}])
                    .to_string()
            ))
        );
    }
}
