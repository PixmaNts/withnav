//! Owner-only editing of the persona MCP declarations. Only projections leave this module: an HTTP
//! server's origin, the names of its headers and variables, and a program's exact command.
//!
//! The file is the owner's: what the runtime's loader refuses is reported and never rewritten, a
//! linked file is never replaced, and what a request does not name is kept. A program runs on the
//! host as soon as something reads its declaration (the persona editor lists the tools of every
//! enabled server, without waiting for a restart), so whatever changes what runs, or lets it run,
//! needs the owner's explicit confirmation.

use std::{
    collections::{BTreeMap, BTreeSet},
    io::ErrorKind,
    path::Path,
};

use assistant_api::web::Diagnostic;
use axum::{
    Json,
    body::Bytes,
    extract::{
        Path as RoutePath, State,
        rejection::{BytesRejection, PathRejection},
    },
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{HostState, problem};
use crate::{persona_editor::present_option, persona_mcp, settings::revision_of};

/// One declaration is a few references and a command; anything larger is not this body.
const MAX_BODY_BYTES: usize = 64 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    revision: String,
    id: Option<String>,
    #[serde(rename = "type")]
    transport: Option<String>,
    command: Option<Vec<String>>,
    env: Option<BTreeMap<String, String>>,
    /// Variables to remove by exact name; every one not named is kept.
    remove_env: Option<BTreeSet<String>>,
    url: Option<String>,
    headers: Option<BTreeMap<String, String>>,
    /// Headers to remove by name, whatever its case; every one not named is kept.
    remove_headers: Option<BTreeSet<String>>,
    /// `null` goes back to the default; an absent one is kept.
    #[serde(default, deserialize_with = "present_option")]
    startup_timeout_ms: Option<Option<u64>>,
    #[serde(default, deserialize_with = "present_option")]
    call_timeout_ms: Option<Option<u64>>,
    enabled: Option<bool>,
    #[serde(default)]
    confirm_origin: bool,
    #[serde(default)]
    confirm_in_use: bool,
    #[serde(default)]
    confirm_command: bool,
}

impl Edit {
    /// Whether it names anything but which server, whether it is enabled, and confirmations.
    fn declares(&self) -> bool {
        self.transport.is_some()
            || self.command.is_some()
            || self.env.is_some()
            || self.remove_env.is_some()
            || self.url.is_some()
            || self.headers.is_some()
            || self.remove_headers.is_some()
            || self.startup_timeout_ms.is_some()
            || self.call_timeout_ms.is_some()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Create,
    Replace,
    Toggle,
    Remove,
}

fn diagnostic(code: &str, message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        code: code.into(),
        path: String::new(),
        step_id: None,
        message: message.into(),
    }
}

fn issue(status: StatusCode, code: &'static str, message: impl Into<String>) -> Response {
    problem::problem(status, code, vec![diagnostic(code, message)])
}

/// A declaration the loader refuses, with the stable code of its reason beside its message.
fn refused(status: StatusCode, code: &'static str, why: String) -> Response {
    problem::problem(status, code, vec![diagnostic(reason(&why), why)])
}

/// The stable code of a loader refusal, so a page can say it in the owner's language. Read from
/// the loader's own text: it stays the only judge of a declaration, and a wording this does not
/// know falls back to `declaration`.
fn reason(why: &str) -> &'static str {
    let any = |texts: &[&str]| texts.iter().any(|text| why.contains(text));
    if why.starts_with("expected one JSON object") {
        "not_json"
    } else if why.starts_with("server id must") {
        "server_id"
    } else if why.starts_with("url must") {
        "url"
    } else if any(&["command must", "\"command\" is"]) {
        "command"
    } else if any(&["no value is written in this file"]) {
        "literal_value"
    } else if any(&["which is not set"]) {
        "secret_missing"
    } else if any(&["which cannot be read"]) {
        "secret_unreadable"
    } else if any(&[
        "secret reference",
        "environment interpolation",
        "invalid value for header",
    ]) {
        "reference"
    } else if any(&["invalid header name", "is set by the MCP transport"]) {
        "header_name"
    } else if any(&["invalid environment entry"]) {
        "env_name"
    } else if any(&["timeouts must"]) {
        "timeout"
    } else {
        "declaration"
    }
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
            .map_err(|why| Box::new(refused(StatusCode::CONFLICT, "mcp_unreadable", why))),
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

