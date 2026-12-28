//! Administration routes: the provider catalogue, the role assignments, their credentials, and the
//! read-only probes an operator uses before committing a change.
//!
//! Every write is class Owner (cookie, CSRF header and origin), takes the whole document and the
//! revision the caller read, and answers the state as it is now. A revision mismatch is `409
//! settings_changed`, never a merge, so a stale screen cannot resurrect a provider the owner
//! removed in the meantime.
//!
//! `GET /api/v1/admin` is Read: it shows base URLs, model ids and which credential a connection
//! resolves to, never a credential nor a header value.

use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::QueryRejection;
use axum::extract::rejection::{BytesRejection, PathRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use bosco_core::admin::Api;
use bosco_core::api::admin::{
    AdminAssignmentsRequest, AdminCatalogueRequest, AdminDecisionTest, AdminKeyRequest,
    AdminKeyStored, AdminSecretRequest, AdminSecrets, CredentialState, DecisionTestReason,
};
use bosco_core::api::web::Diagnostic;
use serde::Deserialize;

use super::problem::Refusal;
use super::request::params;
use super::request::{NO_OWN_LIMIT, object, off_runtime};
use super::{HostState, problem};
use crate::admin::{AdminError, HostAdmin};

/// The one query the usage read accepts.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct UsageQuery {
    alias: String,
}

/// A whole catalogue document fits well under this; anything larger is not that document.
const MAX_DOCUMENT_BYTES: usize = 512 * 1024;
/// A key is far shorter than this; a longer body is not one.
const MAX_KEY_BYTES: usize = 8 * 1024;
/// One secret value, even fully escaped in JSON, fits well under this.
const MAX_SECRET_BODY_BYTES: usize = 32 * 1024;

fn model_admin(state: &HostState) -> Result<Arc<HostAdmin>, Refusal> {
    Ok(state.model_admin.clone().ok_or_else(unavailable)?)
}

/// Runs `work` off the runtime, where a caller that hangs up does not stop it.
async fn blocking<T: Send + 'static>(
    state: &HostState,
    work: impl FnOnce(&HostAdmin) -> Result<T, AdminError> + Send + 'static,
) -> Result<T, Refusal> {
    let admin = model_admin(state)?;
    Ok(off_runtime(move || work(&admin)).await??)
}

impl From<AdminError> for Refusal {
    fn from(error: AdminError) -> Self {
        let conflict = |code, errors| problem::problem(StatusCode::CONFLICT, code, errors);
        let issue = |status, code, message: String| {
            problem::problem(status, code, vec![diagnostic("", message)])
        };
        match error {
            AdminError::Stale => issue(
                StatusCode::CONFLICT,
                "settings_changed",
                "the settings changed since they were read; read them again before writing".into(),
            ),
            AdminError::Refused(errors) => {
                problem::problem(StatusCode::UNPROCESSABLE_ENTITY, "invalid", errors)
            }
            // The document is valid: what is missing is the consent.
            AdminError::Unconfirmed(errors) => conflict("redirect_unconfirmed", errors),
            AdminError::Moved(errors) => conflict("replacement_changed", errors),
            AdminError::Missing => problem::not_found(),
            AdminError::KeyChanged => conflict("key_changed", vec![]),
            AdminError::KeyRefused(message) => {
                issue(StatusCode::BAD_REQUEST, "key_refused", message)
            }
            AdminError::Unreachable(message) => {
                issue(StatusCode::SERVICE_UNAVAILABLE, "admin_host", message)
            }
            AdminError::Unreadable(message) => issue(
                StatusCode::INTERNAL_SERVER_ERROR,
                "config_unreadable",
                message,
            ),
            AdminError::Failed(error) => {
                tracing::error!(%error, "an administration operation failed");
                problem::internal()
            }
        }
        .into()
    }
}

/// `GET /api/v1/admin`: the whole administration state.
pub(super) async fn state(State(state): State<HostState>) -> Result<Response, Refusal> {
    Ok(Json(blocking(&state, HostAdmin::state).await?).into_response())
}

/// `POST /api/v1/admin/catalogue`: replace the catalogue.
pub(super) async fn write_catalogue(
    State(state): State<HostState>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let request: AdminCatalogueRequest = object(body, MAX_DOCUMENT_BYTES)?;
    let written = blocking(&state, move |admin| {
        admin.write_catalogue(
            &request.revision,
            request.catalogue,
            request.confirm_redirect,
        )
    });
    Ok(Json(written.await?).into_response())
}

