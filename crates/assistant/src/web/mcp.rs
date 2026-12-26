//! Owner-only editing of the persona MCP declarations. Only projections leave this module: an HTTP
//! server's origin, the names of its headers and variables, and a program's exact command.
//!
//! The file is the owner's: what the runtime's loader refuses is reported and never rewritten, a
//! linked file is never replaced, and what a request does not name is kept. A program runs on the
//! host as soon as something reads its declaration (the persona editor lists the tools of every
//! enabled server at once), so whatever changes what runs, or lets it run,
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

use super::problem::issue;
use super::{
    HostState,
    problem::{self, Refusal},
};
use crate::mcp_journal::{Change, Journal};
use crate::{persona_editor::present_option, persona_mcp, settings::revision_of};

/// Variables that decide which program, library or start-up code an interpreter or the loader runs.
/// A confirmed command would run something else as soon as the secret or variable they reference
/// changed, with nothing asked again. The common ones only: the list cannot be complete, and the
/// confirmation still names every variable.
const LOADER_NAMES: [&str; 39] = [
    "PATH",
    "GCONV_PATH",
    "GLIBC_TUNABLES",
    "BASH_ENV",
    "ENV",
    "SHELLOPTS",
    "BASHOPTS",
    "PS4",
    "IFS",
    "ZDOTDIR",
    "NODE_OPTIONS",
    "NODE_PATH",
    "PYTHONPATH",
    "PYTHONHOME",
    "PYTHONSTARTUP",
    "PYTHONINSPECT",
    "PYTHONUSERBASE",
    "PYTHONEXECUTABLE",
    "PYTHONPLATLIBDIR",
    "PYTHONWARNINGS",
    "PYTHONBREAKPOINT",
    "PERL5OPT",
    "PERL5LIB",
    "PERLLIB",
    "PERL5DB",
    "RUBYOPT",
    "RUBYLIB",
    "GEM_PATH",
    "GEM_HOME",
    "BUNDLE_GEMFILE",
    "JAVA_TOOL_OPTIONS",
    "JDK_JAVA_OPTIONS",
    "_JAVA_OPTIONS",
    "CLASSPATH",
    "PHPRC",
    "PHP_INI_SCAN_DIR",
    "DOTNET_STARTUP_HOOKS",
    "DOTNET_ADDITIONAL_DEPS",
    "DOTNET_SHARED_STORE",
];
/// The same, by prefix: the loaders' own, functions exported to bash, Lua's and .NET's.
const LOADER_PREFIXES: [&str; 5] = ["LD_", "DYLD_", "BASH_FUNC_", "LUA_", "CORECLR_"];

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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Token {
    header: String,
    value: String,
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
            || self.token.is_some()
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
        revision_of(self.text.as_deref().map(str::as_bytes), None)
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
        let names = |key| fields.get(key).and_then(Value::as_object).into_iter().flat_map(Map::keys)
            .map(|name| json!({"name": name, "set": true})).collect::<Vec<_>>();
        let program = fields["command"][0].as_str().and_then(|path| Path::new(path).file_name());
        let unresolved = found.unresolved.get(id).map(|why| {
            // The loader names the secret, which the owner needs to store it; its name is no secret.
            let secret = why.split_once("names the secret ").and_then(|(_, rest)| rest.split_once(','));
            json!({"code": unresolved_code(why), "secret": secret.map(|(name, _)| name)})
        });
        json!({"id": id, "type": fields["type"], "enabled": fields["enabled"].as_bool().unwrap_or(true),
            "origin": origin(&fields["url"]), "program": program.and_then(|name| name.to_str()), "command": fields["command"],
            "headers": names("headers"), "env": names("env"),
            "startup_timeout_ms": fields["startup_timeout_ms"], "call_timeout_ms": fields["call_timeout_ms"],
            "unresolved": unresolved})
    }).collect();
    json!({"revision": found.revision(), "applies": "next_message", "servers": servers})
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

