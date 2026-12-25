//! Administration routes: the provider catalogue, the role assignments, their credentials, and the
//! read-only probes an operator uses before committing a change.
//!
//! Every write is class Owner (cookie, CSRF header and origin), takes the whole document and the
//! revision the caller read, and answers the state as it is now. A revision mismatch is `409
//! settings_changed` with that same state, never a merge, so a stale screen cannot resurrect a
//! provider the owner removed in the meantime.
//!
//! `GET /api/v1/admin` is Read: it shows base URLs, model ids and which credential a connection
//! resolves to, never a credential. The coordinator already names models in workflows it proposes,
//! and the bearer token already reads every run's path, so hiding this adds no protection while
//! making a missing key impossible to diagnose.

use assistant_api::admin::{
    AdminAssignmentsRequest, AdminCatalogueRequest, AdminDecisionTest, AdminKeyRequest,
    AdminKeyStored, AdminSecretRequest, AdminSecrets, AdminState, DecisionTestReason,
};
use assistant_api::web::Diagnostic;
use assistant_engine::{AdminKeyOutcome, AdminWrite};
use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::QueryRejection;
use axum::extract::rejection::{BytesRejection, PathRejection};
use axum::extract::{Path, Query, State};
use serde::Deserialize;

/// The one query the usage read accepts.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct UsageQuery {
    alias: String,
}
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

use super::handlers::{engine_read, json};
use super::pause::json_object;
use super::{HostState, problem};

/// A whole catalogue document fits well under this; anything larger is not that document.
const MAX_DOCUMENT_BYTES: usize = 512 * 1024;
/// A key is far shorter than this; a longer body is not one.
const MAX_KEY_BYTES: usize = 8 * 1024;
/// One secret value, even fully escaped in JSON, fits well under this.
const MAX_SECRET_BODY_BYTES: usize = 32 * 1024;

/// `GET /api/v1/admin`: the whole administration state.
pub(super) async fn state(State(state): State<HostState>) -> Response {
    json(engine_read(state.engine, |engine| engine.admin_state()).await)
}

/// `POST /api/v1/admin/catalogue`: replace the catalogue document.
pub(super) async fn write_catalogue(
    State(state): State<HostState>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let Ok(body) = body else {
        return problem::malformed();
    };
    if body.len() > MAX_DOCUMENT_BYTES || !json_object(&body) {
        return problem::malformed();
    }
    let Ok(request) = serde_json::from_slice::<AdminCatalogueRequest>(&body) else {
        return problem::malformed();
    };
    applied(
        state
            .engine
            .write_catalogue(
                request.revision,
                request.catalogue,
                assistant_engine::CatalogueConsent {
                    redirect: request.confirm_redirect,
                    replace_unimported: request.confirm_import,
                },
            )
            .await,
    )
}

/// `POST /api/v1/admin/assignments`: replace the assignments document.
pub(super) async fn write_assignments(
    State(state): State<HostState>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let Ok(body) = body else {
        return problem::malformed();
    };
    if body.len() > MAX_DOCUMENT_BYTES || !json_object(&body) {
        return problem::malformed();
    }
    let Ok(request) = serde_json::from_slice::<AdminAssignmentsRequest>(&body) else {
        return problem::malformed();
    };
    applied(
        state
            .engine
            .write_assignments(request.revision, request.assignments)
            .await,
    )
}

/// `POST /api/v1/admin/providers/{id}/key`: store one connection's key once.
pub(super) async fn store_key(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    let Ok(body) = body else {
        return problem::malformed();
    };
    if body.len() > MAX_KEY_BYTES || !json_object(&body) {
        return problem::malformed();
    }
    let Ok(request) = serde_json::from_slice::<AdminKeyRequest>(&body) else {
        return problem::malformed();
    };
    match state.engine.store_admin_key(&id, &request.api_key) {
        Ok(AdminKeyOutcome::Stored {
            credential,
            replaced,
        }) => Json(AdminKeyStored {
            provider: id,
            credential,
            replaced,
        })
        .into_response(),
        Ok(AdminKeyOutcome::Missing) => problem::not_found(),
        Ok(AdminKeyOutcome::Failed(message)) => problem::problem(
            StatusCode::BAD_REQUEST,
            "key_refused",
            vec![diagnostic("", message)],
        ),
        Ok(AdminKeyOutcome::Cleared | AdminKeyOutcome::Changed) => problem::malformed(),
        Ok(AdminKeyOutcome::Unavailable) => unavailable(),
        Err(error) => {
            tracing::error!(%error, "storing an administration key failed");
            problem::internal()
        }
    }
}