/// `POST /api/v1/admin/assignments`: replace the role assignments.
pub(super) async fn write_assignments(
    State(state): State<HostState>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let request: AdminAssignmentsRequest = object(body, MAX_DOCUMENT_BYTES)?;
    let written = blocking(&state, move |admin| {
        admin.write_assignments(&request.revision, request.assignments)
    });
    Ok(Json(written.await?).into_response())
}

/// `POST /api/v1/admin/providers/{id}/key`: store one connection's key once.
pub(super) async fn store_key(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let id = params(id)?;
    let request: AdminKeyRequest = object(body, MAX_KEY_BYTES)?;
    let provider = id.clone();
    let replaced = blocking(&state, move |admin| admin.store_key(&id, &request.api_key));
    Ok(Json(AdminKeyStored {
        replaced: replaced.await?,
        provider,
        credential: CredentialState::Stored,
    })
    .into_response())
}

/// `POST /api/v1/admin/providers/{id}/key/clear`: forget one connection's stored key; with a body
/// `{"api_key"}`, only while that key is the one stored.
pub(super) async fn clear_key(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let id = params(id)?;
    let only = match body {
        Ok(body) if body.is_empty() => None,
        body => Some(object::<AdminKeyRequest>(body, MAX_KEY_BYTES)?.api_key),
    };
    blocking(&state, move |admin| admin.clear_key(&id, only.as_deref())).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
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
) -> Result<Response, Refusal> {
    let Some(config_dir) = state.config_dir.as_deref() else {
        return Err(problem::internal().into());
    };
    let Ok(Path(name)) = name else {
        return Err(invalid_secret_field("name", "the secret name is not valid").into());
    };
    if !crate::secrets::valid_name(&name) {
        return Err(
            invalid_secret_field("name", "the secret name must match [a-z0-9_]{1,40}").into(),
        );
    }
    if let Some(why) = crate::secrets::reserved(&name) {
        return Err(invalid_secret_field("name", why).into());
    }
    let request: AdminSecretRequest = object(body, MAX_SECRET_BODY_BYTES)?;
    if !crate::secrets::valid_value(&request.value) {
        return Err(
            invalid_secret_field("value", "the secret value must be 1 to 4096 bytes").into(),
        );
    }
    Ok(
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
        },
    )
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
pub(crate) fn secret_users(
    engine: &bosco_engine::Engine,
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
    let known = match engine.known_apps() {
        Ok(known) => known,
        Err(why) => {
            users.push(unreadable("la liste des apps", &why));
            Vec::new()
        }
    };
    for known in known {
        let what = format!("l’app « {} »", known.title);
        match engine.active_app(&known.id) {
            Ok(None) => {}
            Ok(Some(active)) => match bosco_core::app::read(&active.id, &active.files) {
                Ok(manifest) => {
                    if manifest.reach.headers.iter().any(|h| h.secret == name) {
                        users.push(user("app", known.title));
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
    let mut users = secret_users(&state.engine, config_dir, name);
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
) -> Result<Response, Refusal> {
    let alias = params(alias)?;
    let catalogue = blocking(&state, HostAdmin::catalogue).await?;
    let Some(model) = catalogue.models.iter().find(|model| model.alias() == alias) else {
        return Err(problem::not_found().into());
    };
    let provider = catalogue.providers.get(&model.provider);
    if provider.is_some_and(|provider| provider.is_proxy()) {
        let message = "this alias goes through a proxy: its capabilities are not guessed";
        return Err(problem::problem(
            StatusCode::UNPROCESSABLE_ENTITY,
            "proxy_alias",
            vec![diagnostic("", message)],
        )
        .into());
    }
    Ok(
        match crate::admin::suggest_capabilities(&model.model).await {
            Ok(Some(suggestion)) => Json(suggestion).into_response(),
            Ok(None) => problem::problem(StatusCode::NOT_FOUND, "no_match", vec![]),
            Err(message) => problem::problem(
                StatusCode::SERVICE_UNAVAILABLE,
                "models_dev",
                vec![diagnostic("", message)],
            ),
        },
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReplacementChoice {
    to: String,
    variant: Option<String>,
}

pub(super) async fn replace_preview(
    State(state): State<HostState>,
    alias: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let alias = params(alias)?;
    let choice: ReplacementChoice = object(body, NO_OWN_LIMIT)?;
    let preview = blocking(&state, move |admin| {
        admin.preview_replacement(&alias, &choice.to, choice.variant.as_deref())
    });
    Ok(Json(preview.await?).into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReplacementRequest {
    to: String,
    variant: Option<String>,
    revision: String,
}

pub(super) async fn replace(
    State(state): State<HostState>,
    alias: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let alias = params(alias)?;
    let request: ReplacementRequest = object(body, NO_OWN_LIMIT)?;
    let admin = model_admin(&state)?;
    // A disconnected browser must not cancel the save halfway.
    let replaced = tokio::spawn(async move {
        let variant = request.variant.as_deref();
        admin
            .replace(&alias, &request.to, variant, &request.revision)
            .await
    });
    Ok(Json(replaced.await??).into_response())
}

pub(super) async fn replace_undo(
    State(state): State<HostState>,
    token: Result<Path<String>, PathRejection>,
) -> Result<Response, Refusal> {
    let token = params(token)?;
    let admin = model_admin(&state)?;
    let revision = tokio::spawn(async move { admin.undo_replacement(&token).await }).await??;
    Ok(Json(serde_json::json!({ "revision": revision })).into_response())
}

/// `GET /api/v1/admin/providers/{id}/models`: what the connection announces.
pub(super) async fn discover(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
) -> Result<Response, Refusal> {
    let id = params(id)?;
    Ok(Json(model_admin(&state)?.discover(&id).await?).into_response())
}

/// `POST /api/v1/admin/providers/{id}/test`: one connectivity probe, nothing stored.
pub(super) async fn test(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
) -> Result<Response, Refusal> {
    let id = params(id)?;
    Ok(Json(model_admin(&state)?.test_connection(&id).await?).into_response())
}

/// How long a decision test waits for the provider.
const DECISION_TEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// `POST /api/v1/admin/models/{alias}/decision-test`: ask one saved decision model the fixed
/// synthetic question, nothing stored. One test at a time: each one may be billed.
pub(super) async fn decision_test(
    State(state): State<HostState>,
    alias: Result<Path<String>, PathRejection>,
) -> Result<Response, Refusal> {
    let alias = params(alias)?;
    let Some(config_dir) = state.config_dir.clone() else {
        return Err(unavailable().into());
    };
    let Ok(_running) = state.decision_tests.try_acquire() else {
        return Err(problem::problem(StatusCode::CONFLICT, "test_running", vec![]).into());
    };
    let catalogue = blocking(&state, HostAdmin::catalogue).await?;
    let refused = match catalogue.models.iter().find(|model| model.alias() == alias) {
        None => Some(DecisionTestReason::UnknownAlias),
        Some(model) if model.api != Api::SystemOne => Some(DecisionTestReason::NotDecisionModel),
        Some(model) if !catalogue.serves(model) => Some(DecisionTestReason::Disabled),
        Some(_) => None,
    };
    let (reason, elapsed) = match refused {
        Some(reason) => (Some(reason), std::time::Duration::ZERO),
        None => {
            crate::decision_models::test_saved_model(config_dir, &alias, DECISION_TEST_TIMEOUT)
                .await
        }
    };
    Ok(Json(AdminDecisionTest {
        alias,
        ok: reason.is_none(),
        elapsed_ms: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
        reason,
    })
    .into_response())
}

/// `GET /api/v1/admin/models/usage?alias=gateway/id`: what would break if the model were removed.
/// The alias holds slashes, so it travels as a query parameter rather than a path segment.
pub(super) async fn usage(
    State(state): State<HostState>,
    query: Result<Query<UsageQuery>, QueryRejection>,
) -> Result<Response, Refusal> {
    let Ok(Query(UsageQuery { alias })) = query else {
        return Err(problem::malformed().into());
    };
    if alias.trim().is_empty() || alias.len() > 512 {
        return Err(problem::malformed().into());
    }
    let usage = blocking(&state, move |admin| admin.usage(&alias));
    Ok(Json(usage.await?).into_response())
}

fn diagnostic(path: &str, message: impl Into<String>) -> bosco_core::api::web::Diagnostic {
    bosco_core::api::web::Diagnostic::new("admin", path, message)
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
