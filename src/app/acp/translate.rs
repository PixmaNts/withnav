//! The pure mappings between nav's events and contents and ACP's.

use std::path::Path;

use serde_json::{Value, json};

/// Most bytes of a tool's output shown on its call.
const MAX_OUTPUT_BYTES: usize = 8 * 1024;

pub(super) fn chunk(kind: &str, text: &str) -> Value {
    json!({"sessionUpdate": kind, "content": {"type": "text", "text": text}})
}

/// The `tool_call` of a call, as first announced. `args` is the tool's JSON input.
pub(super) fn tool_call(
    id: &str,
    name: &str,
    args: &Value,
    workspace: &Path,
    status: &str,
) -> Value {
    let text = |key: &str| args[key].as_str();
    let kind = match name {
        "read" => "read",
        "write" | "edit" => "edit",
        "grep" | "glob" => "search",
        "bash" => "execute",
        "fetch" => "fetch",
        _ => "other",
    };
    let subject = ["command", "path", "pattern", "url", "question"]
        .into_iter()
        .find_map(text);
    let title = match subject {
        Some(subject) => format!("{name} {}", one_line(subject, 120)),
        None => name.to_string(),
    };
    let mut call = json!({
        "sessionUpdate": "tool_call",
        "toolCallId": id,
        "title": title,
        "kind": kind,
        "status": status,
        "rawInput": args,
    });
    if let Some(path) = text("path") {
        let path = workspace.join(path);
        let mut location = json!({"path": path});
        if let Some(line) = args["offset"].as_u64() {
            location["line"] = json!(line);
        }
        call["locations"] = json!([location]);
        // An edit carries both sides of the replaced text; a write does not say what it
        // overwrote, so no diff is claimed for it.
        if let (Some(old), Some(new)) = (text("old_string"), text("new_string")) {
            call["content"] =
                json!([{"type": "diff", "path": path, "oldText": old, "newText": new}]);
        }
    }
    call
}

/// The update that settles a call. `keep_content` leaves the diff already shown in place.
pub(super) fn tool_result(id: &str, status: &str, output: &str, keep_content: bool) -> Value {
    let ok = status == "ok";
    let mut update = json!({
        "sessionUpdate": "tool_call_update",
        "toolCallId": id,
        "status": if ok { "completed" } else { "failed" },
    });
    if !(ok && keep_content) && !output.is_empty() {
        let mut end = output.len().min(MAX_OUTPUT_BYTES);
        while !output.is_char_boundary(end) {
            end -= 1;
        }
        update["content"] =
            json!([{"type": "content", "content": {"type": "text", "text": &output[..end]}}]);
    }
    update
}

fn one_line(text: &str, max: usize) -> String {
    let line = text.lines().next().unwrap_or_default();
    let mut cut: String = line.chars().take(max).collect();
    if cut.len() < text.len() {
        cut.push('…');
    }
    cut
}

/// One block of a prompt, as nav takes it.
pub(super) enum Part {
    Text(String),
    Image { name: String, data: String },
}

pub(super) fn prompt_parts(blocks: &Value) -> Result<Vec<Part>, String> {
    let blocks = blocks
        .as_array()
        .ok_or("prompt must be a list of content")?;
    let mut parts = Vec::new();
    for block in blocks {
        let field = |value: &Value, key: &str| {
            value[key]
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| format!("content without {key}"))
        };
        parts.push(match block["type"].as_str() {
            Some("text") => Part::Text(field(block, "text")?),
            Some("resource_link") => Part::Text(format!(
                "[{}]({})",
                field(block, "name")?,
                field(block, "uri")?
            )),
            Some("resource") => {
                let resource = &block["resource"];
                Part::Text(format!(
                    "<resource uri=\"{}\">\n{}\n</resource>",
                    field(resource, "uri")?,
                    field(resource, "text").map_err(|_| "only text resources are taken")?
                ))
            }
            Some("image") => Part::Image {
                name: block["uri"]
                    .as_str()
                    .and_then(|uri| uri.rsplit('/').next())
                    .filter(|name| !name.is_empty())
                    .unwrap_or("image")
                    .to_string(),
                data: field(block, "data")?,
            },
            other => return Err(format!("unsupported content: {}", other.unwrap_or("none"))),
        });
    }
    if parts.is_empty() {
        return Err("the prompt is empty".into());
    }
    Ok(parts)
}

/// A select config option of a session.
pub(super) fn select(
    id: &str,
    name: &str,
    category: &str,
    current: &str,
    values: impl IntoIterator<Item = String>,
) -> Value {
    let options: Vec<Value> = values
        .into_iter()
        .map(|value| json!({"value": value, "name": value}))
        .collect();
    json!({
        "id": id,
        "name": name,
        "category": category,
        "type": "select",
        "currentValue": current,
        "options": options,
    })
}
