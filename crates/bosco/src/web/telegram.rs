//! `/api/v1/admin/telegram`: the owner sets the Telegram channel up from Administration. Every
//! route is an Owner route. No answer, log line or error carries the bot token.

use std::path::PathBuf;
use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::extract::{FromRequestParts, State};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use bosco_core::api::admin::{
    AdminTelegramChannelWrite, AdminTelegramDetectRequest, AdminTelegramState,
    AdminTelegramTokenRequest,
};
use bosco_core::api::web::Diagnostic;

use super::HostState;
use super::admin::{Confirm, secrets_in_service, unconfirmed_change};
use super::problem::{self, Refusal};
use super::request::{Object, QueryOf, object};
use crate::telegram::{SetupError, TelegramRuntime};

/// The places and a topic table fit well under this.
const MAX_BODY_BYTES: usize = 16 * 1024;

/// The runtime and the configuration directory the routes need.
pub(super) struct Setup {
    runtime: Arc<TelegramRuntime>,
    config_dir: PathBuf,
}

impl FromRequestParts<HostState> for Setup {
    type Rejection = Refusal;

    async fn from_request_parts(_: &mut Parts, state: &HostState) -> Result<Self, Refusal> {
        match (state.telegram.clone(), state.config_dir.clone()) {
            (Some(runtime), Some(config_dir)) => Ok(Self {
                runtime,
                config_dir,
            }),
            _ => {
                let status = StatusCode::SERVICE_UNAVAILABLE;
                Err(problem::problem(status, "telegram_unavailable", vec![]).into())
            }
        }
    }
}

impl Setup {
    /// The setup as it stands now.
    fn read(&self, state: &HostState) -> Result<AdminTelegramState, SetupError> {
        self.runtime.state(&self.config_dir, &personas(state))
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
        Err(SetupError::Stale(current)) => problem::settings_changed(format!(
            "the Telegram setup is at revision {current}; read it again before writing"
        )),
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

pub(super) async fn get(State(state): State<HostState>, setup: Setup) -> Response {
    answer(setup.read(&state))
}

/// The channel's places at the revision read.
pub(super) async fn put(
    State(state): State<HostState>,
    setup: Setup,
    Object(request): Object<AdminTelegramChannelWrite, MAX_BODY_BYTES>,
) -> Response {
    // Two saves must not both read one revision.
    let _guard = state.settings_lock.lock().await;
    let personas = personas(&state);
    match setup.runtime.write(&setup.config_dir, &request, &personas) {
        Ok(_) => {
            // The channel as saved is put in service, then read back.
            setup.runtime.apply().await;
            answer(setup.read(&state))
        }
        Err(error) => answer::<()>(Err(error)),
    }
}

/// The owner confirms a change of the token where something else names it too.
fn confirmed(state: &HostState, setup: &Setup, confirm: bool) -> Result<(), Refusal> {
    let secret = crate::telegram::TOKEN_SECRET;
    let refused = unconfirmed_change(state, &setup.config_dir, secret, confirm, Some("telegram"));
    match refused {
        Some(refused) => Err(refused.into()),
        None => Ok(()),
    }
}

/// Stores the bot token once.
pub(super) async fn put_token(
    State(state): State<HostState>,
    setup: Setup,
    QueryOf(Confirm { confirm }): QueryOf<Confirm>,
    Object(request): Object<AdminTelegramTokenRequest, MAX_BODY_BYTES>,
) -> Result<Response, Refusal> {
    confirmed(&state, &setup, confirm)?;
    Ok(
        match setup.runtime.store_token(&setup.config_dir, &request.token) {
            Ok(()) => token_in_service(&state, &setup).await,
            Err(error) => answer::<()>(Err(error)),
        },
    )
}

/// Forgets the stored token.
pub(super) async fn delete_token(
    State(state): State<HostState>,
    setup: Setup,
    QueryOf(Confirm { confirm }): QueryOf<Confirm>,
) -> Result<Response, Refusal> {
    confirmed(&state, &setup, confirm)?;
    Ok(match setup.runtime.remove_token(&setup.config_dir) {
        Ok(()) => token_in_service(&state, &setup).await,
        Err(error) => answer::<()>(Err(error)),
    })
}

/// The token may be named elsewhere too: everything naming it is connected again, and the
/// state read back says which servers could not be.
async fn token_in_service(state: &HostState, setup: &Setup) -> Response {
    let mut told = secrets_in_service(state).await;
    match setup.read(state) {
        Ok(read) => {
            let Ok(serde_json::Value::Object(mut answer)) = serde_json::to_value(read) else {
                return problem::internal();
            };
            if let Some(refused) = told.remove("not_in_service") {
                answer.insert("not_in_service".to_owned(), refused);
            }
            Json(answer).into_response()
        }
        Err(error) => answer::<()>(Err(error)),
    }
}

/// `getMe`, no message sent.
pub(super) async fn test(setup: Setup) -> impl IntoResponse {
    Json(setup.runtime.test(&setup.config_dir).await)
}

/// Who wrote to the bot, while the channel is stopped. The body is empty or names the code the
/// page asked the owner to send.
pub(super) async fn detect(
    setup: Setup,
    request: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let request: AdminTelegramDetectRequest = match request {
        Ok(bytes) if bytes.is_empty() => AdminTelegramDetectRequest { code: None },
        request => object(request, MAX_BODY_BYTES)?,
    };
    let code = request.code.as_deref();
    Ok(answer(setup.runtime.detect(&setup.config_dir, code).await))
}
