//! Owner-only editing of the persona MCP declarations. Only projections leave this module.

use std::{collections::BTreeMap, io::ErrorKind, path::Path};

use assistant_api::web::Diagnostic;
use axum::{
    Json,
    body::Bytes,
    extract::{Path as RoutePath, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{HostState, problem};
use crate::{persona_mcp, settings::revision_of};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    revision: String,
    id: Option<String>,
    #[serde(rename = "type")]
    transport: Option<String>,
    command: Option<Vec<String>>,
    env: Option<BTreeMap<String, String>>,
    url: Option<String>,
    headers: Option<BTreeMap<String, String>>,
    startup_timeout_ms: Option<u64>,
    call_timeout_ms: Option<u64>,
    enabled: Option<bool>,
    #[serde(default)]
    confirm_origin: bool,
    #[serde(default)]
    confirm_in_use: bool,
    #[serde(default)]
    confirm_command: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Create,
    Replace,
    Toggle,
    Remove,
}

fn issue(status: StatusCode, code: &'static str, message: impl Into<String>) -> Response {
    problem::problem(
        status,
        code,
        vec![Diagnostic {
            code: code.into(),
            path: String::new(),
            step_id: None,
            message: message.into(),
        }],
    )
}

fn parsed(dir: &Path, text: &str) -> Result<Map<String, Value>, String> {
    let raw = serde_json::from_str::<Map<String, Value>>(text);
    persona_mcp::validated_catalogue(dir, text).map_err(|why| {
        // Loader diagnostics can prefix the reason with an arbitrary, invalid server id.
        if let Ok(entries) = &raw
            && let Some(id) = entries
                .keys()
                .filter(|id| {
                    why.strip_prefix(id.as_str())
                        .is_some_and(|rest| rest.starts_with(": "))
                })
                .max_by_key(|id| id.len())
        {
            return why[id.len() + 2..].to_owned();
        }
        why
    })?;
    raw.map_err(|_| "expected one JSON object of server declarations".into())
}

fn read(dir: &Path) -> Result<(Map<String, Value>, String), Box<Response>> {
    match std::fs::read_to_string(dir.join(persona_mcp::FILE)) {
        Ok(text) => parsed(dir, &text)
            .map(|entries| (entries, revision_of(Some(text.as_bytes()), None)))
            .map_err(|why| Box::new(issue(StatusCode::CONFLICT, "mcp_unreadable", why))),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok((Map::new(), revision_of(None, None))),
        Err(_) => Err(Box::new(issue(
            StatusCode::CONFLICT,
            "mcp_unreadable",
            "could not read persona-mcp.json",
        ))),
    }
}

fn fields(entry: &Value) -> &Value {
    entry.get("withnav").unwrap_or(entry)
}

fn origin(url: &Value) -> Option<String> {
    Some(
        reqwest::Url::parse(url.as_str()?)
            .ok()?
            .origin()
            .ascii_serialization(),
    )
}

fn view(entries: &Map<String, Value>, revision: String) -> Value {
    let servers: Vec<_> = entries.iter().map(|(id, entry)| {
        let fields = fields(entry);
        let names = |key| fields.get(key).and_then(Value::as_object).into_iter().flat_map(Map::keys)
            .map(|name| json!({"name": name, "set": true})).collect::<Vec<_>>();
        let program = fields["command"][0].as_str().and_then(|path| Path::new(path).file_name());
        json!({"id": id, "type": fields["type"], "enabled": fields["enabled"].as_bool().unwrap_or(true),
            "origin": origin(&fields["url"]), "program": program.and_then(|name| name.to_str()), "command": fields["command"],
            "headers": names("headers"), "env": names("env"),
            "startup_timeout_ms": fields["startup_timeout_ms"], "call_timeout_ms": fields["call_timeout_ms"]})
    }).collect();
    json!({"revision": revision, "applies": "restart", "servers": servers})
}

pub(super) async fn get(State(state): State<HostState>) -> Response {
    let Some(dir) = state.config_dir.as_deref() else {
        return problem::internal();
    };
    match read(dir) {
        Ok((entries, revision)) => Json(view(&entries, revision)).into_response(),
        Err(response) => *response,
    }
}

pub(super) async fn create(State(state): State<HostState>, body: Bytes) -> Response {
    write(state, None, Action::Create, &body).await
}

pub(super) async fn replace(
    State(state): State<HostState>,
    RoutePath(id): RoutePath<String>,
    body: Bytes,
) -> Response {
    write(state, Some(id), Action::Replace, &body).await
}

pub(super) async fn toggle(
    State(state): State<HostState>,
    RoutePath(id): RoutePath<String>,
    body: Bytes,
) -> Response {
    write(state, Some(id), Action::Toggle, &body).await
}

pub(super) async fn remove(
    State(state): State<HostState>,
    RoutePath(id): RoutePath<String>,
    body: Bytes,
) -> Response {
    write(state, Some(id), Action::Remove, &body).await
}

async fn write(state: HostState, target: Option<String>, action: Action, body: &[u8]) -> Response {
    let Some(dir) = state.config_dir.as_deref() else {
        return problem::internal();
    };
    let _guard = state.settings_lock.lock().await;
    let (mut entries, revision) = match read(dir) {
        Ok(found) => found,
        Err(response) => return *response,
    };
    let Ok(edit) = serde_json::from_slice::<Edit>(body) else {
        return problem::malformed();
    };
    if edit.revision != revision {
        return issue(
            StatusCode::CONFLICT,
            "mcp_changed",
            "MCP configuration changed; reload before saving",
        );
    }
    let id = match (target, edit.id) {
        (Some(id), None) | (None, Some(id)) => id,
        _ => return problem::malformed(),
    };
    let previous = entries.get(&id);
    let protected_origin = previous
        .map(fields)
        .filter(|entry| {
            entry["headers"]
                .as_object()
                .is_some_and(|headers| !headers.is_empty())
        })
        .and_then(|entry| origin(&entry["url"]));
    if action == Action::Create && previous.is_some() {
        return issue(
            StatusCode::CONFLICT,
            "mcp_exists",
            "This server id is already declared",
        );
    }
    if action != Action::Create && previous.is_none() {
        return problem::not_found();
    }
    let before = previous.map(fields);
    let kind = before
        .and_then(|entry| entry["type"].as_str())
        .or(edit.transport.as_deref())
        .unwrap_or("http");
    if edit
        .transport
        .as_deref()
        .is_some_and(|requested| requested != kind)
        || !matches!(kind, "http" | "stdio")
        || (kind == "http" && (edit.command.is_some() || edit.env.is_some()))
        || (kind == "stdio" && (edit.url.is_some() || edit.headers.is_some()))
        || (matches!(action, Action::Toggle | Action::Remove)
            && (edit.transport.is_some()
                || edit.command.is_some()
                || edit.env.is_some()
                || edit.url.is_some()
                || edit.headers.is_some()
                || edit.startup_timeout_ms.is_some()
                || edit.call_timeout_ms.is_some()))
        || (action == Action::Remove && edit.enabled.is_some())
    {
        return problem::malformed();
    }
    let changes_command = kind == "stdio"
        && (action == Action::Create
            || edit
                .command
                .as_ref()
                .is_some_and(|argv| before.is_some_and(|entry| entry["command"] != json!(argv)))
            || (action != Action::Remove
                && edit.enabled == Some(true)
                && before.is_some_and(|entry| entry["enabled"] == false)));
    if action == Action::Remove
        || edit.enabled == Some(false)
            && previous.is_some_and(|entry| fields(entry)["enabled"] != false)
    {
        let mut users = std::collections::BTreeSet::new();
        if let Some(conversations) = &state.conversations {
            for roster in [
                conversations.host.live.current(),
                conversations.host.started.clone(),
            ] {
                for persona in roster.personas() {
                    if roster.definition(persona).is_some_and(|def| {
                        def.mcp_servers.contains(&id)
                            || def.mcp.iter().any(|grant| grant.server == id)
                    }) {
                        users.insert(persona.id().to_owned());
                    }
                }
            }
        }
        if !users.is_empty() && !edit.confirm_in_use {
            return issue(
                StatusCode::CONFLICT,
                "mcp_in_use",
                format!(
                    "Personas using this server: {}",
                    users.into_iter().collect::<Vec<_>>().join(", ")
                ),
            );
        }
    }
    if action == Action::Remove {
        entries.remove(&id);
    } else {
        let mut declaration = previous.cloned().unwrap_or_else(|| {
            if kind == "stdio" {
                json!({"withnav":{"type":"stdio"}})
            } else {
                json!({"type":"http"})
            }
        });
        if action == Action::Toggle {
            let Some(enabled) = edit.enabled else {
                return problem::malformed();
            };
            if edit.url.is_some()
                || edit.headers.is_some()
                || edit.startup_timeout_ms.is_some()
                || edit.call_timeout_ms.is_some()
            {
                return problem::malformed();
            }
            if let Some(inner) = declaration.get_mut("withnav") {
                inner["enabled"] = json!(enabled);
            } else {
                declaration["enabled"] = json!(enabled);
            }
        } else {
            if declaration.get("withnav").is_none()
                && edit
                    .headers
                    .as_ref()
                    .is_some_and(|headers| !headers.is_empty())
            {
                declaration = json!({"withnav": declaration});
            }
            let inner = if declaration.get("withnav").is_some() {
                &mut declaration["withnav"]
            } else {
                &mut declaration
            };
            if let Some(url) = edit.url {
                inner["url"] = json!(url);
            }
            if let Some(enabled) = edit.enabled {
                inner["enabled"] = json!(enabled);
            }
            if let Some(ms) = edit.startup_timeout_ms {
                inner["startup_timeout_ms"] = json!(ms);
            }
            if let Some(ms) = edit.call_timeout_ms {
                inner["call_timeout_ms"] = json!(ms);
            }
            if let Some(headers) = edit.headers {
                for (name, value) in headers {
                    inner["headers"][name] = json!(value);
                }
            }
            if let Some(argv) = edit.command {
                inner["command"] = json!(argv);
            }
            if let Some(env) = edit.env {
                for (name, value) in env {
                    inner["env"][name] = json!(value);
                }
            }
        }
        entries.insert(id.clone(), declaration);
    }
    let text = Value::Object(entries.clone()).to_string();
    if let Err(why) = parsed(dir, &text) {
        return issue(StatusCode::BAD_REQUEST, "mcp_invalid", why);
    }
    if changes_command && !edit.confirm_command {
        return issue(
            StatusCode::CONFLICT,
            "mcp_confirm_command",
            "Confirm running this command on the assistant host",
        );
    }
    if action == Action::Replace
        && !edit.confirm_origin
        && protected_origin.is_some()
        && protected_origin != origin(&fields(&entries[&id])["url"])
    {
        return issue(
            StatusCode::CONFLICT,
            "mcp_origin_changed",
            "Confirm sending header references to the new origin",
        );
    }
    if !matches!(read(dir), Ok((_, current)) if current == revision) {
        return issue(
            StatusCode::CONFLICT,
            "mcp_changed",
            "MCP configuration changed; reload before saving",
        );
    }
    if crate::persona_editor::write_atomically(&dir.join(persona_mcp::FILE), text.as_bytes())
        .is_err()
    {
        return problem::internal();
    }
    let status = if action == Action::Create {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    (
        status,
        Json(view(&entries, revision_of(Some(text.as_bytes()), None))),
    )
        .into_response()
}