/// The server a route names; an id that does not decode names none.
type Target = Result<RoutePath<String>, PathRejection>;

type Body = Result<Bytes, BytesRejection>;

pub(super) async fn create(State(state): State<HostState>, body: Body) -> Response {
    write(state, None, Action::Create, body).await
}

pub(super) async fn replace(
    State(state): State<HostState>,
    target: Target,
    body: Body,
) -> Response {
    write(state, Some(target), Action::Replace, body).await
}

pub(super) async fn toggle(State(state): State<HostState>, target: Target, body: Body) -> Response {
    write(state, Some(target), Action::Toggle, body).await
}

pub(super) async fn remove(State(state): State<HostState>, target: Target, body: Body) -> Response {
    write(state, Some(target), Action::Remove, body).await
}

/// The personas and workflows that would lose server `id`. A persona counts by its definition in
/// effect, by the one its running service started with, and by its file, which a persona created
/// since then waits in until the next start.
async fn users(state: &HostState, id: &str) -> Result<Vec<Diagnostic>, Box<Response>> {
    let mut personas = BTreeSet::new();
    if let Some(conversations) = &state.conversations {
        let host = &conversations.host;
        // A definition the next start would refuse has no usable grant, and its own page says so.
        let on_disk = crate::personas::Roster::load(&host.dirs.personas_dir).ok();
        for roster in [host.live.current(), host.started.clone()]
            .into_iter()
            .chain(on_disk.map(std::sync::Arc::new))
        {
            for persona in roster.personas() {
                if roster.definition(persona).is_some_and(|definition| {
                    definition.mcp_servers.iter().any(|server| server == id)
                        || definition.mcp.iter().any(|grant| grant.server == id)
                }) {
                    personas.insert(persona.id().to_owned());
                }
            }
        }
    }
    let server = id.to_owned();
    let workflows = super::handlers::engine_read(state.engine.clone(), move |engine| {
        let mut found = Vec::new();
        let mut query = assistant_api::web::WorkflowQuery {
            cursor: None,
            limit: Some(200),
        };
        loop {
            let page = engine.workflows(&query)?;
            for item in page.items {
                if let Some(active) = engine.workflow_definition(&item.id)?
                    && assistant_core::definitions::rights::tools(&active.definition)
                        .iter()
                        .any(|(named, _)| *named == server)
                {
                    found.push(item.id);
                }
            }
            query.cursor = page.next_cursor;
            if query.cursor.is_none() {
                return Ok(found);
            }
        }
    })
    .await
    .map_err(|failure| Box::new(failure.into_response()))?;
    Ok(personas
        .into_iter()
        .map(|id| diagnostic("persona", id))
        .chain(workflows.into_iter().map(|id| diagnostic("workflow", id)))
        .collect())
}

