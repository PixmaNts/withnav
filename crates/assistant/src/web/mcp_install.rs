//! The two Owner routes behind the sheet `mcp_draft` prepares. `mcp-test` connects to the server
//! and lists its tools, saving nothing. `mcp-install` stores the token, declares the server and
//! grants the ticked tools to one persona, all of it or nothing ([`crate::mcp_journal`]). The
//! token comes in these two bodies only: no answer, log line or file repeats it.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use assistant_api::web::Diagnostic;
use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use withnav_harness::mcp::probe::{ProbeFailure, ProbedTool, probe};

use super::{HostState, problem};
use crate::mcp_journal::{Change, Journal, undo};
use crate::persona_editor::{DefinitionEdit, PersonaEditor, ServerEdit};
use crate::persona_host::HostCore;
use crate::personas::Persona;

/// A token, a few references and a list of tool names; anything larger is not this body.
const MAX_BODY_BYTES: usize = 64 * 1024;
/// How long a server has to answer and list its tools.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Deserialize)]
pub(super) struct Server {
    id: String,
    url: String,
    /// References to stored secrets, by header name.
    #[serde(default)]
    headers: BTreeMap<String, String>,
    token_header: Option<String>,
    token: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct Install {
    #[serde(flatten)]
    server: Server,
    revision: String,
    persona: String,
    #[serde(default)]
    tools: Vec<String>,
    #[serde(default)]
    replace: bool,
}

fn refused(status: StatusCode, code: &'static str, message: impl Into<String>) -> Response {
    let diagnostic = Diagnostic {
        code: code.into(),
        path: String::new(),
        step_id: None,
        message: message.into(),
    };
    problem::problem(status, code, vec![diagnostic])
}

fn body<T: for<'de> Deserialize<'de>>(body: Result<Bytes, BytesRejection>) -> Option<T> {
    let body = body.ok()?;
    if body.len() > MAX_BODY_BYTES || !super::pause::json_object(&body) {
        return None;
    }
    // The parser's error may quote a value: it is dropped.
    serde_json::from_slice(&body).ok()
}

/// The server as asked, checked: its token cleaned, its references well formed, its address an
/// http(s) one without credential.
struct Checked {
    url: String,
    headers: BTreeMap<String, String>,
    token: Option<(String, String)>,
}

fn check(server: &Server) -> Result<Checked, Box<Response>> {
    let invalid =
        |message: &str| Box::new(refused(StatusCode::BAD_REQUEST, "mcp_invalid", message));
    let url = server.url.trim();
    let valid = reqwest::Url::parse(url).is_ok_and(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.username().is_empty()
            && url.password().is_none()
    });
    if !valid || url.contains("{env:") {
        return Err(invalid("url must be an http(s) URL without credentials"));
    }
    let header = |name: &str| reqwest::header::HeaderName::from_bytes(name.as_bytes()).is_ok();
    if server
        .headers
        .iter()
        .any(|(name, value)| !header(name) || crate::mcp_sheet::named_secret(value).is_none())
    {
        return Err(invalid(
            "a header value is one reference to a stored secret",
        ));
    }
    let token = match (&server.token_header, &server.token) {
        (None, None) => None,
        (Some(name), Some(value)) if header(name) => {
            let Some(value) = crate::mcp_sheet::clean_token(value) else {
                return Err(invalid("the token is one line of printable characters"));
            };
            Some((name.clone(), value.to_owned()))
        }
        (Some(_), None) => return Err(invalid("this server needs a token")),
        _ => return Err(invalid("a token needs the header it goes in")),
    };
    Ok(Checked {
        url: url.to_owned(),
        headers: server.headers.clone(),
        token,
    })
}

fn problem_of(failure: ProbeFailure) -> &'static str {
    match failure {
        ProbeFailure::Unauthorized => "token_refused",
        ProbeFailure::OAuth => "oauth",
        ProbeFailure::Unreachable => "unreachable",
        ProbeFailure::Certificate => "certificate",
        ProbeFailure::Redirected => "redirected",
        ProbeFailure::NotMcp => "not_mcp",
    }
}