/// `POST /api/v1/admin/providers/{id}/key/clear`: forget one connection's stored key; with a body
/// `{"api_key"}`, only while that key is the one stored.
pub(super) async fn clear_key(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    let only = match body {
        Ok(body) if body.is_empty() => None,
        Ok(body) if body.len() <= MAX_KEY_BYTES && json_object(&body) => {
            match serde_json::from_slice::<AdminKeyRequest>(&body) {
                Ok(request) => Some(request.api_key),
                Err(_) => return problem::malformed(),
            }
        }
        _ => return problem::malformed(),
    };
    match state.engine.clear_admin_key(&id, only.as_deref()) {
        Ok(AdminKeyOutcome::Changed) => {
            problem::problem(StatusCode::CONFLICT, "key_changed", vec![])
        }
        Ok(AdminKeyOutcome::Cleared) => StatusCode::NO_CONTENT.into_response(),
        Ok(AdminKeyOutcome::Missing) => problem::not_found(),
        Ok(AdminKeyOutcome::Failed(message)) => problem::problem(
            StatusCode::BAD_REQUEST,
            "key_refused",
            vec![diagnostic("", message)],
        ),
        Ok(_) => problem::malformed(),
        Err(error) => {
            tracing::error!(%error, "clearing an administration key failed");
            problem::internal()
        }
    }
}

/// `GET /api/v1/admin/secrets`: the owner's named secrets (names and set times only, available
/// even while the vault is locked) and the vault's state.
pub(super) async fn list_secrets(State(state): State<HostState>) -> Response {
    let Some(config_dir) = state.config_dir.as_deref() else {
        return problem::internal();
    };
    let status = match crate::vault::status(config_dir) {
        Ok(status) => status,
        Err(error) => {
            tracing::error!(%error, "reading the secrets vault state failed");
            return problem::internal();
        }
    };
    match crate::secrets::list(config_dir) {
        Ok(items) => Json(AdminSecrets {
            items: items
                .into_iter()
                .filter(|item| crate::secrets::reserved(&item.name).is_none())
                .collect(),
            state: status.state.as_str().to_owned(),
        })
        .into_response(),
        Err(error) => {
            tracing::error!(%error, "listing the owner's named secrets failed");
            problem::internal()
        }
    }
}

/// `PUT /api/v1/admin/secrets/{name}`: store one named secret's value once.
pub(super) async fn put_secret(
    State(state): State<HostState>,
    name: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let Some(config_dir) = state.config_dir.as_deref() else {
        return problem::internal();
    };
    let Ok(Path(name)) = name else {
        return invalid_secret_field("name", "the secret name is not valid");
    };
    if !crate::secrets::valid_name(&name) {
        return invalid_secret_field("name", "the secret name must match [a-z0-9_]{1,40}");
    }
    if let Some(why) = crate::secrets::reserved(&name) {
        return invalid_secret_field("name", why);
    }
    let Ok(body) = body else {
        return problem::malformed();
    };
    if body.len() > MAX_SECRET_BODY_BYTES || !json_object(&body) {
        return problem::malformed();
    }
    let Ok(request) = serde_json::from_slice::<AdminSecretRequest>(&body) else {
        return problem::malformed();
    };
    if !crate::secrets::valid_value(&request.value) {
        return invalid_secret_field("value", "the secret value must be 1 to 4096 bytes");
    }
    match crate::secrets::set(config_dir, &name, &request.value) {
        Ok(()) => apply_secret(&state).await,
        Err(crate::secrets::SecretError::Locked(state)) => vault_locked(state),
        Err(crate::secrets::SecretError::InvalidName) => {
            invalid_secret_field("name", "the secret name must match [a-z0-9_]{1,40}")
        }
        Err(crate::secrets::SecretError::InvalidValue) => {
            invalid_secret_field("value", "the secret value must be 1 to 4096 bytes")
        }
        Err(error) => {
            tracing::error!(%error, "storing a named secret failed");
            problem::internal()
        }
    }
}

