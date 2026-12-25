//! Owner-only declarations of outside agents ([`crate::acp_agents`]) and their try. Saving starts
//! nothing. A try starts the agent with exactly what the page shows, only on the owner's press,
//! one at a time, and stops it: a request given up stops the process with it.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use assistant_api::web::Diagnostic;
use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection};
use axum::extract::{Path as RoutePath, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use withnav_harness::mcp::redact;

use super::{HostState, problem};
use crate::acp::probe;
use crate::acp_agents::{
    Agents, BYPASS, Declared, FILE, FailedTry, Tried, Unready, check_start, check_words,
    failed_tries, over_ssh, record_try, runnable, valid_id,
};
use crate::settings::revision_of;

/// One declaration; anything larger is not this body.
const MAX_BODY_BYTES: usize = 64 * 1024;
/// Characters of a failed try's reason shown to the owner.
const DETAIL_CHARS: usize = 600;
/// Successful tries remembered until their declaration is saved.
const REMEMBERED: usize = 8;

/// The tries of this run of the host: one under way at most, and what the last ones announced, by
/// what they started. A save takes it from here, never from what the page says.
#[derive(Default)]
pub(super) struct Tries {
    busy: tokio::sync::Mutex<()>,
    found: Mutex<Vec<(String, Tried)>>,
}

impl Tries {
    fn keep(&self, started: String, tried: Option<Tried>) {
        let mut found = self.found.lock().unwrap_or_else(|e| e.into_inner());
        found.retain(|(of, _)| *of != started);
        found.extend(tried.map(|tried| (started, tried)));
        let over = found.len().saturating_sub(REMEMBERED);
        found.drain(..over);
    }

    fn of(&self, started: &str) -> Option<Tried> {
        let found = self.found.lock().unwrap_or_else(|e| e.into_inner());
        found
            .iter()
            .find(|(of, _)| of == started)
            .map(|(_, tried)| tried.clone())
    }
}

/// What starts the process: a change to any of it voids a former try.
fn started(command: &[String], folder: &str, env: &BTreeMap<String, String>) -> String {
    json!([command, folder, env]).to_string()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    command: Vec<String>,
    folder: String,
    #[serde(default)]
    env: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Asked {
    id: String,
    name: String,
    command: Vec<String>,
    folder: String,
    #[serde(default)]
    env: BTreeMap<String, String>,
    mode: Option<String>,
    enabled: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Save {
    revision: String,
    agent: Asked,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Toggle {
    revision: String,
    enabled: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Remove {
    revision: String,
}

type Body = Result<Bytes, BytesRejection>;
type Target = Result<RoutePath<String>, PathRejection>;

fn body<T: for<'de> Deserialize<'de>>(body: Body) -> Option<T> {
    let body = body.ok()?;
    if body.len() > MAX_BODY_BYTES || !super::pause::json_object(&body) {
        return None;
    }
    // The parser's error may quote a value: it is dropped.
    serde_json::from_slice(&body).ok()
}

fn issue(status: StatusCode, code: &'static str, message: impl Into<String>) -> Response {
    let diagnostic = Diagnostic {
        code: code.into(),
        path: String::new(),
        step_id: None,
        message: message.into(),
    };
    problem::problem(status, code, vec![diagnostic])
}

/// `400 acp_invalid`, the reason's code as the message.
fn invalid(why: &'static str) -> Response {
    issue(StatusCode::BAD_REQUEST, "acp_invalid", why)
}

fn read(dir: &Path) -> Result<(Option<String>, Agents), Box<Response>> {
    Agents::read(dir).map_err(|why| Box::new(issue(StatusCode::CONFLICT, "acp_unreadable", why)))
}

/// The declarations, each with its `failed` try when the latest of what it starts did.
fn view(dir: &Path, text: Option<&str>, agents: &Agents) -> Value {
    let tries = failed_tries(dir);
    let listed: Vec<Value> = agents
        .agents
        .iter()
        .map(|agent| {
            let start = started(&agent.command, &agent.folder, &agent.env);
            let mut shown = json!(agent);
            if let Some((_, failed)) = tries.iter().find(|(of, _)| *of == start) {
                shown["failed"] = json!(failed);
            }
            shown
        })
        .collect();
    json!({"revision": revision_of(text.map(str::as_bytes), None), "agents": listed})
}

pub(super) async fn get(State(state): State<HostState>) -> Response {
    let Some(dir) = state.config_dir.as_deref() else {
        return problem::internal();
    };
    match read(dir) {
        Ok((text, agents)) => Json(view(dir, text.as_deref(), &agents)).into_response(),
        Err(response) => *response,
    }
}

/// Reads the file, applies `change` and replaces it, only if it is still what `revision` names.
async fn write(
    state: &HostState,
    revision: &str,
    status: StatusCode,
    change: impl FnOnce(&mut Agents) -> Result<(), Box<Response>>,
) -> Response {
    let Some(dir) = state.config_dir.as_deref() else {
        return problem::internal();
    };
    let _guard = state.settings_lock.lock().await;
    let (before, mut agents) = match read(dir) {
        Ok(found) => found,
        Err(response) => return *response,
    };
    let changed = || {
        issue(
            StatusCode::CONFLICT,
            "acp_changed",
            "the agents changed; reload before saving",
        )
    };
    if revision != revision_of(before.as_deref().map(str::as_bytes), None) {
        return changed();
    }
    let file = dir.join(FILE);
    // The atomic write renames a new file over this name, which would disconnect a link.
    if std::fs::symlink_metadata(&file).is_ok_and(|found| found.file_type().is_symlink()) {
        return issue(StatusCode::CONFLICT, "acp_linked", FILE);
    }
    if let Err(response) = change(&mut agents) {
        return *response;
    }
    let Ok(text) = serde_json::to_string_pretty(&agents) else {
        return problem::internal();
    };
    // What the next read would refuse is never written.
    if Agents::parse(&text).is_err() {
        return invalid("too_many");
    }
    match crate::persona_editor::replace_unchanged(
        &file,
        before.as_deref().map(str::as_bytes),
        text.as_bytes(),
    ) {
        Ok(true) => (status, Json(view(dir, Some(&text), &agents))).into_response(),
        Ok(false) => changed(),
        Err(error) => {
            tracing::error!(%error, "writing acp-agents.json failed");
            problem::internal()
        }
    }
}

/// The declaration `asked` becomes, with what its own start announced when tried, or what the
/// `former` one did if it starts the same thing.
fn declare(
    tries: &Tries,
    asked: Asked,
    former: Option<&Declared>,
) -> Result<Declared, &'static str> {
    if !valid_id(&asked.id) {
        return Err("id");
    }
    let name = asked.name.trim().to_owned();
    let mode = asked.mode.unwrap_or_else(|| BYPASS.to_owned());
    check_start(&asked.command, &asked.folder, &asked.env)?;
    check_words(&name, &mode)?;
    if !over_ssh(&asked.command) && !Path::new(&asked.folder).is_dir() {
        return Err("folder_missing");
    }
    let now = started(&asked.command, &asked.folder, &asked.env);
    let tried = tries.of(&now).or_else(|| {
        former
            .filter(|old| started(&old.command, &old.folder, &old.env) == now)
            .and_then(|old| old.tried.clone())
    });
    if ![BYPASS, "own"].contains(&mode.as_str())
        && tried.as_ref().is_some_and(|t| !t.modes.contains(&mode))
    {
        return Err("mode");
    }
    Ok(Declared {
        id: asked.id,
        name,
        command: asked.command,
        folder: asked.folder,
        env: asked.env,
        mode,
        enabled: asked
            .enabled
            .unwrap_or_else(|| former.is_none_or(|old| old.enabled)),
        tried,
    })
}

pub(super) async fn create(State(state): State<HostState>, request: Body) -> Response {
    let Some(Save { revision, agent }) = body(request) else {
        return problem::malformed();
    };
    let tries = Arc::clone(&state.acp);
    write(&state, &revision, StatusCode::CREATED, |agents| {
        if agents.agents.iter().any(|old| old.id == agent.id) {
            let why = "This agent id is already declared";
            return Err(Box::new(issue(StatusCode::CONFLICT, "acp_exists", why)));
        }
        let declared = declare(&tries, agent, None).map_err(|why| Box::new(invalid(why)))?;
        agents.agents.push(declared);
        Ok(())
    })
    .await
}

/// The declared agent a route names.
fn found<'a>(agents: &'a mut Agents, id: &str) -> Result<&'a mut Declared, Box<Response>> {
    agents
        .agents
        .iter_mut()
        .find(|agent| agent.id == id)
        .ok_or_else(|| Box::new(problem::not_found()))
}

pub(super) async fn replace(
    State(state): State<HostState>,
    target: Target,
    request: Body,
) -> Response {
    let Ok(RoutePath(id)) = target else {
        return problem::not_found();
    };
    let Some(Save { revision, agent }) = body(request) else {
        return problem::malformed();
    };
    if agent.id != id {
        return problem::malformed();
    }
    let tries = Arc::clone(&state.acp);
    write(&state, &revision, StatusCode::OK, |agents| {
        let old = found(agents, &id)?;
        *old = declare(&tries, agent, Some(old)).map_err(|why| Box::new(invalid(why)))?;
        Ok(())
    })
    .await
}

pub(super) async fn toggle(
    State(state): State<HostState>,
    target: Target,
    request: Body,
) -> Response {
    let Ok(RoutePath(id)) = target else {
        return problem::not_found();
    };
    let Some(Toggle { revision, enabled }) = body(request) else {
        return problem::malformed();
    };
    write(&state, &revision, StatusCode::OK, |agents| {
        found(agents, &id)?.enabled = enabled;
        Ok(())
    })
    .await
}

pub(super) async fn remove(
    State(state): State<HostState>,
    target: Target,
    request: Body,
) -> Response {
    let Ok(RoutePath(id)) = target else {
        return problem::not_found();
    };
    let Some(Remove { revision }) = body(request) else {
        return problem::malformed();
    };
    write(&state, &revision, StatusCode::OK, |agents| {
        found(agents, &id)?;
        agents.agents.retain(|agent| agent.id != id);
        Ok(())
    })
    .await
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// A try that ran to a failure, recorded for the declarations that start the same thing.
fn failed(dir: &Path, start: &str, problem: &str, detail: &str) -> Response {
    let detail: String = detail.chars().take(DETAIL_CHARS).collect();
    let failure = FailedTry {
        at: now_ms(),
        problem: problem.to_owned(),
        detail: detail.clone(),
    };
    record_try(dir, start, Some(failure));
    Json(json!({"ok": false, "problem": problem, "detail": detail})).into_response()
}

/// `POST /api/v1/admin/acp-agents-test`: `200` with `{ok: true, path, tried}` or
/// `{ok: false, problem, detail}`; nothing is written.
pub(super) async fn test(State(state): State<HostState>, request: Body) -> Response {
    let Some(dir) = state.config_dir.as_deref() else {
        return problem::internal();
    };
    let Some(Start {
        command,
        folder,
        env,
    }) = body(request)
    else {
        return problem::malformed();
    };
    if let Err(why) = check_start(&command, &folder, &env) {
        return invalid(why);
    }
    let Ok(_one) = state.acp.busy.try_lock() else {
        return issue(StatusCode::CONFLICT, "acp_busy", "another try is under way");
    };
    let now = started(&command, &folder, &env);
    state.acp.keep(now.clone(), None);

    let agent = match runnable(dir, command, folder, &env) {
        Ok(agent) => agent,
        Err(Unready::SecretMissing(secret)) => {
            return issue(StatusCode::CONFLICT, "secret_missing", secret);
        }
        Err(Unready::VaultLocked) => {
            let why = "the secrets vault is locked";
            return issue(StatusCode::CONFLICT, "vault_locked", why);
        }
        Err(Unready::EnvMissing(variable)) => {
            return failed(dir, &now, "env_missing", &variable);
        }
        Err(Unready::FolderMissing(folder)) => {
            return failed(dir, &now, "folder_missing", &folder);
        }
        Err(Unready::NotFound(program)) => return failed(dir, &now, "not_found", &program),
    };
    let program = agent.argv[0].clone();
    let secrets: Vec<String> = agent
        .env
        .values()
        .filter(|v| !v.is_empty())
        .cloned()
        .collect();
    // Dropped with this request: the agent's process group is then killed.
    let probed = match probe(&agent, CancellationToken::new()).await {
        Ok(probed) => probed,
        Err(why) if why.starts_with("the agent took too long") => {
            return failed(dir, &now, "no_answer", &why);
        }
        Err(why) => return failed(dir, &now, "not_acp", &why),
    };
    let tried = Tried {
        agent: probed.agent_name,
        version: probed.agent_version,
        // The client redacts the name and version, not the mode ids; all are shown and written.
        modes: probed.modes.iter().map(|id| redact(id, &secrets)).collect(),
        bypass: probed.bypass,
        sign_in_needed: probed.sign_in_needed,
        at: now_ms(),
    };
    record_try(dir, &now, None);
    state.acp.keep(now, Some(tried.clone()));
    Json(json!({"ok": true, "path": program, "tried": tried})).into_response()
}