enum Unconnected {
    /// The server or the way there.
    Server(&'static str),
    /// Refused before anything was sent.
    Here(Box<Response>),
}

/// The server's tools, reached with its references resolved and its token as typed.
async fn connect(config_dir: &Path, server: &Checked) -> Result<Vec<ProbedTool>, Unconnected> {
    let mut headers = Vec::new();
    for (name, value) in &server.headers {
        let secret = crate::mcp_sheet::named_secret(value).unwrap_or_default();
        let stored = match crate::secrets::get(config_dir, secret) {
            Ok(Some(stored)) => stored,
            Ok(None) => {
                return Err(Unconnected::Here(Box::new(refused(
                    StatusCode::CONFLICT,
                    "secret_missing",
                    secret,
                ))));
            }
            Err(_) => return Err(Unconnected::Here(Box::new(locked()))),
        };
        headers.push((
            name.clone(),
            value.replace(&format!("{{secret:{secret}}}"), &stored),
        ));
    }
    if let Some((name, token)) = &server.token {
        let written = crate::mcp_sheet::reference(name, "t").replace("{secret:t}", token);
        headers.push((name.clone(), written));
    }
    let mut tools = probe(&server.url, &headers, PROBE_TIMEOUT)
        .await
        .map_err(|failure| Unconnected::Server(problem_of(failure)))?;
    // A name is shown, written in a definition and told to a model: never one holding the token.
    if let Some((_, token)) = &server.token {
        tools.retain(|tool| !tool.name.contains(token.as_str()));
        for tool in &mut tools {
            if tool.description.contains(token.as_str()) {
                tool.description.clear();
            }
        }
    }
    Ok(tools)
}

fn locked() -> Response {
    refused(
        StatusCode::CONFLICT,
        "vault_locked",
        "the secrets vault is locked",
    )
}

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

/// The personas granted something of server `id`: what a save over that id withdraws.
fn holders(core: &HostCore, id: &str) -> Vec<(Persona, Vec<String>, bool)> {
    let roster = core.live.current();
    roster
        .personas()
        .filter_map(|persona| {
            let definition = roster.definition(persona)?;
            let whole = definition.mcp_servers.iter().any(|server| server == id);
            let tools: Vec<String> = definition
                .mcp
                .iter()
                .filter(|grant| grant.server == id)
                .map(|grant| grant.tool.clone())
                .collect();
            (whole || !tools.is_empty()).then(|| (persona.clone(), tools, whole))
        })
        .collect()
}

/// `POST /api/v1/admin/mcp-test`: `200` with `{ok: true, tools, holders}` or `{ok: false, problem}`;
/// nothing is written.
pub(super) async fn test(
    State(state): State<HostState>,
    request: Result<Bytes, BytesRejection>,
) -> Response {
    let Some(dir) = state.config_dir.as_deref() else {
        return problem::internal();
    };
    let Some(server) = body::<Server>(request) else {
        return problem::malformed();
    };
    let checked = match check(&server) {
        Ok(checked) => checked,
        Err(response) => return *response,
    };
    match connect(dir, &checked).await {
        Ok(tools) => {
            let holders: Vec<Value> = state
                .conversations
                .iter()
                .flat_map(|conversations| holders(&conversations.host, &server.id))
                .map(|(persona, tools, whole)| {
                    json!({"persona": persona.id(), "tools": tools, "whole": whole})
                })
                .collect();
            let tools: Vec<Value> = tools.into_iter().map(told).collect();
            Json(json!({"ok": true, "tools": tools, "holders": holders})).into_response()
        }
        Err(Unconnected::Server(problem)) => {
            Json(json!({"ok": false, "problem": problem})).into_response()
        }
        Err(Unconnected::Here(response)) => *response,
    }
}

/// What the declarations become with `server` as `id`.
fn declare(
    before: Option<&str>,
    id: &str,
    server: &Checked,
    secret: Option<&str>,
) -> Result<String, String> {
    let mut entries: Map<String, Value> = match before {
        Some(text) => serde_json::from_str(text).map_err(|_| "unreadable".to_owned())?,
        None => Map::new(),
    };
    let mut headers: Map<String, Value> = server
        .headers
        .iter()
        .map(|(name, value)| (name.clone(), json!(value)))
        .collect();
    if let (Some((header, _)), Some(secret)) = (&server.token, secret) {
        headers.insert(
            header.clone(),
            json!(crate::mcp_sheet::reference(header, secret)),
        );
    }
    let entry = if headers.is_empty() {
        json!({"type": "http", "url": server.url})
    } else {
        json!({"withnav": {"type": "http", "url": server.url, "headers": headers}})
    };
    entries.insert(id.to_owned(), entry);
    serde_json::to_string_pretty(&entries).map_err(|error| error.to_string())
}

/// `POST /api/v1/admin/mcp-install`: `201` with `{id, secret, not_in_service?}`.
pub(super) async fn install(
    State(state): State<HostState>,
    request: Result<Bytes, BytesRejection>,
) -> Response {
    // A browser that hangs up must not stop a save between two of its writes.
    tokio::spawn(save(state, request))
        .await
        .unwrap_or_else(|_| problem::internal())
}

/// A sheet's save under way: what it wrote, to take back together.
struct Save<'a> {
    dir: &'a Path,
    editor: &'a PersonaEditor,
    journal: Journal,
    personas: Vec<Persona>,
}