/// Connects the Telegram channel and the MCP servers again with the secrets now stored, and
/// says what could not be and goes on as before. Every route that changes a secret ends here.
pub(super) async fn secrets_in_service(
    state: &HostState,
) -> serde_json::Map<String, serde_json::Value> {
    // Together, the servers first: the change is counted before anything is waited for, so that
    // one still being prepared with the former secret is not installed meanwhile.
    let (refused, telegram_problem) = tokio::join!(
        async {
            let Some(conversations) = &state.conversations else {
                return Vec::new();
            };
            let saved = conversations.host.edits.lock().await;
            conversations.host.put_all_in_service(saved).await
        },
        async {
            let telegram = state.telegram.as_ref()?;
            telegram.apply().await;
            telegram.start_problem()
        }
    );
    let mut told = serde_json::Map::new();
    if let Some(why) = telegram_problem {
        told.insert("telegram_problem".to_owned(), why.into());
    }
    if !refused.is_empty() {
        told.insert("not_in_service".to_owned(), serde_json::json!(refused));
    }
    told
}

/// `204`, or `200` saying what [`secrets_in_service`] could not do.
async fn apply_secret(state: &HostState) -> Response {
    let told = secrets_in_service(state).await;
    if told.is_empty() {
        StatusCode::NO_CONTENT.into_response()
    } else {
        Json(told).into_response()
    }
}

/// What names the secret `name`, one diagnostic each: its code says what it is, its message
/// which. What cannot be read to know it is one too, code `unreadable`.
pub(super) fn secret_users(
    state: &HostState,
    config_dir: &std::path::Path,
    name: &str,
) -> Vec<Diagnostic> {
    let user = |code: &str, message: String| Diagnostic {
        code: code.to_owned(),
        path: String::new(),
        step_id: None,
        message,
    };
    let unreadable = |what: &str, why: &dyn std::fmt::Display| {
        tracing::warn!(%why, what, "what names a secret cannot be read");
        user("unreadable", what.to_owned())
    };
    let mut users = match crate::persona_mcp::naming_secret(config_dir, name) {
        Ok(servers) => servers.into_iter().map(|id| user("server", id)).collect(),
        Err(why) => vec![unreadable("persona-mcp.json", &why)],
    };
    match crate::acp_agents::naming_secret(config_dir, name) {
        Ok(agents) => users.extend(agents.into_iter().map(|agent| user("agent", agent))),
        Err(why) => users.push(unreadable(crate::acp_agents::FILE, &why)),
    }
    if name == crate::telegram::TOKEN_SECRET {
        match crate::telegram::configured_channel_enabled(config_dir) {
            Ok(true) => users.push(user("telegram", "Telegram".to_owned())),
            Ok(false) => {}
            Err(why) => users.push(unreadable("telegram.json", &why)),
        }
    }
    let known = match state.engine.known_extensions() {
        Ok(known) => known,
        Err(why) => {
            users.push(unreadable("la liste des extensions", &why));
            Vec::new()
        }
    };
    for known in known {
        let what = format!("l’extension « {} »", known.title);
        match state.engine.active_extension(&known.id) {
            Ok(None) => {}
            Ok(Some(active)) => match assistant_core::extension::read(&active.id, &active.files) {
                Ok(manifest) => {
                    if manifest.reach.headers.iter().any(|h| h.secret == name) {
                        users.push(user("extension", known.title));
                    }
                }
                Err(faults) => users.push(unreadable(&what, &faults.join("; "))),
            },
            Err(why) => users.push(unreadable(&what, &why)),
        }
    }
    users
}

