//! `/api/v1/admin/restart`, the owner's alone: what a restart would interrupt, and asking for it.

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{HostState, problem};
use crate::restart::{Restarter, Unavailable};

const MAX_BODY_BYTES: usize = 256;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum When {
    Now,
    Idle,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ask {
    when: When,
}

/// Why the next start would fail with the settings as saved: better said than a Bosco that
/// stays stopped.
fn next_start(state: &HostState) -> Result<(), String> {
    let Some(dirs) = &state.dirs else {
        return Ok(());
    };
    let said = |error: &dyn std::fmt::Display| error.to_string();
    let dirs = (**dirs).clone().configured().map_err(|e| said(&e))?;
    let (saved, _) = crate::settings::read_public_access(&dirs.config_dir)?;
    saved.with(&state.access.flags)?;
    crate::vault::status(&dirs.config_dir).map_err(|e| said(&e))?;
    crate::telegram::configured_quiet_hours(&dirs.config_dir)?;
    crate::settings::read_conversations(&dirs.config_dir).map_err(|e| said(&e))?;
    let roster = crate::personas::Roster::load(&dirs.personas_dir).map_err(|e| said(&e))?;
    roster
        .roots_below(&dirs, &crate::dirs::withnav_dirs(), None)
        .map_err(|e| said(&e))?;
    for persona in roster.personas() {
        if let Some(definition) = roster.definition(persona) {
            crate::persona_mcp::scope(&dirs.config_dir, &definition.mcp, &definition.mcp_servers)
                .map_err(|e| said(&e))?;
        }
    }
    Ok(())
}

async fn body(state: &HostState) -> Value {
    let restarter = state.restarter.as_deref();
    let turns = match &state.conversations {
        Some(conversations) => crate::restart::turns(&conversations.host).await,
        None => Vec::new(),
    };
    let available = restarter.map_or(Err(Unavailable::Unsupported), Restarter::available);
    let mut body = json!({
        "instance": restarter.map(|r| r.instance.as_str()),
        "available": available.is_ok(),
        "waiting": restarter.is_some_and(Restarter::waiting),
        "turns": turns,
    });
    if let Err(why) = available {
        body["why"] = json!(why);
    } else if let Err(detail) = next_start(state) {
        body["available"] = json!(false);
        body["why"] = json!("next_start");
        body["detail"] = json!(detail);
    }
    body
}

pub(super) async fn get(State(state): State<HostState>) -> Response {
    Json(body(&state).await).into_response()
}

/// `POST`: `{"when": "now"}` restarts, `{"when": "idle"}` once no persona is working. A Bosco
/// that cannot restart answers as `GET` does, and goes on.
pub(super) async fn post(
    State(state): State<HostState>,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let ask = match bytes {
        Ok(bytes) if bytes.len() <= MAX_BODY_BYTES && super::pause::json_object(&bytes) => {
            serde_json::from_slice::<Ask>(&bytes).ok()
        }
        _ => None,
    };
    let Some(ask) = ask else {
        return problem::malformed();
    };
    let answer = body(&state).await;
    let Some(restarter) = state.restarter.clone() else {
        return Json(answer).into_response();
    };
    if answer["available"] != true {
        return Json(answer).into_response();
    }
    match (ask.when, &state.conversations) {
        (When::Idle, Some(conversations)) => {
            restarter.when_idle(std::sync::Arc::clone(&conversations.host));
        }
        _ => restarter.now(),
    }
    (StatusCode::ACCEPTED, Json(answer)).into_response()
}

/// `DELETE`: no longer restart at the end of the turns under way.
pub(super) async fn delete(State(state): State<HostState>) -> Response {
    if let Some(restarter) = &state.restarter {
        restarter.cancel();
    }
    Json(body(&state).await).into_response()
}