pub(super) async fn toggle(
    State(state): State<HostState>,
    target: Target,
    body: Body,
) -> Result<Response, Refusal> {
    write(state, Some(target), Action::Toggle, body).await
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

/// Whether the variable `name` changes how a program is found or loaded, whatever its case: Windows
/// ignores it.
pub(crate) fn changes_loading(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    LOADER_NAMES.contains(&name.as_str())
        || LOADER_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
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
    if set.values().any(|value| !one_reference(value)) {
        return Err(diagnostic(
            "value_form",
            format!(
                "a \"{key}\" value is one reference, {{env:NAME}} or {{secret:NAME}}, optionally \
                 after Bearer, Basic or Token and one space (value omitted)"
            ),
        ));
    }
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
    let changes_run = edit.command.is_some() || edit.env.is_some() || edit.remove_env.is_some();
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
    // One the owner wrote by hand can only be removed; none is added or replaced from here.
    if edit
        .env
        .iter()
        .flatten()
        .any(|(name, _)| changes_loading(name))
    {
        return Err(diagnostic(
            "loader_name",
            "this variable changes how a program is found or loaded; name the program by its full \
             path instead (name omitted)",
        ));
    }
    change_references(inner, "env", edit.env, edit.remove_env, false)?;
    // Beside such a variable a confirmation covers nothing: what it references can change later
    // and make the command just confirmed load something else.
    if changes_run
        && inner["env"]
            .as_object()
            .is_some_and(|held| held.keys().any(|name| changes_loading(name)))
    {
        return Err(diagnostic(
            "loader_name_kept",
            "this server keeps a variable that changes how its program is loaded; remove that \
             variable to change the command (name omitted)",
        ));
    }
    Ok(declaration)
}

fn take_back(dir: &Path) {
    if let Err(error) = crate::mcp_journal::undo(dir) {
        tracing::error!(%error, "taking back an MCP save failed");
    }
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
    if let Err(error) = crate::mcp_journal::undo(dir) {
        tracing::error!(%error, "taking back an interrupted MCP save failed");
        return Err(problem::internal().into());
    }
    let current = read(dir)?;
    let edit = match body {
        Ok(body) if body.len() <= MAX_BODY_BYTES && super::pause::json_object(&body) => {
            serde_json::from_slice::<Edit>(&body).ok()
        }
        _ => None,
    };
    let Some(mut edit) = edit else {
        return Err(problem::malformed().into());
    };
    let mut entries = current.entries.clone();
    if edit.revision != current.revision() {
        return Err(issue(
            StatusCode::CONFLICT,
            "mcp_changed",
            "MCP configuration changed; reload before saving",
        )
        .into());
    }
    let id = match (target, edit.id.take()) {
        (Some(Ok(RoutePath(id))), None) | (None, Some(id)) => id,
        (Some(Err(_)), _) => return Err(problem::not_found().into()),
        _ => return Err(problem::malformed().into()),
    };
    let previous = entries.get(&id);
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
    let file = dir.join(persona_mcp::FILE);
    // The atomic write renames a new file over this name: through a link it would leave the file
    // the owner keeps elsewhere untouched and silently disconnected from the assistant.
    if std::fs::symlink_metadata(&file).is_ok_and(|found| found.file_type().is_symlink()) {
        return Err(issue(
            StatusCode::CONFLICT,
            "mcp_linked",
            "persona-mcp.json is a symbolic link; edit its target by hand",
        )
        .into());
    }
    let before = previous.map(fields).cloned();
    let kind = before
        .as_ref()
        .and_then(|entry| entry["type"].as_str())
        .or(edit.transport.as_deref())
        .unwrap_or("http")
        .to_owned();
    let http_fields = edit.url.is_some()
        || edit.headers.is_some()
        || edit.remove_headers.is_some()
        || edit.token.is_some();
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
        return Err(problem::malformed().into());
    }
    let (confirm_command, confirm_origin, confirm_in_use) = (
        edit.confirm_command,
        edit.confirm_origin,
        edit.confirm_in_use,
    );
    // A server whose reference cannot be resolved can be withdrawn as it is.
    let withdraws =
        action == Action::Remove || (action == Action::Toggle && edit.enabled == Some(false));
    let withdraws_stuck = withdraws && current.unresolved.contains_key(&id);
    // The token's header is added as a reference to a secret that is stored only once the whole
    // save is accepted.
    let mut token = None;
    if let Some(typed) = edit.token.take() {
        let Some(value) = crate::mcp_sheet::clean_token(&typed.value) else {
            return Err(refused(
                StatusCode::BAD_REQUEST,
                "mcp_invalid",
                "invalid value for header (value omitted)".to_owned(),
            )
            .into());
        };
        let Ok(name) = crate::mcp_sheet::free_secret_name(dir, &id, |name| {
            super::admin::secret_users(&state, dir, name)
        }) else {
            return Err(refused(
                StatusCode::BAD_REQUEST,
                "mcp_invalid",
                "names a secret which cannot be read".to_owned(),
            )
            .into());
        };
        edit.headers
            .get_or_insert_default()
            .retain(|header, _| !header.eq_ignore_ascii_case(&typed.header));
        edit.headers.get_or_insert_default().insert(
            typed.header.clone(),
            crate::mcp_sheet::reference(&typed.header, &name),
        );
        token = Some((name, value.to_owned()));
    }
    if action == Action::Remove {
        entries.remove(&id);
    } else {
        match declare(previous, &kind, edit) {
            Ok(declaration) => entries.insert(id.clone(), declaration),
            Err(why) => {
                return Err(
                    problem::problem(StatusCode::BAD_REQUEST, "mcp_invalid", vec![why]).into(),
                );
            }
        };
    }
    // Indented: the file stays the owner's to read and edit by hand.
    let Ok(text) = serde_json::to_string_pretty(&entries) else {
        return Err(problem::internal().into());
    };
    let mut next = match parsed(dir, text) {
        Ok(next) => next,
        Err(why) => return Err(refused(StatusCode::BAD_REQUEST, "mcp_invalid", why).into()),
    };
    // Only the edited server is judged: another one out of service stops nothing.
    if token.is_none()
        && !withdraws_stuck
        && let Some((server, why)) = next.unresolved.get_key_value(&id)
    {
        let mut unresolved = diagnostic(unresolved_code(why), why.as_str());
        unresolved.path = format!("/{server}");
        return Err(
            problem::problem(StatusCode::BAD_REQUEST, "mcp_invalid", vec![unresolved]).into(),
        );
    }
    let entries = &next.entries;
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
    if !confirm_origin
        && let (Some(before), Some(after)) = (&before, after)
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
    if !confirm_in_use && (action == Action::Remove || (was_enabled && !is_enabled)) {
        let users = users(&state, &id).await?;
        if !users.is_empty() {
            return Err(problem::problem(StatusCode::CONFLICT, "mcp_in_use", users).into());
        }
    }
    let text = next.text.clone().unwrap_or_default();
    // With a token, the secret and the declaration are one save.
    let mut journal = None;
    if let Some((name, value)) = &token {
        let mut save = Journal {
            secret: None,
            changes: vec![Change {
                file: file.clone(),
                before: current.text.clone(),
                after: text.clone(),
            }],
        };
        match save.store_secret(dir, name, value) {
            Ok(true) => {}
            Ok(false) => {
                take_back(dir);
                return Err(issue(
                    StatusCode::CONFLICT,
                    "mcp_changed",
                    "the secrets changed; reload before saving",
                )
                .into());
            }
            Err(error) => {
                tracing::warn!(%error, "storing an MCP token failed");
                take_back(dir);
                return Err(issue(
                    StatusCode::CONFLICT,
                    "vault_locked",
                    "the secrets vault is locked",
                )
                .into());
            }
        }
        journal = Some(save);
        // Checked again now that the secret it names is stored.
        next = match parsed(dir, text.clone()) {
            Ok(next) if !next.unresolved.contains_key(&id) => next,
            _ => {
                take_back(dir);
                return Err(refused(
                    StatusCode::BAD_REQUEST,
                    "mcp_invalid",
                    "a secret reference cannot be resolved".to_owned(),
                )
                .into());
            }
        };
    }
    match crate::private_file::replace_unchanged(
        &file,
        current.text.as_deref().map(str::as_bytes),
        text.as_bytes(),
    ) {
        Ok(true) => {}
        Ok(false) => {
            take_back(dir);
            return Err(issue(
                StatusCode::CONFLICT,
                "mcp_changed",
                "MCP configuration changed; reload before saving",
            )
            .into());
        }
        Err(error) => {
            tracing::error!(%error, "writing persona-mcp.json failed");
            take_back(dir);
            return Err(problem::internal().into());
        }
    }
    if let Some(journal) = journal
        && let Err(error) = journal.finish(dir)
    {
        tracing::error!(%error, "closing an MCP save failed");
        return Err(issue(
            StatusCode::INTERNAL_SERVER_ERROR,
            "mcp_rolled_back",
            "the save could not be completed and was taken back",
        )
        .into());
    }
    let status = if action == Action::Create {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    let mut body = view(&next);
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
