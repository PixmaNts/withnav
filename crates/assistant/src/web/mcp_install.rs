//! The two Owner routes behind the sheet `mcp_draft` prepares. `mcp-test` connects to the server
//! and lists its tools, saving nothing. `mcp-install` stores the token, declares the server and
//! grants the ticked tools to one persona, all of it or nothing ([`crate::mcp_journal`]). The
//! token comes in these two bodies only: no answer, log line or file repeats it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

use assistant_api::web::WorkflowRightKind;
use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use withnav_harness::mcp::probe::{ProbeFailure, ProbedTool, probe};

use super::problem::issue as refused;
use super::{
    HostState,
    problem::{self, Refusal},
};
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

/// A save taken back at its very end. The rights already withdrawn from `workflows` stay so: only
/// the owner's approval of a version gives them, so they are named.
fn incomplete(workflows: &[String]) -> Response {
    if workflows.is_empty() {
        let why = "the save could not be completed and was taken back";
        return refused(StatusCode::INTERNAL_SERVER_ERROR, "mcp_rolled_back", why);
    }
    refused(
        StatusCode::INTERNAL_SERVER_ERROR,
        "mcp_rights_withdrawn",
        workflows.join(", "),
    )
}

pub(super) fn body<T: for<'de> Deserialize<'de>>(body: Result<Bytes, BytesRejection>) -> Option<T> {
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

fn check(server: &Server) -> Result<Checked, Refusal> {
    let invalid = |message: &str| refused(StatusCode::BAD_REQUEST, "mcp_invalid", message).into();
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
    Here(Refusal),
}

/// The server's tools, reached with its references resolved and its token as typed.
async fn connect(config_dir: &Path, server: &Checked) -> Result<Vec<ProbedTool>, Unconnected> {
    let mut headers = Vec::new();
    for (name, value) in &server.headers {
        let secret = crate::mcp_sheet::named_secret(value).unwrap_or_default();
        let stored = match crate::secrets::get(config_dir, secret) {
            Ok(Some(stored)) => stored,
            Ok(None) => {
                return Err(Unconnected::Here(
                    refused(StatusCode::CONFLICT, "secret_missing", secret).into(),
                ));
            }
            Err(_) => return Err(Unconnected::Here(locked().into())),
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

/// The tool rights approved workflows still hold on server `id`, as `(workflow, target)`.
async fn workflow_rights(state: &HostState, id: &str) -> Option<Vec<(String, String)>> {
    let prefix = format!("{id}/");
    super::handlers::engine_read(state.engine.clone(), |engine| engine.workflow_rights())
        .await
        .ok()
        .map(|rights| {
            rights
                .into_iter()
                .filter(|right| {
                    right.kind == WorkflowRightKind::Tool
                        && right.withdrawn_at.is_none()
                        && right.target.starts_with(&prefix)
                })
                .map(|right| (right.workflow, right.target))
                .collect()
        })
}

/// `POST /api/v1/admin/mcp-test`: `200` with `{ok: true, tools, holders, workflows}` or `{ok: false, problem}`;
/// nothing is written.
pub(super) async fn test(
    State(state): State<HostState>,
    request: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let Some(dir) = state.config_dir.as_deref() else {
        return Err(problem::internal().into());
    };
    let Some(server) = body::<Server>(request) else {
        return Err(problem::malformed().into());
    };
    let checked = check(&server)?;
    Ok(match connect(dir, &checked).await {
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
            let Some(rights) = workflow_rights(&state, &server.id).await else {
                return Err(problem::internal().into());
            };
            let workflows: BTreeSet<String> = rights.into_iter().map(|(id, _)| id).collect();
            Json(json!({"ok": true, "tools": tools, "holders": holders, "workflows": workflows}))
                .into_response()
        }
        Err(Unconnected::Server(problem)) => {
            Json(json!({"ok": false, "problem": problem})).into_response()
        }
        Err(Unconnected::Here(refusal)) => refusal.into_response(),
    })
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
) -> Result<Response, Refusal> {
    // A browser that hangs up must not stop a save between two of its writes.
    tokio::spawn(save(state, request))
        .await
        .unwrap_or_else(|_| Err(problem::internal().into()))
}

/// A sheet's save under way, holding the editor's lock: what it wrote, to take back together.
struct Save<'a> {
    dir: &'a Path,
    editor: &'a PersonaEditor,
    held: tokio::sync::MutexGuard<'a, ()>,
    journal: Journal,
    personas: Vec<Persona>,
}

impl Save<'_> {
    /// Writes `persona`'s definition with `change`, recorded first.
    fn grant(
        &mut self,
        persona: &Persona,
        offers: &BTreeMap<String, Vec<String>>,
        change: impl FnOnce(&mut DefinitionEdit),
    ) -> Result<(), Refusal> {
        let refuse = |error: crate::persona_editor::EditError| {
            refused(StatusCode::CONFLICT, "persona_refused", error.to_string()).into()
        };
        let staged = self
            .editor
            .stage_held(&self.held, persona, offers, change)
            .map_err(refuse)?;
        self.journal.changes.push(Change {
            file: staged.file.clone(),
            before: Some(staged.before.clone()),
            after: staged.after.clone(),
        });
        self.personas.push(persona.clone());
        if let Err(error) = self.journal.record(self.dir) {
            tracing::error!(%error, "recording an MCP save failed");
            return Err(problem::internal().into());
        }
        self.editor.write_held(&self.held, staged).map_err(refuse)
    }

    fn take_back(&self, response: Response) -> Response {
        if let Err(error) = undo(self.dir) {
            tracing::error!(%error, "taking back an MCP save failed");
        }
        for persona in &self.personas {
            self.editor.reread_held(&self.held, persona);
        }
        response
    }
}

async fn save(
    state: HostState,
    request: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let (Some(dir), Some(conversations)) = (state.config_dir.as_deref(), &state.conversations)
    else {
        return Err(problem::internal().into());
    };
    let Some(request) = body::<Install>(request) else {
        return Err(problem::malformed().into());
    };
    let Install {
        server,
        revision,
        persona,
        tools,
        replace,
    } = request;
    let id = server.id.clone();
    let checked = check(&server)?;
    // Outside every lock: a silent server holds back no other save.
    let offered = match connect(dir, &checked).await {
        Ok(offered) => offered,
        Err(Unconnected::Server(problem)) => {
            return Err(refused(StatusCode::UNPROCESSABLE_ENTITY, problem, "").into());
        }
        Err(Unconnected::Here(refusal)) => return Err(refusal),
    };
    if tools
        .iter()
        .any(|tool| !offered.iter().any(|offered| &offered.name == tool))
    {
        return Err(refused(
            StatusCode::BAD_REQUEST,
            "mcp_invalid",
            "the server does not offer a ticked tool",
        )
        .into());
    }

    let _guard = state.settings_lock.lock().await;
    if let Err(error) = undo(dir) {
        tracing::error!(%error, "taking back an interrupted MCP save failed");
        return Err(problem::internal().into());
    }
    let core = conversations.host.clone();
    let editor = PersonaEditor::new(core.clone());
    let Some(found) = core.live.current().persona(&persona).cloned() else {
        return Err(refused(StatusCode::BAD_REQUEST, "mcp_invalid", "no such persona").into());
    };
    if let Err(error) = editor.view(&found).await {
        return Err(refused(StatusCode::CONFLICT, "persona_refused", error.to_string()).into());
    }
    let file = dir.join(crate::persona_mcp::FILE);
    let before = match std::fs::read_to_string(&file) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => {
            return Err(refused(StatusCode::CONFLICT, "mcp_unreadable", "persona-mcp.json").into());
        }
    };
    if revision != crate::settings::revision_of(before.as_deref().map(str::as_bytes), None) {
        return Err(refused(
            StatusCode::CONFLICT,
            "mcp_changed",
            "MCP configuration changed; prepare the sheet again",
        )
        .into());
    }
    if std::fs::symlink_metadata(&file).is_ok_and(|found| found.file_type().is_symlink()) {
        return Err(refused(StatusCode::CONFLICT, "mcp_linked", "persona-mcp.json").into());
    }
    let exists = before
        .as_deref()
        .and_then(|text| serde_json::from_str::<Map<String, Value>>(text).ok())
        .is_some_and(|entries| entries.contains_key(&id));
    if exists && !replace {
        return Err(refused(
            StatusCode::CONFLICT,
            "mcp_exists",
            "This server id is already declared",
        )
        .into());
    }
    let secret = match &checked.token {
        None => None,
        Some(_) => match crate::mcp_sheet::free_secret_name(dir, &id, |name| {
            super::admin::secret_users(&state, dir, name)
        }) {
            Ok(name) => Some(name),
            Err(_) => return Err(locked().into()),
        },
    };
    let after = match declare(before.as_deref(), &id, &checked, secret.as_deref()) {
        Ok(after) => after,
        Err(_) => {
            return Err(refused(StatusCode::CONFLICT, "mcp_unreadable", "persona-mcp.json").into());
        }
    };
    if crate::persona_mcp::well_formed(dir, &after).is_err() {
        return Err(refused(
            StatusCode::BAD_REQUEST,
            "mcp_invalid",
            "invalid server id or header",
        )
        .into());
    }
    let names = offered.iter().map(|tool| tool.name.clone()).collect();
    let offers = BTreeMap::from([(id.clone(), names)]);
    // Held until everything is written: no grant of this server is given or read in between.
    let mut save = Save {
        dir,
        editor: &editor,
        held: core.edits.lock().await,
        journal: Journal {
            secret: None,
            changes: Vec::new(),
        },
        personas: Vec::new(),
    };
    // What was granted of a former server of this id goes first, so no persona ever holds a
    // tool of the new one that the owner did not tick.
    let held = holders(&core, &id);
    #[cfg(test)]
    if let Some(barrier) = core.replacing.get() {
        barrier.wait().await;
        barrier.wait().await;
    }
    for (holder, ..) in held {
        let withdraw = |edit: &mut DefinitionEdit| edit.mcp.retain(|server| server.server != id);
        if let Err(response) = save.grant(&holder, &offers, withdraw) {
            return Err(save.take_back(response.into_response()).into());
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
            return Err(save.take_back(changed).into());
        }
        Err(error) => {
            tracing::warn!(%error, "storing an MCP token failed");
            return Err(save.take_back(locked()).into());
        }
    }
    let written = crate::private_file::replace_unchanged(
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
            return Err(save.take_back(changed).into());
        }
        Err(error) => {
            tracing::error!(%error, "writing persona-mcp.json failed");
            return Err(save.take_back(problem::internal()).into());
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
        if let Err(response) = save.grant(&found, &offers, grant) {
            return Err(save.take_back(response.into_response()).into());
        }
    }
    // A workflow approved for the former server's tools must not call the new one's: its right
    // is withdrawn until the owner approves a new version. Last, as it cannot be given back.
    let Some(rights) = workflow_rights(&state, &id).await else {
        return Err(save.take_back(problem::internal()).into());
    };
    let mut withdrawn = Vec::new();
    for (workflow, target) in rights {
        let done = state
            .engine
            .withdraw_workflow_right(&workflow, WorkflowRightKind::Tool, &target)
            .await;
        match done {
            Ok(false) => {}
            Ok(true) if withdrawn.last() == Some(&workflow) => {}
            Ok(true) => withdrawn.push(workflow),
            Err(error) => {
                tracing::error!(%error, "withdrawing a workflow right failed");
                return Err(save.take_back(incomplete(&withdrawn)).into());
            }
        }
    }
    if let Err(error) = save.journal.finish(dir) {
        tracing::error!(%error, "closing an MCP save failed");
        return Err(save.take_back(incomplete(&withdrawn)).into());
    }
    // A replaced server, or a grant written before it was declared, may be another persona's too.
    let not_in_service = core.put_all_in_service(save.held).await;
    Ok((
        StatusCode::CREATED,
        Json(json!({"id": id, "secret": secret, "not_in_service": not_in_service})),
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::grants::Presence;
    use crate::persona_host::PersonaHost;
    use crate::web::{Conversations, HostConfig};

    async fn server() -> MockServer {
        let server = MockServer::start().await;
        Mock::given(wiremock::matchers::method("POST"))
            .respond_with(|request: &wiremock::Request| {
                let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
                let Some(id) = body.get("id").cloned() else {
                    return ResponseTemplate::new(202);
                };
                let result = match body["method"].as_str() {
                    Some("initialize") => json!({
                        "protocolVersion": body["params"]["protocolVersion"],
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": "fixture", "version": "1"}
                    }),
                    _ => json!({"tools": [{"name": "look", "inputSchema": {"type": "object"}}]}),
                };
                ResponseTemplate::new(200)
                    .set_body_json(json!({"jsonrpc": "2.0", "id": id, "result": result}))
            })
            .mount(&server)
            .await;
        server
    }

    // Given a server being replaced, between reading who holds it and writing it
    // When another tab saves a persona
    // Then that save waits for the replacement to be over
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_grant_attempted_during_a_replacement_waits_for_it() {
        let root = tempfile::tempdir().unwrap();
        let dirs = crate::AssistantDirs::under(&root.path().join("assistant")).unwrap();
        dirs.create().unwrap();
        let engine = assistant_engine::Engine::open(dirs.engine_db()).unwrap();
        let host = PersonaHost::start(&dirs, None, &engine, Presence::Owner).unwrap();
        let config = HostConfig {
            listen: "127.0.0.1:8711".parse().unwrap(),
            public_origin: None,
        };
        let token = "0123456789abcdef0123456789abcdef".to_owned();
        let state = HostState::new(engine, dirs.browser_db(), token, &config)
            .unwrap()
            .with_assistant_dirs(&dirs)
            .with_conversations(Conversations::from_host(&host));
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        host.core().replacing.set(barrier.clone()).unwrap();
        let server = server().await;
        let body = json!({"id": "camofox", "url": format!("{}/mcp", server.uri()),
            "revision": crate::settings::revision_of(None, None), "persona": "coordinator",
            "tools": ["look"]});
        let replacement = tokio::spawn(save(state, Ok(Bytes::from(body.to_string()))));
        barrier.wait().await;

        let editor = host.editor();
        let other = tokio::spawn(async move {
            let persona = Persona::Shopper;
            let edit = editor.view(&persona).await.unwrap().as_edit();
            editor.save(&persona, edit).await.map(drop)
        });
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(!other.is_finished(), "a save ran inside the replacement");

        barrier.wait().await;
        assert_eq!(
            replacement.await.unwrap().into_response().status(),
            StatusCode::CREATED
        );
        other.await.unwrap().unwrap();
        host.close().await;
    }
}