/// Refuses to change the stored secret `name` while something names it, until confirmed:
/// `409 secret_in_use`. `own` is the use the asking screen is for, which needs no word.
pub(super) fn unconfirmed_change(
    state: &HostState,
    config_dir: &std::path::Path,
    name: &str,
    confirm: bool,
    own: Option<&str>,
) -> Option<Response> {
    let absent = crate::secrets::list(config_dir)
        .is_ok_and(|secrets| secrets.iter().all(|secret| secret.name != name));
    if confirm || absent {
        return None;
    }
    let mut users = secret_users(state, config_dir, name);
    users.retain(|user| Some(user.code.as_str()) != own);
    (!users.is_empty()).then(|| problem::problem(StatusCode::CONFLICT, "secret_in_use", users))
}

#[derive(Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Confirm {
    #[serde(default)]
    pub(super) confirm: bool,
}

/// `DELETE /api/v1/admin/secrets/{name}`: forget one named secret. One something names is kept,
/// `409 secret_in_use` saying what, until the owner confirms with `?confirm=true`.
pub(super) async fn delete_secret(
    State(state): State<HostState>,
    name: Result<Path<String>, PathRejection>,
    query: Result<Query<Confirm>, QueryRejection>,
) -> Response {
    let Some(config_dir) = state.config_dir.as_deref() else {
        return problem::internal();
    };
    let Ok(Path(name)) = name else {
        return invalid_secret_field("name", "the secret name is not valid");
    };
    if !crate::secrets::valid_name(&name) {
        return invalid_secret_field("name", "the secret name must match [a-z0-9_]{1,40}");
    }
    if let Some(why) = crate::secrets::reserved(&name) {
        return invalid_secret_field("name", why);
    }
    let Ok(Query(Confirm { confirm })) = query else {
        return problem::malformed();
    };
    if let Some(refused) = unconfirmed_change(&state, config_dir, &name, confirm, None) {
        return refused;
    }
    match crate::secrets::remove(config_dir, &name) {
        Ok(true) => apply_secret(&state).await,
        Ok(false) => problem::not_found(),
        Err(crate::secrets::SecretError::Locked(state)) => vault_locked(state),
        Err(crate::secrets::SecretError::InvalidName) => {
            invalid_secret_field("name", "the secret name must match [a-z0-9_]{1,40}")
        }
        Err(error) => {
            tracing::error!(%error, "removing a named secret failed");
            problem::internal()
        }
    }
}

/// The vault must be unlocked before a secret value can be stored or removed.
fn vault_locked(state: crate::vault::VaultState) -> Response {
    problem::problem(
        StatusCode::CONFLICT,
        "vault_locked",
        vec![diagnostic(
            "",
            format!("the secrets vault is locked ({})", state.as_str()),
        )],
    )
}

fn invalid_secret_field(field: &str, message: &str) -> Response {
    problem::problem(
        StatusCode::BAD_REQUEST,
        "invalid",
        vec![diagnostic(field, message)],
    )
}

/// `GET /api/v1/admin/presets`: the suggested provider setups, as metadata the screen copies from.
pub(super) async fn presets() -> Response {
    Json(withnav_harness::provider::config::PROVIDER_PRESETS).into_response()
}

