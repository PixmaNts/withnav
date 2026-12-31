//! Owner-only editing of the persona MCP declarations. Only projections leave this module: an HTTP
//! server's origin, the names of its headers and variables, and a program's exact command.
//!
//! The page reads a server's declaration and sends it back whole. The file is the owner's: what the
//! runtime's loader refuses is reported and never rewritten, and a linked file is never replaced. A
//! program runs on the host as soon as something reads its declaration (the persona editor lists the tools of every
//! enabled server at once), so whatever changes what runs, or lets it run,
//! needs the owner's explicit confirmation.

use std::{
    collections::{BTreeMap, BTreeSet},
    io::ErrorKind,
    path::Path,
    time::Duration,
};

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
use bosco_core::api::web::Diagnostic;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use withnav_harness::mcp::probe::{ProbeFailure, ProbedTool, probe};

use super::problem::issue;
use super::request::object;
use super::{
    HostState,
    problem::{self, Refusal},
};
use crate::administration::{NotWritten, write_servers};
use crate::connections;
use crate::{persona_mcp, settings::revision_of};

/// One declaration is a few references and a command; anything larger is not this body.
const MAX_BODY_BYTES: usize = 64 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    revision: String,
    /// The id of the server a `POST` adds.
    id: Option<String>,
    /// The whole declaration; none when the server is removed.
    server: Option<Declared>,
    /// A token typed in the form: stored as a new secret named from the server's id, and the
    /// header written to name it.
    token: Option<Token>,
    #[serde(default)]
    confirm_origin: bool,
    #[serde(default)]
    confirm_in_use: bool,
    #[serde(default)]
    confirm_command: bool,
}

/// A declaration as the page holds it. What it leaves out is not declared, except the address.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Declared {
    #[serde(rename = "type")]
    transport: String,
    /// The page is shown the origin alone, since a path or a query can hold a key: absent keeps
    /// the stored address.
    url: Option<String>,
    command: Option<Vec<String>>,
    /// Every variable; `null` keeps a value of the file the page was not shown.
    #[serde(default)]
    env: BTreeMap<String, Option<String>>,
    /// Every header, as the variables.
    #[serde(default)]
    headers: BTreeMap<String, Option<String>>,
    enabled: bool,
    startup_timeout_ms: Option<u64>,
    call_timeout_ms: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Token {
    header: String,
    value: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Create,
    Replace,
    Remove,
}

fn diagnostic(code: &str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(code, String::new(), message)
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

/// The file as read: its bytes, its declarations, and why the references of some servers cannot be
/// resolved now, by server id.
struct Found {
    text: Option<String>,
    entries: Map<String, Value>,
    unresolved: BTreeMap<String, String>,
}

impl Found {
    fn revision(&self) -> String {
        revision_of(self.text.as_deref().map(str::as_bytes))
    }
}

/// The stable code of an unresolved reference: the secret is not stored, the vault cannot be read,
/// or the stored value cannot be used there.
fn unresolved_code(why: &str) -> &'static str {
    match reason(why) {
        code @ ("secret_missing" | "secret_unreadable") => code,
        _ => "secret_invalid",
    }
}

