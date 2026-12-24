//! `/api/v1/admin/telegram`: the owner sets the Telegram channel up from Administration. Every
//! route is an Owner route. No answer, log line or error carries the bot token.

use assistant_api::admin::{
    AdminTelegramChannelWrite, AdminTelegramDetectRequest, AdminTelegramTokenRequest,
};
use assistant_api::web::Diagnostic;
use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

use super::{HostState, problem};
use crate::telegram::{SetupError, TelegramRuntime};

/// The places and a topic table fit well under this.
const MAX_BODY_BYTES: usize = 16 * 1024;

/// The runtime and the configuration directory the routes need.
fn setup(state: &HostState) -> Result<(&TelegramRuntime, &std::path::Path), Box<Response>> {
    match (state.telegram.as_deref(), state.config_dir.as_deref()) {
        (Some(runtime), Some(config_dir)) => Ok((runtime, config_dir)),
        _ => Err(Box::new(problem::problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "telegram_unavailable",
            vec![],
        ))),
    }
}

/// The personas a forum topic can name: those this host runs.
fn personas(state: &HostState) -> Vec<String> {
    let mut personas: Vec<String> = state
        .conversations
        .iter()
        .flat_map(|conversations| conversations.host.services())
        .map(|(persona, _)| persona.id().to_owned())
        .collect();
    personas.sort();
    personas
}

fn answer<T: serde::Serialize>(result: Result<T, SetupError>) -> Response {
    let refused = |status, code: &str, path: &str, message: String| {
        problem::problem(
            status,
            code,
            vec![Diagnostic {
                code: code.to_owned(),
                path: path.to_owned(),
                step_id: None,
                message,
            }],
        )
    };
    match result {
        Ok(body) => Json(body).into_response(),
        Err(SetupError::Invalid { path, message }) => {
            refused(StatusCode::BAD_REQUEST, "invalid", path, message)
        }
        Err(SetupError::Stale(current)) => refused(
            StatusCode::CONFLICT,
            "settings_changed",
            "",
            format!("the Telegram setup is at revision {current}; read it again before writing"),
        ),
        Err(SetupError::FileInvalid(message)) => {
            refused(StatusCode::CONFLICT, "telegram_file_invalid", "", message)
        }
        Err(SetupError::TokenOverridden) => refused(
            StatusCode::CONFLICT,
            "token_overridden",
            "/token",
            "the service gives the bot token; a token typed here would not be used".to_owned(),
        ),
        Err(SetupError::VaultLocked(vault)) => refused(
            StatusCode::CONFLICT,
            "vault_locked",
            "",
            format!("the secrets vault is locked ({})", vault.as_str()),
        ),
        Err(SetupError::ChannelRunning) => refused(
            StatusCode::CONFLICT,
            "channel_running",
            "",
            "the channel is reading the bot's messages; turn it off to detect".to_owned(),
        ),
        Err(SetupError::NoStoredToken) => problem::not_found(),
        Err(SetupError::Internal(error)) => {
            tracing::error!(%error, "setting the Telegram channel up failed");
            problem::internal()
        }
    }
}

fn body<T: serde::de::DeserializeOwned>(
    body: Result<Bytes, BytesRejection>,
) -> Result<T, Box<Response>> {
    let malformed = || Box::new(problem::malformed());
    let body = body.map_err(|_| malformed())?;
    if body.len() > MAX_BODY_BYTES || !super::pause::json_object(&body) {
        return Err(malformed());
    }
    serde_json::from_slice(&body).map_err(|_| malformed())
}

/// `GET /api/v1/admin/telegram`.
pub(super) async fn get(State(state): State<HostState>) -> Response {
    match setup(&state) {
        Ok((runtime, config_dir)) => answer(runtime.state(config_dir, &personas(&state))),
        Err(refused) => *refused,
    }
}

/// `PUT /api/v1/admin/telegram`: the channel's places at the revision read.
pub(super) async fn put(
    State(state): State<HostState>,
    request: Result<Bytes, BytesRejection>,
) -> Response {
    let (runtime, config_dir) = match setup(&state) {
        Ok(setup) => setup,
        Err(refused) => return *refused,
    };
    let request: AdminTelegramChannelWrite = match body(request) {
        Ok(request) => request,
        Err(refused) => return *refused,
    };
    // The settings save writes the same file.
    let _guard = state.settings_lock.lock().await;
    match runtime.write(config_dir, &request, &personas(&state)) {
        Ok(_) => in_service(runtime, config_dir, &state).await,
        Err(error) => answer::<()>(Err(error)),
    }
}

/// The channel as saved is put in service, then read back.
async fn in_service(
    runtime: &TelegramRuntime,
    config_dir: &std::path::Path,
    state: &HostState,
) -> Response {
    runtime.apply().await;
    answer(runtime.state(config_dir, &personas(state)))
}

/// `PUT /api/v1/admin/telegram/token`: store the bot token once.
pub(super) async fn put_token(
    State(state): State<HostState>,
    request: Result<Bytes, BytesRejection>,
) -> Response {
    let (runtime, config_dir) = match setup(&state) {
        Ok(setup) => setup,
        Err(refused) => return *refused,
    };
    let request: AdminTelegramTokenRequest = match body(request) {
        Ok(request) => request,
        Err(refused) => return *refused,
    };
    match runtime.store_token(config_dir, &request.token) {
        Ok(()) => in_service(runtime, config_dir, &state).await,
        Err(error) => answer::<()>(Err(error)),
    }
}

/// `DELETE /api/v1/admin/telegram/token`: forget the stored token.
pub(super) async fn delete_token(State(state): State<HostState>) -> Response {
    match setup(&state) {
        Ok((runtime, config_dir)) => match runtime.remove_token(config_dir) {
            Ok(()) => in_service(runtime, config_dir, &state).await,
            Err(error) => answer::<()>(Err(error)),
        },
        Err(refused) => *refused,
    }
}

/// `POST /api/v1/admin/telegram/test`: `getMe`, no message sent.
pub(super) async fn test(State(state): State<HostState>) -> Response {
    match setup(&state) {
        Ok((runtime, config_dir)) => Json(runtime.test(config_dir).await).into_response(),
        Err(refused) => *refused,
    }
}

/// `POST /api/v1/admin/telegram/detect`: who wrote to the bot, while the channel is stopped.
/// The body is empty or names the code the page asked the owner to send.
pub(super) async fn detect(
    State(state): State<HostState>,
    request: Result<Bytes, BytesRejection>,
) -> Response {
    let (runtime, config_dir) = match setup(&state) {
        Ok(setup) => setup,
        Err(refused) => return *refused,
    };
    let request: AdminTelegramDetectRequest = match request {
        Ok(bytes) if bytes.is_empty() => AdminTelegramDetectRequest { code: None },
        request => match body(request) {
            Ok(request) => request,
            Err(refused) => return *refused,
        },
    };
    answer(runtime.detect(config_dir, request.code.as_deref()).await)
}