/// `POST /api/v1/admin/models/{alias}/capability-suggestion`: what models.dev states about the
/// model behind `alias`. A proxy's aliases (`combo/…` on OmniRoute, a LiteLLM route name) name
/// whatever the owner configured behind them, so nothing is looked up for them: `422 proxy_alias`.
/// Nothing found, or an id several vendors list differently, is `404 no_match`.
pub(super) async fn capability_suggestion(
    State(state): State<HostState>,
    alias: Result<Path<String>, PathRejection>,
) -> Response {
    let Ok(Path(alias)) = alias else {
        return problem::not_found();
    };
    let admin = match state.engine.admin_state() {
        Ok(admin) => admin,
        Err(_) => return problem::internal(),
    };
    let Some(model) = admin.models.iter().find(|model| model.alias == alias) else {
        return problem::not_found();
    };
    if admin
        .providers
        .iter()
        .any(|provider| provider.id == model.provider && provider.proxy)
    {
        return problem::problem(
            StatusCode::UNPROCESSABLE_ENTITY,
            "proxy_alias",
            vec![diagnostic(
                "",
                "this alias goes through a proxy: its capabilities are not guessed",
            )],
        );
    }
    match crate::admin::suggest_capabilities(&model.model).await {
        Ok(Some(suggestion)) => Json(suggestion).into_response(),
        Ok(None) => problem::problem(StatusCode::NOT_FOUND, "no_match", vec![]),
        Err(message) => problem::problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "models_dev",
            vec![diagnostic("", message)],
        ),
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReplacementChoice {
    to: String,
    variant: Option<String>,
}

pub(super) async fn replace_preview(
    State(state): State<HostState>,
    alias: Result<Path<String>, PathRejection>,
    body: Result<Json<ReplacementChoice>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let (Ok(Path(alias)), Ok(Json(choice))) = (alias, body) else {
        return problem::malformed();
    };
    match state
        .engine
        .preview_model_replacement(&alias, &choice.to, choice.variant.as_deref())
    {
        Ok(usage) => Json(usage).into_response(),
        Err(assistant_engine::EngineError::Invalid(errors)) => {
            problem::problem(StatusCode::UNPROCESSABLE_ENTITY, "invalid", errors)
        }
        Err(error) => {
            tracing::error!(%error, "previewing a model replacement failed");
            problem::internal()
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReplacementRequest {
    to: String,
    variant: Option<String>,
    revision: u64,
}

pub(super) async fn replace(
    State(state): State<HostState>,
    alias: Result<Path<String>, PathRejection>,
    body: Result<Json<ReplacementRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let (Ok(Path(alias)), Ok(Json(request))) = (alias, body) else {
        return problem::malformed();
    };
    // A disconnected browser must not cancel the save after files have been installed.
    match tokio::spawn(async move {
        state
            .engine
            .replace_model(
                &alias,
                &request.to,
                request.variant.as_deref(),
                request.revision,
            )
            .await
    })
    .await
    {
        Ok(result) => replacement(result),
        Err(_) => problem::internal(),
    }
}

pub(super) async fn replace_undo(
    State(state): State<HostState>,
    token: Result<Path<String>, PathRejection>,
) -> Response {
    let Ok(Path(token)) = token else {
        return problem::not_found();
    };
    match tokio::spawn(async move { state.engine.undo_model_replacement(&token).await }).await {
        Ok(result) => replacement(result),
        Err(_) => problem::internal(),
    }
}

fn replacement(
    result: Result<assistant_engine::ReplacementWrite, assistant_engine::EngineError>,
) -> Response {
    use assistant_engine::{EngineError, ReplacementWrite};
    match result {
        Ok(ReplacementWrite::Done(body)) => Json(body).into_response(),
        Ok(ReplacementWrite::Admin(outcome)) => applied(Ok(outcome)),
        Ok(ReplacementWrite::Missing) => problem::not_found(),
        Ok(ReplacementWrite::Moved(errors)) => {
            problem::problem(StatusCode::CONFLICT, "replacement_changed", errors)
        }
        Err(EngineError::Invalid(errors)) => {
            problem::problem(StatusCode::UNPROCESSABLE_ENTITY, "invalid", errors)
        }
        Err(error) => applied(Err(error)),
    }
}

pub(super) async fn discover(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
) -> Response {
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    match state.engine.discover_models(&id).await {
        Ok(body) => Json(body).into_response(),
        Err(assistant_engine::EngineError::Invalid(errors)) => {
            let code = if errors.iter().any(|error| error.code == "unknown_provider") {
                "not_found"
            } else {
                "admin_host"
            };
            let status = if code == "not_found" {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::SERVICE_UNAVAILABLE
            };
            problem::problem(status, code, errors)
        }
        Err(error) => {
            tracing::error!(%error, "discovering a connection's models failed");
            problem::internal()
        }
    }
}

/// `POST /api/v1/admin/providers/{id}/test`: one connectivity probe, nothing stored.
pub(super) async fn test(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
) -> Response {
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    match state.engine.test_connection(&id).await {
        Ok(body) => Json(body).into_response(),
        Err(assistant_engine::EngineError::Invalid(errors)) => {
            problem::problem(StatusCode::NOT_FOUND, "not_found", errors)
        }
        Err(error) => {
            tracing::error!(%error, "testing a connection failed");
            problem::internal()
        }
    }
}

/// How long a decision test waits for the provider.
const DECISION_TEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// `POST /api/v1/admin/models/{alias}/decision-test`: ask one saved decision model the fixed
/// synthetic question, nothing stored. One test at a time: each one may be billed.
pub(super) async fn decision_test(
    State(state): State<HostState>,
    alias: Result<Path<String>, PathRejection>,
) -> Response {
    let Ok(Path(alias)) = alias else {
        return problem::not_found();
    };
    let Some(config_dir) = state.config_dir.clone() else {
        return unavailable();
    };
    let Ok(_running) = state.decision_tests.try_acquire() else {
        return problem::problem(StatusCode::CONFLICT, "test_running", vec![]);
    };
    let admin = match state.engine.admin_state() {
        Ok(admin) => admin,
        Err(_) => return problem::internal(),
    };
    let refused = match admin.models.iter().find(|model| model.alias == alias) {
        None => Some(DecisionTestReason::UnknownAlias),
        Some(model) if model.api != "systemone" => Some(DecisionTestReason::NotDecisionModel),
        Some(model) if !model.enabled || !model.provider_enabled => {
            Some(DecisionTestReason::Disabled)
        }
        Some(_) => None,
    };
    let (reason, elapsed) = match refused {
        Some(reason) => (Some(reason), std::time::Duration::ZERO),
        None => {
            crate::decision_models::test_saved_model(config_dir, &alias, DECISION_TEST_TIMEOUT)
                .await
        }
    };
    Json(AdminDecisionTest {
        alias,
        ok: reason.is_none(),
        elapsed_ms: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
        reason,
    })
    .into_response()
}

/// `GET /api/v1/admin/models/usage?alias=gateway/id`: what would break if the model were removed.
/// The alias holds slashes, so it travels as a query parameter rather than a path segment.
pub(super) async fn usage(
    State(state): State<HostState>,
    query: Result<Query<UsageQuery>, QueryRejection>,
) -> Response {
    let Ok(Query(UsageQuery { alias })) = query else {
        return problem::malformed();
    };
    if alias.trim().is_empty() || alias.len() > 512 {
        return problem::malformed();
    }
    json(engine_read(state.engine, move |engine| engine.admin_model_usage(&alias)).await)
}

fn applied(outcome: Result<AdminWrite, assistant_engine::EngineError>) -> Response {
    match outcome {
        Ok(AdminWrite::Applied(state)) => Json::<AdminState>(*state).into_response(),
        Ok(AdminWrite::Stale(state)) => problem::problem(
            StatusCode::CONFLICT,
            "settings_changed",
            vec![diagnostic(
                "",
                format!(
                    "settings are at revision {}; read them again before writing",
                    state.revision
                ),
            )],
        ),
        Ok(AdminWrite::Refused(errors)) => {
            // A redirection the caller did not confirm is a conflict with what is stored, not a
            // malformed document: the document is valid, the consent is missing.
            for consent in ["redirect_unconfirmed", "import_unconfirmed"] {
                if errors.iter().any(|error| error.code == consent) {
                    return problem::problem(StatusCode::CONFLICT, consent, errors);
                }
            }
            problem::problem(StatusCode::UNPROCESSABLE_ENTITY, "invalid", errors)
        }
        Ok(AdminWrite::Unavailable) => unavailable(),
        Err(error) => {
            tracing::error!(%error, "writing the administration document failed");
            problem::internal()
        }
    }
}

fn diagnostic(path: &str, message: impl Into<String>) -> assistant_api::web::Diagnostic {
    assistant_api::web::Diagnostic {
        code: "admin".into(),
        path: path.to_owned(),
        step_id: None,
        message: message.into(),
    }
}

fn unavailable() -> Response {
    problem::problem(
        StatusCode::SERVICE_UNAVAILABLE,
        "admin_unavailable",
        vec![diagnostic(
            "",
            "this home has no administration environment; serve it with one to change providers",
        )],
    )
}