fn parsed(dir: &Path, text: String) -> Result<Found, String> {
    let raw = serde_json::from_str::<Map<String, Value>>(&text);
    let unresolved = persona_mcp::well_formed(dir, &text).map_err(|why| {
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
    let entries = raw.map_err(|_| "expected one JSON object of server declarations")?;
    Ok(Found {
        text: Some(text),
        entries,
        unresolved,
    })
}

fn read(dir: &Path) -> Result<Found, Refusal> {
    match std::fs::read_to_string(dir.join(persona_mcp::FILE)) {
        Ok(text) => parsed(dir, text)
            .map_err(|why| refused(StatusCode::CONFLICT, "mcp_unreadable", why).into()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(Found {
            text: None,
            entries: Map::new(),
            unresolved: BTreeMap::new(),
        }),
        Err(_) => Err(issue(
            StatusCode::CONFLICT,
            "mcp_unreadable",
            "could not read persona-mcp.json",
        )
        .into()),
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

fn view(found: &Found) -> Value {
    let servers: Vec<_> = found.entries.iter().map(|(id, entry)| {
        let fields = fields(entry);
        // A reference is shown as it is written. Anything else written by hand could be a piece of
        // a credential: its name alone is told.
        let references = |key| fields.get(key).and_then(Value::as_object).into_iter().flatten()
            .map(|(name, value)| (name.clone(), json!(value.as_str().filter(|value| one_reference(value)))))
            .collect::<Map<_, _>>();
        let unresolved = found.unresolved.get(id).map(|why| {
            // The loader names the secret, which the owner needs to store it; its name is no secret.
            let secret = why.split_once("names the secret ").and_then(|(_, rest)| rest.split_once(','));
            json!({"code": unresolved_code(why), "secret": secret.map(|(name, _)| name)})
        });
        json!({"id": id, "type": fields["type"], "enabled": fields["enabled"].as_bool().unwrap_or(true),
            "origin": origin(&fields["url"]), "command": fields["command"],
            "headers": references("headers"), "env": references("env"),
            "startup_timeout_ms": fields["startup_timeout_ms"], "call_timeout_ms": fields["call_timeout_ms"],
            "unresolved": unresolved})
    }).collect();
    json!({"revision": found.revision(), "applies": "next_message", "servers": servers})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Server {
    url: String,
    /// References to stored secrets, by header name.
    #[serde(default)]
    headers: BTreeMap<String, String>,
}

/// How long a server has to answer and list its tools.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
/// The most of a server's words shown under a tool.
const MAX_DESCRIPTION: usize = 120;

fn told(tool: ProbedTool) -> Value {
    // One line of plain text: what could reorder or hide the line is a space.
    let line: String = tool
        .description
        .chars()
        .map(|c| match c {
            '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    let description = match line.char_indices().nth(MAX_DESCRIPTION) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line,
    };
    json!({"name": tool.name, "description": description, "read_only": tool.read_only})
}

/// `POST /api/v1/admin/mcp-test`: `200` with `{ok: true, tools}` or `{ok: false, problem}`;
/// the server is reached with its references resolved, and nothing is written.
pub(super) async fn test(State(state): State<HostState>, body: Body) -> Result<Response, Refusal> {
    let Some(dir) = state.config_dir.as_deref() else {
        return Err(problem::internal().into());
    };
    let Server { url, headers } = object(body, MAX_BODY_BYTES)?;
    let invalid = || {
        let why = "an http(s) URL without credentials, one reference to a stored secret per header";
        Refusal::from(issue(StatusCode::BAD_REQUEST, "mcp_invalid", why))
    };
    let address = reqwest::Url::parse(&url).is_ok_and(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.username().is_empty()
            && url.password().is_none()
    });
    if !address || url.contains("{env:") {
        return Err(invalid());
    }
    let mut sent = Vec::new();
    let mut secrets = Vec::new();
    for (name, value) in &headers {
        let header = reqwest::header::HeaderName::from_bytes(name.as_bytes()).is_ok();
        let Some(secret) = connections::named_secret(value).filter(|_| header) else {
            return Err(invalid());
        };
        let Ok(stored) = crate::secrets::get(dir, secret) else {
            let why = "the secrets vault is locked";
            return Err(issue(StatusCode::CONFLICT, "vault_locked", why).into());
        };
        let Some(stored) = stored else {
            return Err(issue(StatusCode::CONFLICT, "secret_missing", secret).into());
        };
        sent.push((
            name.clone(),
            value.replace(&format!("{{secret:{secret}}}"), &stored),
        ));
        secrets.push(stored);
    }
    Ok(match probe(&url, &sent, PROBE_TIMEOUT).await {
        Ok(mut tools) => {
            // A name is shown, written in a definition and told to a model: never one holding
            // a token.
            let holds = |text: &str| secrets.iter().any(|secret| text.contains(secret.as_str()));
            tools.retain(|tool| !holds(&tool.name));
            for tool in &mut tools {
                if holds(&tool.description) {
                    tool.description.clear();
                }
            }
            let tools: Vec<Value> = tools.into_iter().map(told).collect();
            Json(json!({"ok": true, "tools": tools})).into_response()
        }
        Err(failure) => {
            let problem = match failure {
                ProbeFailure::Unauthorized => "token_refused",
                ProbeFailure::OAuth => "oauth",
                ProbeFailure::Unreachable => "unreachable",
                ProbeFailure::Certificate => "certificate",
                ProbeFailure::Redirected => "redirected",
                ProbeFailure::NotMcp => "not_mcp",
            };
            Json(json!({"ok": false, "problem": problem})).into_response()
        }
    })
}

pub(super) async fn get(State(state): State<HostState>) -> Result<Response, Refusal> {
    let Some(dir) = state.config_dir.as_deref() else {
        return Err(problem::internal().into());
    };
    let found = read(dir)?;
    Ok(Json(view(&found)).into_response())
}

/// The server a route names; an id that does not decode names none.
type Target = Result<RoutePath<String>, PathRejection>;

type Body = Result<Bytes, BytesRejection>;

pub(super) async fn create(
    State(state): State<HostState>,
    body: Body,
) -> Result<Response, Refusal> {
    write(state, None, Action::Create, body).await
}

pub(super) async fn replace(
    State(state): State<HostState>,
    target: Target,
    body: Body,
) -> Result<Response, Refusal> {
    write(state, Some(target), Action::Replace, body).await
}

pub(super) async fn remove(
    State(state): State<HostState>,
    target: Target,
    body: Body,
) -> Result<Response, Refusal> {
    write(state, Some(target), Action::Remove, body).await
}

/// The personas and workflows that would lose server `id`. A persona counts by its definition in
/// effect and by its file. Definition files that cannot be read are one more entry,
/// `incomplete`: an unknown user is asked about like a known one.
async fn users(state: &HostState, id: &str) -> Result<Vec<Diagnostic>, Refusal> {
    let mut personas = BTreeSet::new();
    let mut incomplete = false;
    if let Some(conversations) = &state.conversations {
        let host = &conversations.host;
        let on_disk = crate::personas::Roster::load(&host.dirs.personas_dir);
        incomplete = on_disk.is_err();
        for roster in [host.live.current()]
            .into_iter()
            .chain(on_disk.ok().map(std::sync::Arc::new))
        {
            for persona in roster.personas() {
                if roster.definition(persona).is_some_and(|definition| {
                    definition
                        .header
                        .mcp_servers
                        .iter()
                        .any(|server| server == id)
                        || definition.header.mcp.iter().any(|grant| grant.server == id)
                }) {
                    personas.insert(persona.id().to_owned());
                }
            }
        }
    }
    let server = id.to_owned();
    let workflows = super::request::engine_read(state.engine.clone(), move |engine| {
        let mut found = Vec::new();
        let mut query = bosco_core::api::web::WorkflowQuery {
            cursor: None,
            limit: Some(200),
        };
        loop {
            let page = engine.workflows(&query)?;
            for item in page.items {
                if let Some(active) = engine.workflow_definition(&item.id)?
                    && bosco_core::definitions::workflow::Workflow::read(&active.definition)
                        .iter()
                        .flat_map(bosco_core::definitions::rights::tools)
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
    .await?;
    Ok(personas
        .into_iter()
        .map(|id| diagnostic("persona", id))
        .chain(workflows.into_iter().map(|id| diagnostic("workflow", id)))
        .chain(incomplete.then(|| {
            diagnostic(
                "incomplete",
                "some persona definitions could not be read; others may use this server",
            )
        }))
        .collect())
}

/// Whether `value` is what the owner may type for a header or a variable: one reference, alone or
/// after an authentication scheme and one space. The loader also accepts text around a reference;
/// typed here, that text could be a piece of a credential, stored in clear.
fn one_reference(value: &str) -> bool {
    let reference = ["Bearer ", "Basic ", "Token "]
        .iter()
        .find_map(|scheme| value.strip_prefix(scheme))
        .unwrap_or(value);
    let named = |marker: &str| {
        reference
            .strip_prefix(marker)
            .and_then(|rest| rest.strip_suffix('}'))
    };
    named("{secret:").is_some_and(crate::secrets::valid_name)
        || named("{env:").is_some_and(|name| {
            !name.is_empty()
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        })
}

/// Puts `sent` under `key` as the whole set. A value the file already holds under its name stays
/// whatever its form; a new one is one reference.
fn set_references(
    fields: &mut Map<String, Value>,
    key: &str,
    sent: BTreeMap<String, Option<String>>,
) -> Result<(), Diagnostic> {
    let stored = fields.get(key).and_then(Value::as_object);
    let had_some = stored.is_some_and(|stored| !stored.is_empty());
    let mut next = Map::new();
    for (name, value) in sent {
        let kept = stored.and_then(|stored| stored.get(&name));
        let value = match value {
            None => kept.cloned(),
            Some(value) => (kept.is_some_and(|kept| *kept == value) || one_reference(&value))
                .then(|| json!(value)),
        };
        let Some(value) = value else {
            return Err(diagnostic(
                "value_form",
                format!(
                    "a \"{key}\" value is one reference, {{env:NAME}} or {{secret:NAME}}, \
                     optionally after Bearer, Basic or Token and one space (value omitted)"
                ),
            ));
        };
        next.insert(name, value);
    }
    if !next.is_empty() {
        fields.insert(key.to_owned(), Value::Object(next));
    } else if had_some {
        fields.remove(key);
    }
    Ok(())
}

/// The declaration `previous` becomes once it says what `sent` says. A plain HTTP declaration that
/// gets headers is wrapped, the only form that may hold them.
fn declare(previous: Option<&Value>, sent: Declared) -> Result<Value, Diagnostic> {
    let names: BTreeSet<_> = sent
        .headers
        .keys()
        .map(|name| name.to_ascii_lowercase())
        .collect();
    if names.len() != sent.headers.len() {
        return Err(diagnostic(
            "duplicate_name",
            "one header is stated twice (name omitted)",
        ));
    }
    let mut declaration = previous.cloned().unwrap_or_else(|| json!({}));
    let wraps = sent.transport == "stdio" || !sent.headers.is_empty();
    if wraps && declaration.get("withnav").is_none() {
        declaration = json!({"withnav": declaration});
    }
    let inner = match declaration.get("withnav") {
        Some(_) => &mut declaration["withnav"],
        None => &mut declaration,
    };
    let inner = inner.as_object_mut().expect("a declaration is an object");
    inner.insert("type".to_owned(), json!(sent.transport));
    if let Some(url) = sent.url {
        inner.insert("url".to_owned(), json!(url));
    }
    for (key, value) in [
        ("command", sent.command.map(|argv| json!(argv))),
        (
            "startup_timeout_ms",
            sent.startup_timeout_ms.map(Value::from),
        ),
        ("call_timeout_ms", sent.call_timeout_ms.map(Value::from)),
    ] {
        match value {
            Some(value) => inner.insert(key.to_owned(), value),
            None => inner.remove(key),
        };
    }
    if sent.enabled != (inner.get("enabled") != Some(&json!(false))) {
        inner.insert("enabled".to_owned(), json!(sent.enabled));
    }
    set_references(inner, "headers", sent.headers)?;
    set_references(inner, "env", sent.env)?;
    Ok(declaration)
}

/// `declaration` disabled, and otherwise as it is.
fn disabled(declaration: &Value) -> Value {
    let mut off = declaration.clone();
    match off.get("withnav") {
        Some(_) => off["withnav"]["enabled"] = json!(false),
        None => off["enabled"] = json!(false),
    }
    off
}

/// The id of the server edited: the path's, or for a new one the body's.
fn edited_id(target: Option<Target>, edit: &mut Edit) -> Result<String, Refusal> {
    match (target, edit.id.take()) {
        (Some(Ok(RoutePath(id))), None) | (None, Some(id)) => Ok(id),
        (Some(Err(_)), _) => Err(problem::not_found().into()),
        _ => Err(problem::malformed().into()),
    }
}

/// Refuses an edit that does not fit what is declared: a new server under a taken id, a change
/// of an unknown one, a declaration or a token where the action takes none.
fn check_edit(action: Action, previous: Option<&Value>, edit: &Edit) -> Result<(), Refusal> {
    if action == Action::Create && previous.is_some() {
        return Err(issue(
            StatusCode::CONFLICT,
            "mcp_exists",
            "This server id is already declared",
        )
        .into());
    }
    if action != Action::Create && previous.is_none() {
        return Err(problem::not_found().into());
    }
    if edit.server.is_some() == (action == Action::Remove)
        || (edit.server.is_none() && edit.token.is_some())
    {
        return Err(problem::malformed().into());
    }
    Ok(())
}

/// Puts the header naming a new secret into the declaration when a token was typed; returns the
/// secret's name and value.
fn add_token(
    state: &HostState,
    dir: &Path,
    id: &str,
    edit: &mut Edit,
) -> Result<Option<(String, String)>, Refusal> {
    let (Some(typed), Some(server)) = (edit.token.take(), &mut edit.server) else {
        return Ok(None);
    };
    let Some(value) = connections::clean_token(&typed.value) else {
        return Err(refused(
            StatusCode::BAD_REQUEST,
            "mcp_invalid",
            "invalid value for header (value omitted)".to_owned(),
        )
        .into());
    };
    let Ok(name) = connections::free_secret_name(dir, id, |name| {
        super::admin::secret_users(&state.engine, dir, name)
    }) else {
        return Err(refused(
            StatusCode::BAD_REQUEST,
            "mcp_invalid",
            "names a secret which cannot be read".to_owned(),
        )
        .into());
    };
    server
        .headers
        .retain(|header, _| !header.eq_ignore_ascii_case(&typed.header));
    server.headers.insert(
        typed.header.clone(),
        Some(connections::reference(&typed.header, &name)),
    );
    Ok(Some((name, value.to_owned())))
}

/// Whether a declaration's `fields` say it is in service; none says nothing is.
fn enabled(fields: Option<&Value>) -> bool {
    fields.is_some_and(|fields| fields["enabled"] != false)
}

/// Refuses a change of the program run, or of where stored references are sent, that the owner
/// has not confirmed.
fn check_confirmations(
    before: Option<&Value>,
    after: Option<&Value>,
    edit: &Edit,
) -> Result<(), Refusal> {
    // A variable (a preloaded library, a search path) changes what a program does as surely as an
    // argument. A disabled server asks too: what is stored is what a later enabling would run.
    let changes_command = after.is_some_and(|after| {
        after["type"] == "stdio"
            && (before.is_none_or(|before| {
                before["command"] != after["command"] || before["env"] != after["env"]
            }) || (enabled(Some(after)) && !enabled(before)))
    });
    if changes_command && !edit.confirm_command {
        return Err(issue(
            StatusCode::CONFLICT,
            "mcp_confirm_command",
            "Confirm running this command on Bosco's host",
        )
        .into());
    }
    let has_headers = |entry: &Value| {
        entry["headers"]
            .as_object()
            .is_some_and(|headers| !headers.is_empty())
    };
    if !edit.confirm_origin
        && let (Some(before), Some(after)) = (before, after)
        && has_headers(before)
        && has_headers(after)
        && origin(&before["url"]) != origin(&after["url"])
    {
        return Err(issue(
            StatusCode::CONFLICT,
            "mcp_origin_changed",
            "Confirm sending header references to the new origin",
        )
        .into());
    }
    Ok(())
}

/// Stores the typed token, then the declarations, over `previous` as it was read.
fn store(
    dir: &Path,
    previous: Option<&str>,
    text: &str,
    token: Option<&(String, String)>,
) -> Result<(), Refusal> {
    // The secret first: a declaration never names one that is not stored.
    if let Some((name, value)) = token
        && let Err(error) = crate::secrets::set(dir, name, value)
    {
        tracing::warn!(%error, "storing an MCP token failed");
        return Err(issue(
            StatusCode::CONFLICT,
            "vault_locked",
            "the secrets vault is locked",
        )
        .into());
    }
    write_servers(dir, previous, text).map_err(|not| match not {
        NotWritten::Linked => Refusal::from(issue(
            StatusCode::CONFLICT,
            "mcp_linked",
            "persona-mcp.json is a symbolic link; edit its target by hand",
        )),
        NotWritten::Changed => issue(
            StatusCode::CONFLICT,
            "mcp_changed",
            "MCP configuration changed; reload before saving",
        )
        .into(),
        NotWritten::Failed(error) => {
            tracing::error!(%error, "writing persona-mcp.json failed");
            problem::internal().into()
        }
    })?;
    Ok(())
}

async fn write(
    state: HostState,
    target: Option<Target>,
    action: Action,
    body: Body,
) -> Result<Response, Refusal> {
    let Some(dir) = state.config_dir.as_deref() else {
        return Err(problem::internal().into());
    };
    let _guard = state.settings_lock.lock().await;
    // A persona's definition is checked against the declared servers when it is saved: holding the
    // editor's lock too, no grant appears between the check of who uses a server and its removal.
    let _edits = match &state.conversations {
        Some(conversations) => Some(conversations.host.edits.lock().await),
        None => None,
    };
    let current = read(dir)?;
    let mut edit: Edit = object(body, MAX_BODY_BYTES)?;
    let mut entries = current.entries.clone();
    if edit.revision != current.revision() {
        return Err(issue(
            StatusCode::CONFLICT,
            "mcp_changed",
            "MCP configuration changed; reload before saving",
        )
        .into());
    }
    let id = edited_id(target, &mut edit)?;
    let previous = entries.get(&id);
    check_edit(action, previous, &edit)?;
    let before = previous.map(fields).cloned();
    // The token's header is added as a reference to a secret that is stored only once the whole
    // save is accepted.
    let token = add_token(&state, dir, &id, &mut edit)?;
    // A server whose reference cannot be resolved can be withdrawn as it is.
    let mut withdraws_stuck = current.unresolved.contains_key(&id);
    if let Some(server) = edit.server.take() {
        match declare(previous, server) {
            Ok(declaration) => {
                withdraws_stuck &= previous.is_some_and(|kept| disabled(kept) == declaration);
                entries.insert(id.clone(), declaration);
            }
            Err(why) => {
                return Err(
                    problem::problem(StatusCode::BAD_REQUEST, "mcp_invalid", vec![why]).into(),
                );
            }
        }
    } else {
        entries.remove(&id);
    }
    // Indented: the file stays the owner's to read and edit by hand.
    let Ok(text) = serde_json::to_string_pretty(&entries) else {
        return Err(problem::internal().into());
    };
    let next = match parsed(dir, text) {
        Ok(next) => next,
        Err(why) => return Err(refused(StatusCode::BAD_REQUEST, "mcp_invalid", why).into()),
    };
    // Only the edited server is judged: another one out of service stops nothing.
    if !withdraws_stuck
        && let Some((server, why)) = next.unresolved.get_key_value(&id)
        // The token's own secret is stored only once the whole save is accepted.
        && token.as_ref().is_none_or(|(name, _)| !why.contains(name.as_str()))
    {
        let mut unresolved = diagnostic(unresolved_code(why), why.as_str());
        unresolved.path = format!("/{server}");
        return Err(
            problem::problem(StatusCode::BAD_REQUEST, "mcp_invalid", vec![unresolved]).into(),
        );
    }
    let entries = &next.entries;
    let after = entries.get(&id).map(fields);
    check_confirmations(before.as_ref(), after, &edit)?;
    let disabling = enabled(before.as_ref()) && !enabled(after);
    if !edit.confirm_in_use && (action == Action::Remove || disabling) {
        let users = users(&state, &id).await?;
        if !users.is_empty() {
            return Err(problem::problem(StatusCode::CONFLICT, "mcp_in_use", users).into());
        }
    }
    let text = next.text.clone().unwrap_or_default();
    store(dir, current.text.as_deref(), &text, token.as_ref())?;
    let status = if action == Action::Create {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    let mut body = view(&match token {
        Some(_) => read(dir)?,
        None => next,
    });
    drop(_guard);
    // In service at once: each persona's conversations take it up at their next message.
    if let (Some(conversations), Some(saved)) = (&state.conversations, _edits) {
        let refused = conversations.host.put_all_in_service(saved).await;
        if !refused.is_empty() {
            body["not_in_service"] = json!(refused);
        }
    }
    Ok((status, Json(body)).into_response())
}