impl Save<'_> {
    /// Saves `persona`'s definition with `change`, recorded first.
    async fn grant(
        &mut self,
        persona: &Persona,
        change: impl FnOnce(&mut DefinitionEdit),
    ) -> Result<(), Box<Response>> {
        let refuse = |error: crate::persona_editor::EditError| {
            Box::new(refused(
                StatusCode::CONFLICT,
                "persona_refused",
                error.to_string(),
            ))
        };
        let mut edit = self.editor.view(persona).await.map_err(refuse)?.as_edit();
        change(&mut edit);
        let (file, before, after) = self.editor.preview(persona, &edit).await.map_err(refuse)?;
        self.journal.changes.push(Change {
            file,
            before: Some(before),
            after,
        });
        self.personas.push(persona.clone());
        if let Err(error) = self.journal.record(self.dir) {
            tracing::error!(%error, "recording an MCP save failed");
            return Err(Box::new(problem::internal()));
        }
        self.editor.save(persona, edit).await.map_err(refuse)?;
        Ok(())
    }

    async fn take_back(&self, response: Response) -> Response {
        if let Err(error) = undo(self.dir) {
            tracing::error!(%error, "taking back an MCP save failed");
        }
        for persona in &self.personas {
            self.editor.reread(persona).await;
        }
        response
    }
}

