//! Owner-only declarations of outside agents ([`crate::acp_agents`]) and their try. Saving starts
//! nothing. A try starts the agent with exactly what the page shows, only on the owner's press,
//! one at a time, and stops it: a request given up stops the process with it.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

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

use super::problem::issue;
use super::request::object;
use super::request::params;
use super::{
    HostState,
    problem::{self, Refusal},
};
use crate::acp::probe;
use crate::acp_agents::{
    Agents, Asked, FILE, FailedTry, NotSaved, Tried, Unready, check_start, failed_tries,
    record_try, runnable, started,
};
use crate::settings::revision_of;

/// One declaration is a few references and a command; anything larger is not this body.
const MAX_BODY_BYTES: usize = 64 * 1024;
/// Characters of a failed try's reason shown to the owner.
const DETAIL_CHARS: usize = 600;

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

/// `400 acp_invalid`, the reason's code as the message.
fn invalid(why: &'static str) -> Response {
    issue(StatusCode::BAD_REQUEST, "acp_invalid", why)
}

fn read(dir: &Path) -> Result<(Option<String>, Agents), Refusal> {
    Agents::read(dir).map_err(|why| issue(StatusCode::CONFLICT, "acp_unreadable", why).into())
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

pub(super) async fn get(State(state): State<HostState>) -> Result<Response, Refusal> {
    let Some(dir) = state.config_dir.as_deref() else {
        return Err(problem::internal().into());
    };
    let (text, agents) = read(dir)?;
    Ok(Json(view(dir, text.as_deref(), &agents)).into_response())
}

/// Saves `change` of the declarations read at `revision` and answers with them.
async fn write(
    state: &HostState,
    revision: &str,
    status: StatusCode,
    change: impl FnOnce(&mut Agents) -> Result<(), NotSaved>,
) -> Result<Response, Refusal> {
    let Some(admin) = state.administration() else {
        return Err(problem::internal().into());
    };
    let (text, agents) = admin
        .agents(Some(revision), change)
        .await
        .map_err(refused)?;
    Ok((status, Json(view(&admin.config_dir, Some(&text), &agents))).into_response())
}

fn refused(why: NotSaved) -> Refusal {
    let conflict =
        |code, message: &str| issue(StatusCode::CONFLICT, code, message.to_owned()).into();
    match why {
        NotSaved::Invalid(why) => invalid(why).into(),
        NotSaved::Changed => conflict("acp_changed", "the agents changed; reload before saving"),
        NotSaved::Exists => conflict("acp_exists", "This agent id is already declared"),
        NotSaved::Linked => conflict("acp_linked", FILE),
        NotSaved::Unreadable(why) => conflict("acp_unreadable", &why),
        NotSaved::Missing => problem::not_found().into(),
        NotSaved::Failed(error) => {
            tracing::error!(%error, "writing acp-agents.json failed");
            problem::internal().into()
        }
    }
}

pub(super) async fn create(
    State(state): State<HostState>,
    request: Body,
) -> Result<Response, Refusal> {
    let Save { revision, agent } = object::<Save>(request, MAX_BODY_BYTES)?;
    let tries = Arc::clone(&state.acp);
    write(&state, &revision, StatusCode::CREATED, |agents| {
        agents.put(&tries, agent, false)
    })
    .await
}

pub(super) async fn replace(
    State(state): State<HostState>,
    target: Target,
    request: Body,
) -> Result<Response, Refusal> {
    let id = params(target)?;
    let Save { revision, agent } = object::<Save>(request, MAX_BODY_BYTES)?;
    if agent.id != id {
        return Err(problem::malformed().into());
    }
    let tries = Arc::clone(&state.acp);
    write(&state, &revision, StatusCode::OK, |agents| {
        agents.found(&id)?;
        agents.put(&tries, agent, true)
    })
    .await
}

pub(super) async fn toggle(
    State(state): State<HostState>,
    target: Target,
    request: Body,
) -> Result<Response, Refusal> {
    let id = params(target)?;
    let Toggle { revision, enabled } = object::<Toggle>(request, MAX_BODY_BYTES)?;
    write(&state, &revision, StatusCode::OK, |agents| {
        agents.found(&id)?.enabled = enabled;
        Ok(())
    })
    .await
}

pub(super) async fn remove(
    State(state): State<HostState>,
    target: Target,
    request: Body,
) -> Result<Response, Refusal> {
    let id = params(target)?;
    let Remove { revision } = object::<Remove>(request, MAX_BODY_BYTES)?;
    let dir = state.config_dir.clone();
    write(&state, &revision, StatusCode::OK, |agents| {
        let old = agents.found(&id)?;
        let gone = started(&old.command, &old.folder, &old.env);
        agents.agents.retain(|agent| agent.id != id);
        let shared = agents
            .agents
            .iter()
            .any(|a| started(&a.command, &a.folder, &a.env) == gone);
        // Only a record: forgotten even if the save then fails.
        if let Some(dir) = dir.as_deref().filter(|_| !shared) {
            record_try(dir, &gone, None);
        }
        Ok(())
    })
    .await
}

/// Records a failed try for the declarations that start the same thing; its bounded reason.
fn record_failure(dir: &Path, start: &str, problem: &str, detail: &str) -> String {
    let detail: String = detail.chars().take(DETAIL_CHARS).collect();
    let failure = FailedTry {
        at: crate::health::now_ms(),
        problem: problem.to_owned(),
        detail: detail.clone(),
    };
    record_try(dir, start, Some(failure));
    detail
}

/// A try that ran to a failure.
fn failed(dir: &Path, start: &str, problem: &str, detail: &str) -> Response {
    let detail = record_failure(dir, start, problem, detail);
    Json(json!({"ok": false, "problem": problem, "detail": detail})).into_response()
}

/// `POST /api/v1/admin/acp-agents-test`: `200` with `{ok: true, path, tried}` or
/// `{ok: false, problem, detail}`. The declaration is not written; a failure is kept for its question.
pub(super) async fn test(
    State(state): State<HostState>,
    request: Body,
) -> Result<Response, Refusal> {
    let Some(dir) = state.config_dir.as_deref() else {
        return Err(problem::internal().into());
    };
    let Start {
        command,
        folder,
        env,
    } = object::<Start>(request, MAX_BODY_BYTES)?;
    if let Err(why) = check_start(&command, &folder, &env) {
        return Err(invalid(why).into());
    }
    let Ok(_one) = state.acp.busy.try_lock() else {
        return Err(issue(StatusCode::CONFLICT, "acp_busy", "another try is under way").into());
    };
    let now = started(&command, &folder, &env);
    state.acp.keep(now.clone(), None);

    let mut agent = match runnable(dir, command, folder, &env) {
        Ok(agent) => agent,
        Err(Unready::SecretMissing(secret)) => {
            record_failure(dir, &now, "secret_missing", &secret);
            return Err(issue(StatusCode::CONFLICT, "secret_missing", secret).into());
        }
        Err(Unready::VaultLocked) => {
            record_failure(dir, &now, "vault_locked", "");
            let why = "the secrets vault is locked";
            return Err(issue(StatusCode::CONFLICT, "vault_locked", why).into());
        }
        Err(Unready::EnvMissing(variable)) => {
            return Ok(failed(dir, &now, "env_missing", &variable));
        }
        Err(Unready::FolderMissing(folder)) => {
            return Ok(failed(dir, &now, "folder_missing", &folder));
        }
        Err(Unready::NotFound(program)) => return Ok(failed(dir, &now, "not_found", &program)),
    };
    let program = agent.argv[0].clone();
    if let Some(startup) = state.acp.startup {
        agent.startup = startup;
    }
    // Dropped with this request: the agent's process group is then killed.
    let probed = match probe(&agent, CancellationToken::new()).await {
        Ok(probed) => probed,
        Err(why) if why.starts_with(crate::acp::TOO_SLOW) => {
            return Ok(failed(dir, &now, "no_answer", &why));
        }
        Err(why) => return Ok(failed(dir, &now, "not_acp", &why)),
    };
    let tried = Tried {
        agent: probed.agent_name,
        version: probed.agent_version,
        // The client redacts the name and version, not the mode ids; all are shown and written.
        modes: probed
            .modes
            .iter()
            .map(|id| redact(id, &agent.redact))
            .collect(),
        bypass: probed.bypass,
        sign_in_needed: probed.sign_in_needed,
        at: crate::health::now_ms(),
    };
    record_try(dir, &now, None);
    state.acp.keep(now, Some(tried.clone()));
    Ok(Json(json!({"ok": true, "path": program, "tried": tried})).into_response())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::acp_agents::Tries;
    use crate::web::HostConfig;
    use std::time::Duration;

    // Given a program that never answers
    // When its try runs out of the time it is given
    // Then the answer says so, and the failure is recorded
    #[tokio::test]
    async fn a_silent_agent_is_given_up_on() {
        let dir = tempfile::tempdir().unwrap();
        let engine = assistant_engine::Engine::open(dir.path().join("engine.db")).unwrap();
        let config = HostConfig {
            listen: "127.0.0.1:8711".parse().unwrap(),
            public_origin: None,
        };
        let token = "0123456789abcdef0123456789abcdef".to_owned();
        let mut state = HostState::new(engine, dir.path().join("browser.db"), token, &config)
            .unwrap()
            .with_config_dir(dir.path().to_owned());
        let mut tries = Tries::default();
        tries.startup = Some(Duration::from_millis(200));
        state.acp = Arc::new(tries);
        let asked = json!({"command": ["sleep", "60"], "folder": dir.path()});
        let response = test(State(state), Ok(Bytes::from(asked.to_string()))).await;
        let body = axum::body::to_bytes(response.into_response().into_body(), 4096)
            .await
            .unwrap();
        let answer: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(answer["problem"], "no_answer", "{answer}");
        assert_eq!(failed_tries(dir.path())[0].1.problem, "no_answer");
    }
}