/// Applies the references `set` and the names `remove` to `fields[key]`, keeping every other one.
/// Header names are one name whatever their case (`fold`), so a replaced header never stays beside
/// its new spelling.
fn change_references(
    fields: &mut Value,
    key: &str,
    set: Option<BTreeMap<String, String>>,
    remove: Option<BTreeSet<String>>,
    fold: bool,
) -> Result<(), Diagnostic> {
    if set.is_none() && remove.is_none() {
        return Ok(());
    }
    let same = |a: &str, b: &str| a == b || (fold && a.eq_ignore_ascii_case(b));
    let set = set.unwrap_or_default();
    let remove = remove.unwrap_or_default();
    let mut held = fields[key].as_object().cloned().unwrap_or_default();
    let twice = set.keys().enumerate().any(|(at, name)| {
        set.keys().skip(at + 1).any(|other| same(name, other))
            || remove.iter().any(|other| same(name, other))
    });
    if twice {
        return Err(diagnostic(
            "duplicate_name",
            format!("one name is stated twice in \"{key}\" (name omitted)"),
        ));
    }
    if remove
        .iter()
        .any(|name| !held.keys().any(|kept| same(kept, name)))
    {
        return Err(diagnostic(
            "unknown_name",
            format!("a name to remove is not in \"{key}\" (name omitted)"),
        ));
    }
    held.retain(|kept, _| !remove.iter().chain(set.keys()).any(|name| same(kept, name)));
    held.extend(set.into_iter().map(|(name, value)| (name, json!(value))));
    if held.is_empty() {
        fields
            .as_object_mut()
            .expect("a declaration is an object")
            .remove(key);
    } else {
        fields[key] = Value::Object(held);
    }
    Ok(())
}

/// The declaration `previous` becomes with `edit` applied. A plain HTTP declaration that gets
/// headers is wrapped, the only form that may hold them.
fn declare(previous: Option<&Value>, kind: &str, edit: Edit) -> Result<Value, Diagnostic> {
    let mut declaration = previous.cloned().unwrap_or_else(|| match kind {
        "stdio" => json!({"withnav": {"type": "stdio"}}),
        _ => json!({"type": "http"}),
    });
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
    if let Some(argv) = edit.command {
        inner["command"] = json!(argv);
    }
    if let Some(enabled) = edit.enabled {
        inner["enabled"] = json!(enabled);
    }
    for (key, value) in [
        ("startup_timeout_ms", edit.startup_timeout_ms),
        ("call_timeout_ms", edit.call_timeout_ms),
    ] {
        match value {
            None => {}
            Some(Some(ms)) => inner[key] = json!(ms),
            Some(None) => {
                inner
                    .as_object_mut()
                    .expect("a declaration is an object")
                    .remove(key);
            }
        }
    }
    change_references(inner, "headers", edit.headers, edit.remove_headers, true)?;
    change_references(inner, "env", edit.env, edit.remove_env, false)?;
    Ok(declaration)
}