async fn save(state: HostState, request: Result<Bytes, BytesRejection>) -> Response {
    let (Some(dir), Some(conversations)) = (state.config_dir.as_deref(), &state.conversations)
    else {
        return problem::internal();
    };
    let Some(request) = body::<Install>(request) else {
        return problem::malformed();
    };
    let Install {
        server,
        revision,
        persona,
        tools,
        replace,
    } = request;
    let id = server.id.clone();
    let checked = match check(&server) {
        Ok(checked) => checked,
        Err(response) => return *response,
    };
    // Outside every lock: a silent server holds back no other save.
    let offered = match connect(dir, &checked).await {
        Ok(offered) => offered,
        Err(Unconnected::Server(problem)) => {
            return refused(StatusCode::UNPROCESSABLE_ENTITY, problem, "");
        }
        Err(Unconnected::Here(response)) => return *response,
    };
    if tools
        .iter()
        .any(|tool| !offered.iter().any(|offered| &offered.name == tool))
    {
        return refused(
            StatusCode::BAD_REQUEST,
            "mcp_invalid",
            "the server does not offer a ticked tool",
        );
    }

    let _guard = state.settings_lock.lock().await;
    if let Err(error) = undo(dir) {
        tracing::error!(%error, "taking back an interrupted MCP save failed");
        return problem::internal();
    }
    let core = conversations.host.clone();
    let editor = PersonaEditor::new(core.clone());
    let Some(found) = core.live.current().persona(&persona).cloned() else {
        return refused(StatusCode::BAD_REQUEST, "mcp_invalid", "no such persona");
    };
    if let Err(error) = editor.view(&found).await {
        return refused(StatusCode::CONFLICT, "persona_refused", error.to_string());
    }
    let file = dir.join(crate::persona_mcp::FILE);
    let before = match std::fs::read_to_string(&file) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => {
            return refused(StatusCode::CONFLICT, "mcp_unreadable", "persona-mcp.json");
        }
    };
    if revision != crate::settings::revision_of(before.as_deref().map(str::as_bytes), None) {
        return refused(
            StatusCode::CONFLICT,
            "mcp_changed",
            "MCP configuration changed; prepare the sheet again",
        );
    }
    if std::fs::symlink_metadata(&file).is_ok_and(|found| found.file_type().is_symlink()) {
        return refused(StatusCode::CONFLICT, "mcp_linked", "persona-mcp.json");
    }
    let exists = before
        .as_deref()
        .and_then(|text| serde_json::from_str::<Map<String, Value>>(text).ok())
        .is_some_and(|entries| entries.contains_key(&id));
    if exists && !replace {
        return refused(
            StatusCode::CONFLICT,
            "mcp_exists",
            "This server id is already declared",
        );
    }
    let secret = match &checked.token {
        None => None,
        Some(_) => match crate::mcp_sheet::free_secret_name(dir, &id, |name| {
            super::admin::secret_users(&state, dir, name)
        }) {
            Ok(name) => Some(name),
            Err(_) => return locked(),
        },
    };
    let after = match declare(before.as_deref(), &id, &checked, secret.as_deref()) {
        Ok(after) => after,
        Err(_) => return refused(StatusCode::CONFLICT, "mcp_unreadable", "persona-mcp.json"),
    };
    if crate::persona_mcp::well_formed(dir, &after).is_err() {
        return refused(
            StatusCode::BAD_REQUEST,
            "mcp_invalid",
            "invalid server id or header",
        );
    }
    let mut save = Save {
        dir,
        editor: &editor,
        journal: Journal {
            secret: None,
            changes: Vec::new(),
        },
        personas: Vec::new(),
    };
    // What was granted of a former server of this id goes first, so no persona ever holds a
    // tool of the new one that the owner did not tick.
    for (holder, ..) in holders(&core, &id) {
        if let Err(response) = save
            .grant(&holder, |edit| {
                edit.mcp.retain(|server| server.server != id)
            })
            .await
        {
            return save.take_back(*response).await;
        }
    }
    save.journal.changes.push(Change {
        file: file.clone(),
        before: before.clone(),
        after: after.clone(),
    });
    let recorded = match (&secret, &checked.token) {
        (Some(name), Some((_, value))) => save.journal.store_secret(dir, name, value),
        _ => save.journal.record(dir).map(|()| true),
    };
    match recorded {
        Ok(true) => {}
        Ok(false) => {
            let changed = refused(StatusCode::CONFLICT, "mcp_changed", "the secrets changed");
            return save.take_back(changed).await;
        }
        Err(error) => {
            tracing::warn!(%error, "storing an MCP token failed");
            return save.take_back(locked()).await;
        }
    }
    let written = crate::persona_editor::replace_unchanged(
        &file,
        before.as_deref().map(str::as_bytes),
        after.as_bytes(),
    );
    match written {
        Ok(true) => {}
        Ok(false) => {
            let changed = refused(
                StatusCode::CONFLICT,
                "mcp_changed",
                "MCP configuration changed; prepare the sheet again",
            );
            return save.take_back(changed).await;
        }
        Err(error) => {
            tracing::error!(%error, "writing persona-mcp.json failed");
            return save.take_back(problem::internal()).await;
        }
    }
    if !tools.is_empty() {
        let grant = |edit: &mut DefinitionEdit| {
            edit.mcp.retain(|server| server.server != id);
            edit.mcp.push(ServerEdit {
                server: id.clone(),
                whole: Some(false),
                tools: tools.clone(),
            });
        };
        if let Err(response) = save.grant(&found, grant).await {
            return save.take_back(*response).await;
        }
    }
    if let Err(error) = save.journal.finish(dir) {
        tracing::error!(%error, "closing an MCP save failed");
        let rolled_back = refused(
            StatusCode::INTERNAL_SERVER_ERROR,
            "mcp_rolled_back",
            "the save could not be completed and was taken back",
        );
        return save.take_back(rolled_back).await;
    }
    // A replaced server, or a grant written before it was declared, may be another persona's too.
    let saved = core.edits.lock().await;
    let not_in_service = core.put_all_in_service(saved).await;
    (
        StatusCode::CREATED,
        Json(json!({"id": id, "secret": secret, "not_in_service": not_in_service})),
    )
        .into_response()
}