async fn write(state: HostState, target: Option<Target>, action: Action, body: Body) -> Response {
    let Some(dir) = state.config_dir.as_deref() else {
        return problem::internal();
    };
    let _guard = state.settings_lock.lock().await;
    // A persona's definition is checked against the declared servers when it is saved: holding the
    // editor's lock too, no grant appears between the check of who uses a server and its removal.
    let _edits = match &state.conversations {
        Some(conversations) => Some(conversations.host.edits.lock().await),
        None => None,
    };
    let (mut entries, revision) = match read(dir) {
        Ok(found) => found,
        Err(response) => return *response,
    };
    let edit = match body {
        Ok(body) if body.len() <= MAX_BODY_BYTES && super::pause::json_object(&body) => {
            serde_json::from_slice::<Edit>(&body).ok()
        }
        _ => None,
    };
    let Some(mut edit) = edit else {
        return problem::malformed();
    };
    if edit.revision != revision {
        return issue(
            StatusCode::CONFLICT,
            "mcp_changed",
            "MCP configuration changed; reload before saving",
        );
    }
    let id = match (target, edit.id.take()) {
        (Some(Ok(RoutePath(id))), None) | (None, Some(id)) => id,
        (Some(Err(_)), _) => return problem::not_found(),
        _ => return problem::malformed(),
    };
    let previous = entries.get(&id);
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
    let file = dir.join(persona_mcp::FILE);
    // The atomic write renames a new file over this name: through a link it would leave the file
    // the owner keeps elsewhere untouched and silently disconnected from the assistant.
    if std::fs::symlink_metadata(&file).is_ok_and(|found| found.file_type().is_symlink()) {
        return issue(
            StatusCode::CONFLICT,
            "mcp_linked",
            "persona-mcp.json is a symbolic link; edit its target by hand",
        );
    }
    let before = previous.map(fields).cloned();
    let kind = before
        .as_ref()
        .and_then(|entry| entry["type"].as_str())
        .or(edit.transport.as_deref())
        .unwrap_or("http")
        .to_owned();
    let http_fields = edit.url.is_some() || edit.headers.is_some() || edit.remove_headers.is_some();
    let stdio_fields = edit.command.is_some() || edit.env.is_some() || edit.remove_env.is_some();
    let misplaced = match kind.as_str() {
        "http" => stdio_fields,
        "stdio" => http_fields,
        _ => true,
    };
    if misplaced
        || edit
            .transport
            .as_deref()
            .is_some_and(|requested| requested != kind)
        || match action {
            Action::Toggle => edit.declares() || edit.enabled.is_none(),
            Action::Remove => edit.declares() || edit.enabled.is_some(),
            Action::Create | Action::Replace => false,
        }
    {
        return problem::malformed();
    }
    let (confirm_command, confirm_origin, confirm_in_use) = (
        edit.confirm_command,
        edit.confirm_origin,
        edit.confirm_in_use,
    );
    if action == Action::Remove {
        entries.remove(&id);
    } else {
        match declare(previous, &kind, edit) {
            Ok(declaration) => entries.insert(id.clone(), declaration),
            Err(why) => {
                return problem::problem(StatusCode::BAD_REQUEST, "mcp_invalid", vec![why]);
            }
        };
    }
    // Indented: the file stays the owner's to read and edit by hand.
    let Ok(text) = serde_json::to_string_pretty(&entries) else {
        return problem::internal();
    };
    if let Err(why) = parsed(dir, &text) {
        return refused(StatusCode::BAD_REQUEST, "mcp_invalid", why);
    }
    let after = entries.get(&id).map(fields);
    let enabled = |entry: &Value| entry["enabled"] != false;
    let was_enabled = before.as_ref().is_some_and(enabled);
    let is_enabled = after.is_some_and(enabled);
    // A variable (a preloaded library, a search path) changes what a program does as surely as an
    // argument. A disabled server asks too: what is stored is what a later enabling would run.
    let changes_command = kind == "stdio"
        && after.is_some_and(|after| {
            before.as_ref().is_none_or(|before| {
                before["command"] != after["command"] || before["env"] != after["env"]
            }) || (is_enabled && !was_enabled)
        });
    if changes_command && !confirm_command {
        return issue(
            StatusCode::CONFLICT,
            "mcp_confirm_command",
            "Confirm running this command on the assistant host",
        );
    }
    let has_headers = |entry: &Value| {
        entry["headers"]
            .as_object()
            .is_some_and(|headers| !headers.is_empty())
    };
    if !confirm_origin
        && let (Some(before), Some(after)) = (&before, after)
        && has_headers(before)
        && has_headers(after)
        && origin(&before["url"]) != origin(&after["url"])
    {
        return issue(
            StatusCode::CONFLICT,
            "mcp_origin_changed",
            "Confirm sending header references to the new origin",
        );
    }
    if !confirm_in_use && (action == Action::Remove || (was_enabled && !is_enabled)) {
        match users(&state, &id).await {
            Ok(users) if users.is_empty() => {}
            Ok(users) => return problem::problem(StatusCode::CONFLICT, "mcp_in_use", users),
            Err(response) => return *response,
        }
    }
    if !matches!(read(dir), Ok((_, current)) if current == revision) {
        return issue(
            StatusCode::CONFLICT,
            "mcp_changed",
            "MCP configuration changed; reload before saving",
        );
    }
    if let Err(error) = crate::persona_editor::write_atomically(&file, text.as_bytes()) {
        tracing::error!(%error, "writing persona-mcp.json failed");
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
