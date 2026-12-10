//! Axum HTTP surface health, session create/get, message and
//! stop routing. SSE streaming lives in `server::sse`.
//!
//! Response bodies are FROZEN:
//! - `GET  /v1/health`        -> `{status:"ok"}`
//! - `POST /v1/mcp/{server}/app` `{uri}|{html}` -> `{path,expires_in_ms}`: parks an MCP app document (see `mcp_app.rs`); `GET /mcp-app/{token}` serves it once, without the bearer, under its own CSP
//! - `GET  /v1/mcp`           -> `{incarnation,revision,servers:[{server_id,transport,state,tool_count,skipped_tools,skipped_more,error,stderr_tail,stderr_truncated}]}`;
//!   the service's MCP servers (global, not per workspace). `state` is starting/ready/failed/disabled;
//!   `tool_count` is 0 unless ready; text is redacted and bounded. Keep the highest `revision` of one
//!   `incarnation`; the live-only `mcp.status` event carries the same body.
//! - `GET /v1/mcp/:server/resource?uri=ui://…` -> `{uri,mime_type,text,blob}`;
//!   `POST /v1/mcp/:server/call` `{name,arguments}` -> the tool's MCP result (an `isError` result
//!   is still 200). Failures are `{error,reason}`: 400 `mcp_invalid_request`/`mcp_invalid_params`,
//!   404 `mcp_unknown_server`/`mcp_unknown_tool`, 502 `mcp_rejected`/`mcp_invalid_response`,
//!   503 `mcp_unavailable`, 504 `mcp_timeout`. A server's own error text is redacted, one line and
//!   at most `mcp::UI_ERROR_DETAIL_CHARS` characters; the longer diagnostic goes to the log.
//! - `GET /v1/layers?workspace=` -> `{layers:[{layer,status,model,variant,gateway,upstream_id,api,reason,variant_diagnostic?}]}`; exactly three lower layers, usable means validated assignment/API, not connectivity. Cached-only unresolved preferred-low is explicit, never a resolved runtime variant.
//! - `GET /v1/agents?workspace=&session_id=` -> `{default_agent,agents:[{id,description,mode,assignment,effective,override?,warning,inherits_parent}]}`; canonical model identities and sanitized source/variant summaries only.
//!   Session definitions are pinned for live sessions; base assignments project current config.
//!   Missing authoritative saved model/variant provenance returns a diagnostic, never inferred override sources.
//! - `GET  /v1/models?workspace=` -> canonical catalog entries and `default_agent`
//! - `GET /v1/settings?workspace=` -> `{revision,paths,fields,gateways}`; no keys or header values.
//! - `PUT /v1/settings?workspace=` accepts `{revision,key,value}`; null removes, stale revisions
//!   return 409 reason `stale`, invalid choices 400 reason `invalid`. Writes are serialized and atomic.
//!   `restart`: after WithNav restarts (conservative for layers). `new_sessions`: next use, including
//!   new sessions, model/agent switches and newly started subagents; running turns keep their values.
//!   `live`: changing client applies at once; other open clients on their next start.
//! - `POST /v1/gateways/{name}/test?workspace=` -> `{ok,status,latency_ms,model_count,error}`;
//!   probes `/models` without writing the catalogue or returning upstream secrets.
//! - `POST /v1/sessions`      -> `{session_id, root_actor_id:"agent:main", actor_state:"idle"}`
//!   (422 `{"error", "reason":"no_context_window"}` for a chat alias with no known window)
//! - `GET  /v1/sessions/:id`  -> `{session_id, actor_state, workspace, model, variant, current_seq}`
//!   (`variant` is the variant name or null; `POST /v1/sessions` takes an optional `variant`)
//! - `POST /v1/sessions/:id/messages` -> `{command_id, accepted:true, actor_state, notice?}`
//!   (frozen error bodies: 404 unknown id / 409 stopping / 503 `{"accepted":false,"reason":"inbox_full"}`
//!   / 400 unsupported content or invalid skill selection). All errors share the `{"error": ...}` shape.
//!   A stopped conversation (stopped, or stored only) answers 409
//!   `{"error", "reason":"resume_required"}`: resume it first.
//! - `POST /v1/sessions/:id/stop` -> `{accepted:true, actor_state:"stopped"}`
//! - `POST /v1/sessions/:id/permissions/:request_id` `{decision:"allow_once"|"allow_always"|"reject", message?}` (legacy values accepted)
//!   -> `{accepted:true}`: the typed answer to a `permission.requested`. 404 unknown session or
//!   malformed id, 409 `{"error","reason":"permission_stale"}` for a request that is not waiting
//!   (answered, cancelled, expired, never existed), 400 for a body that is not a decision.
//! - `POST /v1/sessions/:id/secrets/:request_id` `{value?, name?, ttl:"1h"|"24h"|"session", scope:"session"|"workspace", decline?}`
//!   -> `{accepted:true, secret?:{name,scope,ttl,expires_at?,created_at,use_count,last4}}`: the
//!   Captain's answer to a `request_secret` (`agent.yield` kind `secret`, `question_call_id` is
//!   the request id). The value never enters a command, an event or the history: the request's
//!   result is metadata (`message.received.secret`). A settled request answers 409
//!   `{"error","reason":"secret_stale"}` to a decline, and stores a value given with its `name`.
//! - `GET  /v1/sessions/:id/secrets` -> `{secrets:[…]}`, metadata only;
//!   `DELETE /v1/sessions/:id/secrets/:name` -> 204, or 404 when there is none.
//! - `GET  /v1/sessions/:id/context` -> the context snapshot (`alias, variant?, window, window_source, estimate_total, breakdown{system,rules,skills_catalog,tools,messages,goal?}, output_reserve, margin, input_budget, percent, last_usage?{prompt_tokens,completion_tokens,step}, revision`); an estimate of the NEXT request, `last_usage` is the provider's count for the last one
//! - `GET  /v1/sessions/:id/ledger` -> the session ledger (`through_seq, turns{count,last?{turn_id,outcome}}, files_touched[{path,changes,last_turn}], commands[{command,outcome{status,code?|error?},turn}], repeated_failures[{command,count,last_error}], last_turn_text, open_questions[{kind,id,title,child_session_id?}], compactions, goal`),
//!   folded on every read from the stored events, so a stopped session has one too; every list
//!   and text is bounded (`withnav_client_api::ledger`); unknown id 404 like `/context`
//! - `GET /v1/sessions/:id/skills` -> `{skills:[{name,description}],disabled_reason?}`: only catalog-listed skills; no rows when the agent disables `skill`.
//!   Message content accepts one `{type:"skill",name}` alongside text. Admission loads it through
//!   the skill tool's bounded loader before accepting the message; unknown, omitted, disabled or
//!   unreadable skills return 400 without sending anything. The exact bounded tool-loader output
//!   is JSON-escaped into a delimited block in the Captain's own user message, never a synthetic tool call.
//!   Accepted selection is recorded as optional `message.received.selected_skill:{name,origin:"captain"}`.
//!   If the consuming turn's pinned agent disables skills, the whole command is refused before
//!   transcript mutation; `command.result` carries its command id as operation id and correlation.
//! - `GET  /v1/workspaces`    -> `{workspaces:[{path,name,launched,session_count,updated_at?,branch?,dirty?}]}`:
//!   the workspaces `nav web` was started with (`launched:true`, argument order), then the
//!   history's other workspaces that still exist, newest activity first; child sessions are not counted.
//!   Hidden history workspaces are omitted; creating a session makes its workspace visible again.
//! - `DELETE /v1/workspaces?path=<abs>` -> 204, hides without deleting sessions.
//!   With `sessions=delete`, stops and deletes root sessions and their children, returns `{deleted:N}` (root count).
//!   A command-line workspace returns 409 `{reason:"launched",error}`; invalid paths return 400.
//! - `POST /v1/workspaces?path=<abs>` -> 204, idempotently unhides an existing directory.
//! - `GET  /v1/intent?workspace=<abs path>` -> `{exists,intent,plan,decisions,active_spec,raw}`
//!   from `.withnav/intent.md` (nullable strings; 400 without an absolute `workspace`)
//! - Every other path, only when started by `nav web` (`ServerConfig.web`): the embedded browser
//!   client's files, `index.html` for unknown non-`/v1/` paths; no token needed, unknown `/v1/` paths stay 404.
//! - `POST /v1/sessions/:id/attachments?name=<file name>` raw image bytes -> the stored `ImageRef`
//!   `{attachment_id, media_type, name, size, width, height}`. PNG, JPEG, GIF and WebP are
//!   identified from the bytes (name and `Content-Type` are ignored), at most 3.75 MiB and 8000 px a
//!   side, 64 per session. An SVG is stored as its PNG rendering. Errors keep the `{"error", "reason"}` shape: 404 `unknown_session`,
//!   413 `too_large`, 415 `unsupported_type`, 400 `invalid_image`/`too_wide`, 409 `quota`,
//!   503 `attachments_unavailable`.
//! - `GET /v1/sessions/:id/attachments/:attachment_id` -> the bytes with the stored `Content-Type`,
//!   `X-Content-Type-Options: nosniff`; 404 unless the image belongs to that session.
//! - `GET  /v1/commands`      -> `{commands:[{name, description, args_hint}]}`
//! - `POST /v1/sessions/:id/commands` `{name, arguments?}` -> `{operation_id, ok, data?, error?}`
//!   (a command that cannot run is 200 with `ok:false` and an `error`; the same
//!   statuses as `/messages` for a session that cannot take commands)

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::SystemTime;

use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde::Serialize;
use serde_json::json;
use ulid::Ulid;

use crate::bus::command::{Command, ContentBlock, DeliveryMode};
use crate::bus::event::ROOT_ACTOR_ID;
use crate::error::ServerError;
use crate::provider::openai::ClientCache;
use crate::server::session::{AppState, ServerConfig};
use withnav_client_api::protocol::{
    AcceptedBody, ApiKind, CommandsBody, CreateSessionResponse, Discrepancy, HealthBody,
    ModelEntry, ModelsBody, ServerCommand, SessionListBody, SessionListEntry, StopResponse,
};

/// Distinguishes an omitted field (`None`, by `serde(default)`) from an
/// explicit `null` (`Some(None)`).
fn present_or_null<'de, D>(d: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(d).map(Some)
}

/// Frozen create-session request.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateSessionRequest {
    pub workspace: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub editor: Option<bool>,
    /// The primary agent a new session runs as (`build` when absent). A
    /// resumed session keeps the agent it was stored with.
    #[serde(default)]
    pub agent: Option<String>,
    /// The model variant to start on: a string is the exact name of a
    /// variant the alias offers, `null` means no variant, and an omitted
    /// field means the alias's default variant.
    #[serde(default, deserialize_with = "present_or_null")]
    pub variant: Option<Option<String>>,
    /// Optional id of a past conversation to resume (same id returned; the
    /// conversation continues with its stored events and transcript).
    #[serde(default)]
    pub resume: Option<String>,
}

/// `POST /v1/sessions/:id/messages` request. The server — never
/// the client — assigns `source_actor_id` (`user:http`), so the wire carries
/// no impersonatable sender field.
#[derive(Debug, Deserialize)]
pub struct PostMessageRequest {
    #[serde(default)]
    pub answer: Option<crate::tools::control::AskAnswer>,
    pub target_actor_id: String,
    #[serde(default)]
    pub mode: Option<String>,
    pub content: Vec<ContentBlock>,
}

/// The Axum router for this slice's routes. Tests mount it directly via
/// `tower::ServiceExt::oneshot`.
pub fn app(state: AppState) -> Router {
    let web = state.http.web.is_some();
    let router = Router::new()
        .route("/v1/health", get(health))
        .route("/v1/hello", get(hello))
        .route("/v1/shutdown", post(shutdown))
        .merge(super::flows::router())
        .merge(super::lsp_route::router())
        .merge(super::pairing::router())
        .merge(super::permissions::router())
        .merge(super::memory::router())
        .route("/v1/models", get(list_models))
        .route("/v1/mcp", get(mcp_status))
        .route("/v1/mcp/{server}/resource", get(get_mcp_resource))
        .route("/v1/mcp/{server}/call", post(post_mcp_call))
        .route("/v1/mcp/{server}/app", post(super::mcp_app::mint))
        .route("/mcp-app/{token}", get(super::mcp_app::load))
        .route("/v1/layers", get(list_layers))
        .route("/v1/agents", get(list_agents))
        .route(
            "/v1/settings",
            get(super::settings::get).put(super::settings::put),
        )
        .route("/v1/gateways/{name}/test", post(super::settings::test))
        .route("/v1/waiting", get(super::waiting::get_waiting))
        .route("/v1/sessions", get(list_sessions).post(create_session))
        .route("/v1/sessions/{id}", get(get_session).delete(delete_session))
        .route("/v1/sessions/{id}/messages", post(post_message))
        .route("/v1/sessions/{id}/stop", post(stop_session))
        .route(
            "/v1/sessions/{id}/attachments",
            post(upload_attachment).layer(DefaultBodyLimit::max(
                crate::session::attachments::MAX_IMAGE_BYTES + UPLOAD_BODY_SLACK,
            )),
        )
        .route(
            "/v1/sessions/{id}/attachments/{attachment_id}",
            get(get_attachment),
        )
        .route(
            "/v1/sessions/{parent}/children/{child}/continue",
            post(continue_child),
        )
        .route(
            "/v1/sessions/{id}/permissions/{request_id}",
            post(answer_permission),
        )
        .route("/v1/sessions/{id}/secrets", get(list_secrets))
        .route(
            "/v1/sessions/{id}/secrets/{key}",
            post(submit_secret).delete(revoke_secret),
        )
        .route("/v1/sessions/{id}/context", get(get_context))
        .route("/v1/sessions/{id}/ledger", get(get_ledger))
        .route("/v1/sessions/{id}/skills", get(get_skills))
        .route(
            "/v1/workspaces",
            get(crate::server::web::list_workspaces)
                .delete(crate::server::web::hide_workspace)
                .post(crate::server::web::unhide_workspace),
        )
        .route("/v1/intent", get(crate::server::web::get_intent))
        .route("/v1/commands", get(list_commands))
        .route("/v1/sessions/{id}/commands", post(post_command))
        .route("/v1/sessions/{id}/bypass", post(post_bypass))
        .route(
            "/v1/sessions/{id}/events",
            get(crate::server::sse::get_events),
        )
        .with_state(state.clone());
    let router = if web {
        router.fallback(crate::server::web::serve_asset)
    } else {
        router
    };
    let app_state = state.clone();
    router.layer(axum::middleware::from_fn(
        move |request: axum::http::Request<axum::body::Body>, next: axum::middleware::Next| {
            let app_state = app_state.clone();
            async move {
                let bound_port = app_state.http.bind.port();

                // 1. Host check: when present, must equal 127.0.0.1:<bound port> or localhost:<bound port>; else 421 Misdirected Request.
                if let Some(host) = request
                    .headers()
                    .get(axum::http::header::HOST)
                    .and_then(|v| v.to_str().ok())
                {
                    let host = host.trim();
                    let valid = if bound_port > 0 {
                        host == format!("127.0.0.1:{bound_port}")
                            || host == format!("localhost:{bound_port}")
                    } else {
                        host == "127.0.0.1"
                            || host == "localhost"
                            || host.split_once(':').is_some_and(|(h, p)| {
                                (h == "127.0.0.1" || h == "localhost") && p.parse::<u16>().is_ok()
                            })
                    };
                    if !valid {
                        return StatusCode::MISDIRECTED_REQUEST.into_response();
                    }
                }

                // 2. Origin check: when present, must equal http://127.0.0.1:<port> or http://localhost:<port>; null and anything else -> 403.
                if let Some(origin) = request
                    .headers()
                    .get(axum::http::header::ORIGIN)
                    .and_then(|v| v.to_str().ok())
                {
                    let origin = origin.trim();
                    if origin == "null" {
                        return StatusCode::FORBIDDEN.into_response();
                    }
                    let valid = if bound_port > 0 {
                        origin == format!("http://127.0.0.1:{bound_port}")
                            || origin == format!("http://localhost:{bound_port}")
                    } else {
                        origin == "http://127.0.0.1"
                            || origin == "http://localhost"
                            || origin
                                .strip_prefix("http://127.0.0.1:")
                                .or_else(|| origin.strip_prefix("http://localhost:"))
                                .is_some_and(|p| p.parse::<u16>().is_ok())
                    };
                    if !valid {
                        return StatusCode::FORBIDDEN.into_response();
                    }
                }

                // 3. Auth check
                let path = request.uri().path();
                let public = path == "/v1/health"
                    || path == "/v1/hello"
                    || path == "/v1/pair/exchange"
                    || (web && crate::server::web::is_public_asset_path(path))
                    || super::mcp_app::is_app_load(request.method(), path);

                if !public && let Some(owner_token) = app_state.http.bearer_token.as_deref() {
                    use axum::http::header::AUTHORIZATION;
                    let bearer = request
                        .headers()
                        .get(AUTHORIZATION)
                        .and_then(|v| v.to_str().ok())
                        .and_then(|h| h.strip_prefix("Bearer ").map(str::trim));

                    let Some(bearer) = bearer else {
                        return StatusCode::UNAUTHORIZED.into_response();
                    };

                    let is_owner_only =
                        path == "/v1/shutdown" || path == "/v1/pair" || path == "/v1/lsp";

                    if is_owner_only {
                        if !crate::server::owner::constant_time_eq(bearer, owner_token) {
                            return StatusCode::UNAUTHORIZED.into_response();
                        }
                    } else if !crate::server::owner::constant_time_eq(bearer, owner_token)
                        && !app_state.pairing.accepts(bearer)
                    {
                        return StatusCode::UNAUTHORIZED.into_response();
                    }
                }

                // After shutdown latched, only liveness answers: new work would start in a
                // server that is draining its sessions.
                if *app_state.admission.lock().await && !matches!(path, "/v1/health" | "/v1/hello")
                {
                    return StatusCode::SERVICE_UNAVAILABLE.into_response();
                }

                next.run(request).await
            }
        },
    ))
}

/// Loopback bind + graceful shutdown (SIGINT/SIGTERM -> every active session
/// gets its sequencer fence fired, emitting `session.end`, then the server
/// drains and exits).
pub async fn serve(
    config: ServerConfig,
    hooks: std::sync::Arc<dyn crate::session::SessionHooks>,
    client_cache: Arc<ClientCache>,
) -> Result<(), ServerError> {
    config.validate()?;
    let addr: SocketAddr = config.bind;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    serve_state_on(AppState::with_hooks(config, hooks, client_cache)?, listener).await
}

/// The serve body over an already-bound listener with a fresh shared state —
/// the testable seam for the real-socket acceptance test (ephemeral
/// `127.0.0.1:0` bind).
pub async fn serve_on(
    config: ServerConfig,
    listener: tokio::net::TcpListener,
    client_cache: Arc<ClientCache>,
) -> Result<(), ServerError> {
    serve_state_on(AppState::new(config, client_cache)?, listener).await
}

/// The serve body over an already-bound listener and a CALLER-SUPPLIED
/// state: the real graceful-shutdown path (`with_graceful_shutdown` +
/// `shutdown_signal`) runs against the same registry the caller holds, so a
/// test can create sessions and observe their events through it.
pub async fn serve_state_on(
    state: AppState,
    listener: tokio::net::TcpListener,
) -> Result<(), ServerError> {
    let mut state = state;
    Arc::make_mut(&mut state.http).bind = listener.local_addr()?;
    let app = app(state.clone());
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal(state))
    .await?;
    Ok(())
}

/// Serve until an EXTERNAL shutdown future resolves (the navigator drives it
/// with its LSP exit), then close every session the same way a signal
/// would: each one's fence emits `session.end`, then the server drains.
/// Unlike [`serve_state_on`] there is no signal handler — the caller owns
/// the shutdown condition.
pub async fn serve_until(
    state: AppState,
    listener: tokio::net::TcpListener,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> Result<(), ServerError> {
    serve_wrapped_until(state, listener, |router| router, shutdown).await
}

/// [`serve_until`] with the host's own outer layer around [`app`]: a host that serves the same
/// routes under a narrower policy (one workspace, no bypass) wraps them here instead of
/// re-implementing them. A layer `wrap` adds runs before the routes' own host, origin and token
/// checks, so it may only refuse a request, never admit one those checks would refuse.
pub async fn serve_wrapped_until(
    state: AppState,
    listener: tokio::net::TcpListener,
    wrap: impl FnOnce(Router) -> Router,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> Result<(), ServerError> {
    let shutdown_state = state.clone();
    let shutdown = async move {
        shutdown.await;
        shutdown_state.close_all().await;
    };
    let mut state = state;
    Arc::make_mut(&mut state.http).bind = listener.local_addr()?;
    let app = wrap(app(state));
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .await?;
    Ok(())
}

/// SIGINT/SIGTERM: close all sessions (each emits `session.end{final_seq}`,
/// tombstoning itself) and only then release the server to finish draining.
async fn shutdown_signal(state: AppState) {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => {
                sig.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    let shutdown_requested = state.shutdown_notified();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
        _ = shutdown_requested => {},
    }
    // Close admission first (a signal arrives without the shutdown route's latch), then end
    // the editors' connections, so neither a new request nor an editor event can start work
    // in a session that is being drained.
    *state.admission.lock().await = true;
    if let Some(navigator) = &state.navigator {
        navigator.shutdown().await;
    }
    state.close_all().await;
}

async fn health() -> Json<HealthBody> {
    Json(HealthBody {
        status: "ok".into(),
    })
}

#[derive(Deserialize)]
struct HelloQuery {
    nonce: String,
}

async fn hello(
    State(state): State<AppState>,
    Query(query): Query<HelloQuery>,
) -> Json<crate::server::owner::Hello> {
    let token = state.http.bearer_token.as_deref().unwrap_or("");
    let proof = crate::server::owner::hello_proof(token, &query.nonce, state.instance());
    Json(crate::server::owner::Hello {
        protocol: crate::server::owner::PROTOCOL,
        build: env!("WITHNAV_VERSION").to_string(),
        instance: state.instance().to_string(),
        proof,
    })
}

async fn shutdown(
    State(state): State<AppState>,
    body: Option<Json<crate::server::owner::ShutdownRequest>>,
) -> Response {
    let req = body.map(|b| b.0).unwrap_or_default();
    let mut admission = state.admission.lock().await;
    // The service decides under its own admission lock, which every message and session
    // start takes: a non-forced shutdown either sees that work and refuses, or closes before it.
    if !state.service().try_close(req.force) {
        return (
            StatusCode::CONFLICT,
            Json(json!({
                "reason": "busy"
            })),
        )
            .into_response();
    }
    *admission = true;
    state.trigger_shutdown();
    (
        StatusCode::ACCEPTED,
        Json(json!({
            "status": "shutting down"
        })),
    )
        .into_response()
}

/// `GET /v1/mcp`: the MCP servers' status, for a client that connects after the last
/// `mcp.status` event (that event is live-only).
async fn mcp_status(State(state): State<AppState>) -> Json<crate::mcp::McpSnapshot> {
    Json(state.service().mcp_status())
}

#[derive(Deserialize)]
struct McpResourceQuery {
    uri: String,
}

#[derive(Deserialize)]
struct McpCallBody {
    name: String,
    #[serde(default)]
    arguments: serde_json::Map<String, serde_json::Value>,
}

/// An extractor rejection on an MCP App route: the app sees a stable message. The rejection text
/// quotes request values (tool arguments may hold tokens) and the app renders whatever it gets,
/// so only the rejection's status is logged.
fn mcp_bad_request(route: &'static str, rejected: StatusCode) -> Response {
    tracing::warn!(
        route,
        status = rejected.as_u16(),
        "MCP App request rejected"
    );
    error_response(ServerError::Mcp(crate::mcp::McpUiError::InvalidRequest(
        "invalid MCP App request",
    )))
}

type McpServerPath = Result<Path<String>, axum::extract::rejection::PathRejection>;

async fn get_mcp_resource(
    State(state): State<AppState>,
    server: McpServerPath,
    query: Result<axum::extract::Query<McpResourceQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    let (server, query) = match (server, query) {
        (Ok(Path(server)), Ok(axum::extract::Query(query))) => (server, query),
        (Err(rejection), _) => return mcp_bad_request("resource", rejection.status()),
        (_, Err(rejection)) => return mcp_bad_request("resource", rejection.status()),
    };
    match state.service().mcp_read_resource(&server, &query.uri).await {
        Ok(body) => Json(body).into_response(),
        Err(error) => error_response(error.into()),
    }
}

async fn post_mcp_call(
    State(state): State<AppState>,
    server: McpServerPath,
    body: Result<Json<McpCallBody>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let (server, body) = match (server, body) {
        (Ok(Path(server)), Ok(Json(body))) => (server, body),
        (Err(rejection), _) => return mcp_bad_request("call", rejection.status()),
        (_, Err(rejection)) => return mcp_bad_request("call", rejection.status()),
    };
    match state
        .service()
        .mcp_call_tool(&server, &body.name, body.arguments)
        .await
    {
        Ok(result) => Json(result).into_response(),
        Err(error) => error_response(error.into()),
    }
}

#[derive(Deserialize)]
struct AssignmentQuery {
    workspace: Option<String>,
    session_id: Option<String>,
}

fn require_workspace(value: Option<&str>) -> Result<&str, ServerError> {
    value.ok_or_else(|| ServerError::MalformedBody("missing query parameter: workspace".into()))
}

async fn list_layers(
    State(state): State<AppState>,
    axum::extract::Query(query): axum::extract::Query<AssignmentQuery>,
) -> Response {
    let workspace = match require_workspace(query.workspace.as_deref()) {
        Ok(workspace) => workspace,
        Err(err) => return error_response(err),
    };
    match state
        .assignment_layers(std::path::Path::new(workspace))
        .await
    {
        Ok(body) => Json(body).into_response(),
        Err(error) => error_response(error),
    }
}

async fn list_agents(
    State(state): State<AppState>,
    axum::extract::Query(query): axum::extract::Query<AssignmentQuery>,
) -> Response {
    let workspace = match require_workspace(query.workspace.as_deref()) {
        Ok(workspace) => workspace,
        Err(err) => return error_response(err),
    };
    let session = match query.session_id {
        Some(id) => match id.parse() {
            Ok(id) => Some(id),
            Err(_) => return error_response(ServerError::SessionNotFound(id)),
        },
        None => None,
    };
    match state
        .assignment_agents(std::path::Path::new(workspace), session)
        .await
    {
        Ok(body) => Json(body).into_response(),
        Err(error) => error_response(error),
    }
}

async fn create_session(
    State(state): State<AppState>,
    body: Result<Json<CreateSessionRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let request = match json_body(body) {
        Ok(parsed) => parsed,
        Err(err) => return error_response(err),
    };
    let resume: Option<Ulid> = match request.resume.as_deref().map(str::parse) {
        None => None,
        Some(Ok(parsed)) => Some(parsed),
        Some(Err(_)) => {
            return error_response(ServerError::SessionNotFound(request.resume.unwrap()));
        }
    };
    // A relative workspace would resolve against the owner's working directory, which is
    // whichever directory the first client happened to start it from.
    if !std::path::Path::new(&request.workspace).is_absolute() {
        return error_response(ServerError::MalformedBody(
            "workspace must be an absolute path".to_string(),
        ));
    }
    if resume.is_some()
        && (request.editor.is_some()
            || request.model.is_some()
            || request.agent.is_some()
            || request.variant.is_some())
    {
        return error_response(ServerError::MalformedBody(
            "resume accepts only workspace and resume; saved editor and selection are retained"
                .to_string(),
        ));
    }
    let session_id = match resume {
        Some(_) => {
            state
                .create_or_resume_session(
                    std::path::Path::new(&request.workspace),
                    request.model.as_deref(),
                    false,
                    resume,
                )
                .await
        }
        None => state
            .create_session_with(
                std::path::Path::new(&request.workspace),
                request.model.as_deref(),
                request.editor.unwrap_or(false),
                match request.variant {
                    None => crate::session::VariantChoice::Default,
                    Some(None) => crate::session::VariantChoice::Clear,
                    Some(Some(name)) => crate::session::VariantChoice::Exact(name),
                },
                request.agent.as_deref(),
            )
            .await
            .map(|id| (id, false)),
    };
    match session_id {
        Ok((id, _)) => (
            StatusCode::OK,
            Json(CreateSessionResponse {
                session_id: id.to_string(),
                root_actor_id: ROOT_ACTOR_ID.into(),
                actor_state: "idle".into(),
            }),
        )
            .into_response(),
        Err(err) => error_response(err),
    }
}

async fn get_session(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    let parsed = match parse_session_id(id) {
        Ok(parsed) => parsed,
        Err(err) => return error_response(err),
    };
    json_result(state.session_summary(parsed).await)
}

/// `GET /v1/sessions?workspace=<abs path>`: the workspace's conversations,
/// newest `updated_at` first.
async fn list_sessions(
    State(state): State<AppState>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Response {
    let workspace = match require_workspace(params.get("workspace").map(String::as_str)) {
        Ok(workspace) => workspace,
        Err(err) => return error_response(err),
    };
    match state.list(workspace).await {
        Ok(rows) => {
            let mut sessions = Vec::with_capacity(rows.len());
            for row in rows {
                let summary = row.summary;
                sessions.push(SessionListEntry {
                    yolo: summary.yolo,
                    permissions_unavailable: summary.permissions_unavailable,
                    bypass: summary.bypass,
                    bypass_seq: summary.bypass_seq,
                    incarnation: summary.incarnation,
                    editor: summary.editor,
                    read_only: row.read_only,
                    resume_disabled_reason: row.resume_disabled_reason,
                    id: row.id.to_string(),
                    title: row.title,
                    created_at: row.created_at,
                    updated_at: row.updated_at,
                    message_count: row.message_count,
                    agent: summary.agent,
                    model: summary.model,
                    variant: summary.variant,
                    source: summary.source,
                    variant_source: summary.variant_source,
                    gateway: summary.gateway,
                    upstream_id: summary.upstream_id,
                    current_seq: summary.current_seq,
                    live: row.live,
                    parent_session_id: row.parent_session_id,
                    child_status: row.child_status,
                    promptable: row.promptable,
                });
            }
            (StatusCode::OK, Json(SessionListBody { sessions })).into_response()
        }
        Err(err) => error_response(err),
    }
}

/// `DELETE /v1/sessions/{id}`: 204 on success; 404 only when the id is
/// neither in memory nor on disk.
async fn delete_session(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    let parsed = match parse_session_id(id) {
        Ok(parsed) => parsed,
        Err(err) => return error_response(err),
    };
    match state.delete(parsed).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(err) => error_response(err),
    }
}

/// `GET /v1/models?workspace=<abs path>`: the canonical model catalog.
async fn list_models(
    State(state): State<AppState>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Response {
    let workspace = match require_workspace(params.get("workspace").map(String::as_str)) {
        Ok(workspace) => workspace,
        Err(err) => return error_response(err),
    };
    let workspace = std::path::Path::new(workspace);
    let catalog = crate::provider::config::load_models(
        state.config().models_path.as_deref(),
        workspace,
        &state.config().config_dir,
    );
    match catalog {
        Ok((catalog, _)) => {
            let default_agent = match crate::settings::load(&state.config().config_dir)
                .map_err(|_| "settings unavailable")
                .and_then(|s| {
                    let id = s.default_agent().map_err(|_| "invalid default_agent")?;
                    crate::agent::definitions::AgentId::parse(id)
                        .map(|_| id.to_string())
                        .map_err(|_| "invalid default_agent")
                }) {
                Ok(agent) => agent,
                Err(reason) => return error_response(ServerError::MalformedBody(reason.into())),
            };
            for model in catalog.models.values() {
                let name = format!("{}/{}", model.provider, model.model);
                let resolved = crate::provider::model_name::ModelName::parse(&name, &catalog)
                    .map_err(|_| "invalid catalog identity")
                    .and_then(|name| {
                        catalog.resolve_name(&name).map_err(|error| match error {
                            crate::error::ProviderError::AmbiguousModel { .. } => {
                                "ambiguous catalog identity"
                            }
                            _ => "unavailable catalog identity",
                        })
                    });
                if let Err(reason) = resolved {
                    return error_response(ServerError::MalformedBody(reason.into()));
                }
            }
            let mut models = catalog
                .models
                .into_iter()
                .map(|(key, m)| {
                    (
                        key,
                        ModelEntry {
                            name: format!("{}/{}", m.provider, m.model),
                            provider_group: m
                                .model
                                .split_once('/')
                                .map_or_else(|| m.provider.clone(), |(group, _)| group.to_string()),
                            gateway: m.provider,
                            upstream_id: m.model,
                            api: wire_api(m.api),
                            supports_tools: m.supports_tools,
                            supports_parallel_tool_calls: m.supports_parallel_tool_calls,
                            context_window: m.context_window,
                            enabled: None,
                            disabled_reason: None,
                            window_source: None,
                            stale: None,
                            stale_age_secs: None,
                            refresh_error: None,
                            reported_output: None,
                            max_input_tokens: m.max_input_tokens,
                            discrepancy: None,
                            variants: m.variants.unwrap_or_default().into_keys().collect(),
                            default_variant: m.default_variant,
                            default_variant_unavailable: None,
                            images: m.images,
                            images_source: m.images.map(|_| "models.json".to_string()),
                        },
                    )
                })
                .collect::<Vec<_>>();
            for (key, entry) in &mut models {
                if entry.api != ApiKind::Chat {
                    entry.enabled = Some(true);
                    continue;
                }
                match state.resolve_model_metadata(workspace, key).await {
                    Ok(resolution) => {
                        match resolution.default_override(key) {
                            Ok(chosen) => entry.default_variant = chosen.map(|(name, _)| name),
                            Err(unknown) => {
                                entry.default_variant = None;
                                entry.default_variant_unavailable = Some(unknown.variant)
                            }
                        }
                        entry.context_window = Some(resolution.window);
                        entry.enabled = Some(true);
                        entry.window_source = Some(resolution.window_source);
                        entry.stale = Some(resolution.stale);
                        entry.stale_age_secs = resolution.stale_age_secs;
                        entry.refresh_error = resolution.refresh_error;
                        entry.reported_output = resolution.reported_output;
                        entry.max_input_tokens = resolution.max_input_tokens;
                        entry.discrepancy = resolution.discrepancy.map(|d| Discrepancy {
                            configured: d.configured,
                            discovered: d.discovered,
                        });
                        entry.variants = resolution.variants.into_keys().collect();
                        entry.images = resolution.images;
                        entry.images_source = Some(resolution.images_source);
                    }
                    Err(error) => {
                        entry.enabled = Some(false);
                        entry.disabled_reason = Some(model_catalog_error(&error).into());
                    }
                }
            }
            let mut models: Vec<_> = models.into_iter().map(|(_, entry)| entry).collect();
            models.sort_by(|a, b| a.name.cmp(&b.name));
            (
                StatusCode::OK,
                Json(ModelsBody {
                    models,
                    default_agent: Some(default_agent),
                }),
            )
                .into_response()
        }
        Err(_) => error_response(ServerError::MalformedBody(
            "model catalog configuration unavailable".into(),
        )),
    }
}

/// The catalog's API kind as clients read it; every kind the server knows has a wire name, so a
/// served model never decodes as `Unknown` (which clients refuse to offer).
fn wire_api(api: crate::provider::config::ApiKind) -> ApiKind {
    use crate::provider::config::ApiKind as Catalog;
    match api {
        Catalog::Chat => ApiKind::Chat,
        Catalog::Fim => ApiKind::Fim,
        Catalog::SystemOne => ApiKind::SystemOne,
    }
}

/// Catalog diagnostics never echo supplied configuration, authentication or response bodies.
fn model_catalog_error(error: &ServerError) -> &'static str {
    match error {
        ServerError::Config(_) => "model catalog configuration unavailable",
        ServerError::Model(
            crate::error::ProviderError::Auth(_) | crate::error::ProviderError::MissingApiKey,
        ) => "model authentication unavailable",
        ServerError::NoContextWindow { .. } => "model context window unavailable",
        _ => "model metadata unavailable",
    }
}

/// `GET /v1/sessions/:id/context`: the session's context snapshot.
async fn get_context(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    let parsed = match parse_session_id(id) {
        Ok(parsed) => parsed,
        Err(err) => return error_response(err),
    };
    json_result(state.context(parsed).await)
}

/// `GET /v1/sessions/:id/ledger`: the session ledger, folded from its stored events.
async fn get_ledger(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    let parsed = match parse_session_id(id) {
        Ok(parsed) => parsed,
        Err(err) => return error_response(err),
    };
    json_result(state.ledger(parsed).await)
}

async fn get_skills(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    let parsed = match parse_session_id(id) {
        Ok(id) => id,
        Err(err) => return error_response(err),
    };
    json_result(state.skills(parsed).await)
}

/// `GET /v1/commands`: the registered session commands, then the prompts of the ready MCP
/// servers as `<server>:<prompt>` commands.
async fn list_commands(State(state): State<AppState>) -> Json<CommandsBody> {
    let builtins = state.list_commands().iter().map(|c| ServerCommand {
        name: c.name.into(),
        description: c.description.into(),
        args_hint: c.args_hint.into(),
    });
    let prompts = state.prompt_commands().into_iter().map(|c| ServerCommand {
        name: c.name,
        description: c.description,
        args_hint: c.args_hint,
    });
    Json(CommandsBody {
        commands: builtins.chain(prompts).collect(),
    })
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PostBypassRequest {
    enabled: bool,
}

async fn post_bypass(
    State(state): State<AppState>,
    Path(id): Path<String>,
    body: Result<Json<PostBypassRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let parsed = match parse_session_id(id) {
        Ok(parsed) => parsed,
        Err(err) => return error_response(err),
    };
    let request = match json_body(body) {
        Ok(parsed) => parsed,
        Err(err) => return error_response(err),
    };
    json_result(
        state
            .set_bypass(
                parsed,
                request.enabled,
                crate::bus::runtime::bypass::BypassOrigin::Http,
            )
            .await,
    )
}

/// `POST /v1/sessions/:id/commands` request.
#[derive(Debug, Deserialize)]
pub struct PostCommandRequest {
    pub name: String,
    #[serde(default)]
    pub arguments: String,
}

/// Runs one session command; the outcome is also published as a durable
/// `command.result` on the session stream.
async fn post_command(
    State(state): State<AppState>,
    Path(id): Path<String>,
    body: Result<Json<PostCommandRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let parsed = match parse_session_id(id) {
        Ok(parsed) => parsed,
        Err(err) => return error_response(err),
    };
    let request = match json_body(body) {
        Ok(parsed) => parsed,
        Err(err) => return error_response(err),
    };
    json_result(
        state
            .run_command(parsed, &request.name, &request.arguments)
            .await,
    )
}

/// The server-assigned sender for HTTP-submitted messages: clients can never
/// impersonate another actor by choosing it themselves.
const HTTP_USER_ACTOR_ID: &str = "user:http";

fn parse_session_id(id: String) -> Result<Ulid, ServerError> {
    id.parse().map_err(|_| ServerError::SessionNotFound(id))
}

async fn routable_session_id(state: &AppState, id: String) -> Result<Ulid, ServerError> {
    let id = parse_session_id(id)?;
    state.routable_handle(id).await?;
    Ok(id)
}

fn json_body<T>(
    body: Result<Json<T>, axum::extract::rejection::JsonRejection>,
) -> Result<T, ServerError> {
    body.map(|Json(value)| value)
        .map_err(|rejection| ServerError::MalformedBody(rejection.body_text()))
}

fn json_result<T: Serialize>(result: Result<T, ServerError>) -> Response {
    match result {
        Ok(value) => Json(value).into_response(),
        Err(err) => error_response(err),
    }
}

/// Builds the Command for a posted message with a server-assigned sender.
/// Public so the WS route and integration tests share the exact POST core.
pub fn build_command(session_id: Ulid, request: PostMessageRequest, mode: DeliveryMode) -> Command {
    Command {
        command_id: Ulid::generate(),
        session_id,
        source_actor_id: HTTP_USER_ACTOR_ID.to_string(),
        target_actor_id: request.target_actor_id,
        mode,
        content: {
            let mut content = request.content;
            if let Some(answer) = request.answer {
                content.push(ContentBlock::AskAnswer { answer });
            }
            content
        },
        created_at: SystemTime::now(),
    }
}

pub(crate) fn parse_mode(mode: Option<&str>) -> Result<DeliveryMode, ServerError> {
    match mode.unwrap_or("next-turn") {
        "next-turn" => Ok(DeliveryMode::NextTurn),
        "steer" => Ok(DeliveryMode::Steer),
        "interrupt" => Ok(DeliveryMode::Interrupt),
        other => Err(ServerError::MalformedBody(format!("unknown mode: {other}"))),
    }
}

/// `POST /v1/sessions/:id/messages`: validate the session and the
/// content, sequence `message.received` BEFORE the inbox commit
/// (event-before-action), and ack with the frozen body — never blocking on
/// agent progress. A full inbox reserves the permit back and answers
/// `503 {accepted:false, reason:"inbox_full"}`.
async fn post_message(
    State(state): State<AppState>,
    Path(id): Path<String>,
    body: Result<Json<PostMessageRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let request = match json_body(body) {
        Ok(parsed) => parsed,
        Err(err) => return error_response(err),
    };
    let session_id = match routable_session_id(&state, id).await {
        Ok(parsed) => parsed,
        Err(err) => return error_response(err),
    };
    // Unknown or stopping sessions answer 404/409 before the body is judged.
    let mode = match parse_mode(request.mode.as_deref()) {
        Ok(mode) => mode,
        Err(err) => return error_response(err),
    };
    let command = build_command(session_id, request, mode);
    json_result(state.send(command).await)
}

/// `POST /v1/sessions/:id/permissions/:request_id` body.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerPermissionRequest {
    pub decision: DecisionKind,
    /// What the model reads back on a denial.
    #[serde(default)]
    pub message: Option<String>,
    /// The `call_digest` of the `permission.requested` the answer was given for: another
    /// one is `409 permission_stale`.
    #[serde(default)]
    pub call_digest: Option<String>,
    /// The `turn_id` of that `permission.requested`, checked the same way.
    #[serde(default)]
    pub turn_id: Option<Ulid>,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DecisionKind {
    AllowOnce,
    AllowAlways,
    Reject,
    AllowFolder,
    AllowConfigSession,
    AllowSkillMachine,
    Deny,
    /// "Hold for me": stop the parallel review and keep the card.
    Hold,
}

async fn list_secrets(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    let result = async {
        let id = parse_session_id(id)?;
        state.list_secrets(id).await
    }
    .await;
    json_result(result.map(|secrets| crate::secrets::SecretsBody { secrets }))
}

async fn submit_secret(
    State(state): State<AppState>,
    Path((id, request_id)): Path<(String, String)>,
    body: Result<Json<crate::secrets::SecretSubmission>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let result = async {
        let id = parse_session_id(id)?;
        // The rejection text of a malformed body may quote it: never echo a value back.
        let body = body.map(|Json(value)| value).map_err(|_| {
            ServerError::MalformedBody("expected {value?, name?, ttl?, scope?, decline?}".into())
        })?;
        state.submit_secret(id, &request_id, body).await
    }
    .await;
    json_result(result)
}

async fn revoke_secret(
    State(state): State<AppState>,
    Path((id, name)): Path<(String, String)>,
) -> Response {
    let result = async {
        let id = parse_session_id(id)?;
        state.revoke_secret(id, &name).await
    }
    .await;
    match result {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": format!("no secret named {name}") })),
        )
            .into_response(),
        Err(err) => error_response(err),
    }
}

/// The message a denial carries when the Captain gave none.
const DEFAULT_DENIAL: &str = "the user denied this tool call";

async fn answer_permission(
    State(state): State<AppState>,
    Path((id, request_id)): Path<(String, String)>,
    body: Result<Json<AnswerPermissionRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let session_id = match routable_session_id(&state, id).await {
        Ok(id) => id,
        Err(err) => return error_response(err),
    };
    let Ok(request_id) = request_id.parse::<Ulid>() else {
        return error_response(ServerError::PermissionStale);
    };
    let body = match json_body(body) {
        Ok(body) => body,
        Err(err) => return error_response(err),
    };
    use crate::agent::permissions::PermissionDecision;
    if matches!(body.decision, DecisionKind::Reject | DecisionKind::Deny)
        && body.message.as_ref().is_some_and(|message| {
            message.len() > crate::agent::permissions::REJECT_MESSAGE_MAX_BYTES
        })
    {
        return error_response(ServerError::MalformedBody(
            crate::agent::permissions::REJECT_MESSAGE_LIMIT_ERROR.into(),
        ));
    }
    let decision = match body.decision {
        DecisionKind::Hold => None,
        DecisionKind::AllowOnce => Some(PermissionDecision::AllowOnce),
        DecisionKind::AllowAlways => Some(PermissionDecision::AllowAlways),
        DecisionKind::Reject => Some(PermissionDecision::Reject {
            message: body.message.filter(|m| !m.trim().is_empty()),
        }),
        DecisionKind::AllowFolder => Some(PermissionDecision::AllowFolder),
        DecisionKind::AllowConfigSession => Some(PermissionDecision::AllowConfigSession),
        DecisionKind::AllowSkillMachine => return error_response(ServerError::PermissionStale),
        DecisionKind::Deny => Some(PermissionDecision::Deny {
            message: body
                .message
                .filter(|m| !m.trim().is_empty())
                .unwrap_or_else(|| DEFAULT_DENIAL.to_string()),
        }),
    };
    let answer = match decision {
        Some(decision) => crate::session::CaptainAnswer::Decide(decision),
        None => crate::session::CaptainAnswer::Hold,
    };
    match state
        .answer_permission_bound(
            session_id,
            request_id,
            answer,
            body.call_digest,
            body.turn_id,
        )
        .await
    {
        Ok(crate::session::AnswerOutcome::Accepted) => {
            Json(AcceptedBody { accepted: true }).into_response()
        }
        Ok(crate::session::AnswerOutcome::Held) => {
            Json(json!({"accepted": true, "held": true})).into_response()
        }
        // The review allowed the call before this answer: it already started, and the answer
        // never implies that it was undone.
        Ok(crate::session::AnswerOutcome::AlreadyStarted) => (
            StatusCode::CONFLICT,
            Json(json!({
                "error": "the call already started: the review allowed it once",
                "reason": "permission_already_started",
                "approved_by": "metacognition",
            })),
        )
            .into_response(),
        Err(err) => error_response(err),
    }
}

/// Room above the image cap for whatever framing a client adds; the image itself is judged by
/// `inspect`, which names the real limit in its error.
const UPLOAD_BODY_SLACK: usize = 64 * 1024;

#[derive(Deserialize)]
struct UploadQuery {
    name: Option<String>,
}

/// An attachment failure as a status plus the shared `{error, reason}` body.
fn attachment_error_response(error: crate::session::attachments::AttachmentError) -> Response {
    use crate::session::attachments::AttachmentError as E;
    let (status, reason) = match &error {
        E::UnknownSession | E::Unknown(_) => (StatusCode::NOT_FOUND, "unknown_session"),
        E::TooLarge { .. } => (StatusCode::PAYLOAD_TOO_LARGE, "too_large"),
        E::Unsupported(_) => (StatusCode::UNSUPPORTED_MEDIA_TYPE, "unsupported_type"),
        E::Invalid(_) => (StatusCode::BAD_REQUEST, "invalid_image"),
        E::TooWide { .. } => (StatusCode::BAD_REQUEST, "too_wide"),
        E::Quota(_) => (StatusCode::CONFLICT, "quota"),
        E::Db(_) => (StatusCode::INTERNAL_SERVER_ERROR, "attachments_failed"),
    };
    let reason = if matches!(error, E::Unknown(_)) {
        "unknown_attachment"
    } else {
        reason
    };
    // A store failure carries SQLite or file-system text: logged here, never sent to the client.
    let message = match &error {
        E::Db(detail) => {
            tracing::error!(%detail, "attachment store failed");
            ServerError::AttachmentStore.to_string()
        }
        _ => error.to_string(),
    };
    (status, Json(json!({ "error": message, "reason": reason }))).into_response()
}

fn attachments_unavailable() -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({
            "error": "image attachments are unavailable: the conversation database could not be opened",
            "reason": "attachments_unavailable",
        })),
    )
        .into_response()
}

/// `POST /v1/sessions/{id}/attachments`: the raw bytes of one image. The bearer middleware has
/// already run, so an unauthenticated client never gets its body read.
async fn upload_attachment(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<UploadQuery>,
    body: Result<axum::body::Bytes, axum::extract::rejection::BytesRejection>,
) -> Response {
    let Ok(session) = parse_session_id(id) else {
        return attachment_error_response(
            crate::session::attachments::AttachmentError::UnknownSession,
        );
    };
    let Some(store) = state.attachments() else {
        return attachments_unavailable();
    };
    // An archived conversation refuses uploads exactly as the message route refuses
    // a message, so it cannot stage bytes nothing would ever carry. A stopped
    // conversation still accepts them: its messages answer 409 `resume_required`,
    // and the resume that follows turns it live again with the upload in place.
    if let Err(err) = state.ensure_not_archived(session).await {
        return error_response(err);
    }
    let bytes = match body {
        Ok(bytes) => bytes,
        Err(rejection) if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            return attachment_error_response(
                crate::session::attachments::AttachmentError::TooLarge {
                    size: crate::session::attachments::MAX_IMAGE_BYTES + 1,
                    max: crate::session::attachments::MAX_IMAGE_BYTES,
                },
            );
        }
        Err(rejection) => {
            tracing::warn!(detail = ?rejection.body_text(), "attachment upload body rejected");
            return error_response(ServerError::MalformedBody(
                "the upload body could not be read".into(),
            ));
        }
    };
    let session = session.to_string();
    let stored =
        tokio::task::spawn_blocking(move || store.insert(&session, query.name.as_deref(), &bytes))
            .await;
    match stored {
        Ok(Ok(image)) => Json(image).into_response(),
        Ok(Err(error)) => attachment_error_response(error),
        Err(error) => attachment_error_response(crate::session::attachments::AttachmentError::Db(
            error.to_string(),
        )),
    }
}

/// `GET /v1/sessions/{id}/attachments/{attachment_id}`: the stored bytes. `nosniff` keeps a
/// browser from reinterpreting them; the type is the one detected at upload, never the client's.
async fn get_attachment(
    State(state): State<AppState>,
    Path((id, attachment_id)): Path<(String, String)>,
) -> Response {
    let Ok(session) = parse_session_id(id) else {
        return attachment_error_response(
            crate::session::attachments::AttachmentError::UnknownSession,
        );
    };
    let Some(store) = state.attachments() else {
        return attachments_unavailable();
    };
    let session = session.to_string();
    let loaded = tokio::task::spawn_blocking(move || store.load(&session, &attachment_id)).await;
    match loaded {
        Ok(Ok((image, bytes))) => (
            [
                (axum::http::header::CONTENT_TYPE, image.media_type),
                (
                    axum::http::header::X_CONTENT_TYPE_OPTIONS,
                    "nosniff".to_string(),
                ),
                (
                    axum::http::header::CACHE_CONTROL,
                    "private, max-age=3600".to_string(),
                ),
            ],
            bytes,
        )
            .into_response(),
        Ok(Err(error)) => attachment_error_response(error),
        Err(error) => attachment_error_response(crate::session::attachments::AttachmentError::Db(
            error.to_string(),
        )),
    }
}

async fn stop_session(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    let parsed = match parse_session_id(id) {
        Ok(parsed) => parsed,
        Err(err) => return error_response(err),
    };
    match state.close_session(parsed).await {
        Ok(()) => Json(StopResponse {
            accepted: true,
            actor_state: "stopped".into(),
        })
        .into_response(),
        Err(err) => error_response(err),
    }
}

async fn continue_child(
    State(state): State<AppState>,
    Path((parent, child)): Path<(String, String)>,
    body: Option<Json<serde_json::Value>>,
) -> Response {
    let (Ok(parent_id), Ok(child_id)) = (parent.parse(), child.parse()) else {
        return error_response(ServerError::SessionNotFound(child));
    };
    let token = match body.and_then(|Json(value)| value.get("pause_token").cloned()) {
        Some(value) if !value.is_null() => match serde_json::from_value(value) {
            Ok(token) => Some(token),
            Err(_) => {
                return error_response(ServerError::MalformedBody("invalid pause token".into()));
            }
        },
        _ => None,
    };
    match state
        .continue_child_with_token(parent_id, child_id, token)
        .await
    {
        Ok(()) => Json(AcceptedBody { accepted: true }).into_response(),
        Err(error) => error_response(error),
    }
}

/// The single structured-error funnel: every failure is a typed
/// [`ServerError`] mapped onto a status code + JSON body. The full-inbox
/// rejection carries the FROZEN `{accepted:false, reason:"inbox_full"}`
/// body; every other failure shares `{"error": ...}`.
/// The status of an MCP App failure: the caller's own mistakes are 4xx, the server's
/// failures are 5xx, so a client can tell "fix the request" from "the server is down".
fn mcp_status_code(error: &crate::mcp::McpUiError) -> StatusCode {
    use crate::mcp::McpUiError as E;
    match error {
        E::InvalidRequest(_) | E::InvalidParams { .. } => StatusCode::BAD_REQUEST,
        E::UnknownServer | E::UnknownTool => StatusCode::NOT_FOUND,
        E::Rejected { .. } | E::InvalidResponse { .. } | E::ResponseTooLarge { .. } => {
            StatusCode::BAD_GATEWAY
        }
        E::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
        E::Timeout { .. } => StatusCode::GATEWAY_TIMEOUT,
    }
}

fn mcp_reason(error: &crate::mcp::McpUiError) -> &'static str {
    use crate::mcp::McpUiError as E;
    match error {
        E::InvalidRequest(_) => "mcp_invalid_request",
        E::InvalidParams { .. } => "mcp_invalid_params",
        E::UnknownServer => "mcp_unknown_server",
        E::UnknownTool => "mcp_unknown_tool",
        E::Unavailable => "mcp_unavailable",
        E::Rejected { .. } => "mcp_rejected",
        E::InvalidResponse { .. } => "mcp_invalid_response",
        E::ResponseTooLarge { .. } => "mcp_response_too_large",
        E::Timeout { .. } => "mcp_timeout",
    }
}

pub(crate) fn error_response(err: ServerError) -> Response {
    let status = match &err {
        ServerError::SessionArchived { .. } => StatusCode::FORBIDDEN,
        ServerError::ChildReadOnly => StatusCode::FORBIDDEN,
        ServerError::ShuttingDown => StatusCode::SERVICE_UNAVAILABLE,
        ServerError::SubagentCapacity { .. } => StatusCode::TOO_MANY_REQUESTS,
        ServerError::SubagentSettings(_) => StatusCode::INTERNAL_SERVER_ERROR,
        ServerError::SessionTreeTooDeep { .. } => StatusCode::INTERNAL_SERVER_ERROR,
        ServerError::SessionNotFound(_) => StatusCode::NOT_FOUND,
        ServerError::SessionStopping
        | ServerError::ChildNotParked
        | ServerError::BudgetTopupLimit
        | ServerError::ResumeRequired
        | ServerError::PermissionStale
        | ServerError::SecretStale => StatusCode::CONFLICT,
        ServerError::SecretNotSaved | ServerError::AttachmentStore => {
            StatusCode::INTERNAL_SERVER_ERROR
        }
        ServerError::NonLoopbackBind(_) | ServerError::Bind(_) => StatusCode::INTERNAL_SERVER_ERROR,
        ServerError::InboxFull => StatusCode::SERVICE_UNAVAILABLE,
        ServerError::NonTextContent | ServerError::MalformedBody(_) => StatusCode::BAD_REQUEST,
        ServerError::NoContextWindow { .. } | ServerError::ImpossibleBudget { .. } => {
            StatusCode::UNPROCESSABLE_ENTITY
        }
        ServerError::ModelIdentityChanged { .. } | ServerError::VariantUnavailable { .. } => {
            StatusCode::CONFLICT
        }
        ServerError::UnknownVariant { .. } => StatusCode::UNPROCESSABLE_ENTITY,
        ServerError::UnknownAgent { .. } => StatusCode::BAD_REQUEST,
        ServerError::SavedAgentUnavailable { .. } => StatusCode::CONFLICT,
        ServerError::DefaultVariantUnavailable { .. } => StatusCode::INTERNAL_SERVER_ERROR,
        ServerError::VariantOfferUnknown { .. } => StatusCode::SERVICE_UNAVAILABLE,
        ServerError::SavedResolutionInvalid { .. } => StatusCode::INTERNAL_SERVER_ERROR,
        ServerError::History(_) => StatusCode::INTERNAL_SERVER_ERROR,
        ServerError::Config(_) | ServerError::Model(_) => StatusCode::INTERNAL_SERVER_ERROR,
        ServerError::Mcp(error) => mcp_status_code(error),
    };
    if matches!(err, ServerError::InboxFull) {
        return (
            status,
            Json(json!({ "accepted": false, "reason": "inbox_full" })),
        )
            .into_response();
    }
    if let ServerError::SessionArchived { reason, .. } = &err {
        return (
            status,
            Json(json!({ "error": err.to_string(), "reason": "session_archived", "resume_disabled_reason": reason })),
        ).into_response();
    }
    let reason = match &err {
        ServerError::ResumeRequired => Some("resume_required"),
        ServerError::ChildReadOnly => Some("child_read_only"),
        ServerError::ShuttingDown => Some("shutting_down"),
        ServerError::BudgetTopupLimit => Some("budget_topup_limit"),
        ServerError::SubagentCapacity { .. } => Some("subagent_capacity"),
        ServerError::PermissionStale => Some("permission_stale"),
        ServerError::SecretStale => Some("secret_stale"),
        ServerError::SecretNotSaved => Some("secret_not_saved"),
        ServerError::AttachmentStore => Some("attachments_failed"),
        ServerError::NoContextWindow { .. } => Some("no_context_window"),
        ServerError::SavedAgentUnavailable { .. } => Some("saved_agent_unavailable"),
        ServerError::ImpossibleBudget { .. } => Some("impossible_context_budget"),
        ServerError::ModelIdentityChanged { .. } => Some("model_identity_changed"),
        ServerError::VariantUnavailable { .. } => Some("variant_unavailable"),
        ServerError::VariantOfferUnknown { .. } => Some("variant_offer_unknown"),
        ServerError::UnknownVariant { .. } => Some("unknown_variant"),
        ServerError::Mcp(error) => Some(mcp_reason(error)),
        _ => None,
    };
    if let Some(reason) = reason {
        return (
            status,
            Json(json!({ "error": err.to_string(), "reason": reason })),
        )
            .into_response();
    }
    (status, Json(json!({ "error": err.to_string() }))).into_response()
}

/// SIGTERM delivery for the graceful-shutdown acceptance test: the test
/// process IS the server process, so raising SIGTERM on itself exercises the
/// production `SignalKind::terminate` branch of `shutdown_signal`.
#[doc(hidden)]
pub fn send_test_sigterm() {
    let pid = std::process::id();
    let _ = std::process::Command::new("kill")
        .args(["-s", "TERM", &pid.to_string()])
        .status();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::session::ServerConfig;
    use axum::body::Body;
    use axum::http::StatusCode;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    fn test_state() -> (tempfile::TempDir, AppState) {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = AppState::new(
            ServerConfig {
                bind: "127.0.0.1:0".parse().expect("loopback bind"),
                models_path: None,
                config_dir: dir.path().join("cfg"),
                allow_non_loopback: false,
                bearer_token: None,
                history_db: dir.path().join("history.db"),
                data_dir: dir.path().join("data"),
                rules_roots: Default::default(),
                web: None,
            },
            Arc::new(ClientCache::new()),
        )
        .expect("state over a temp database");
        (dir, state)
    }

    async fn call(
        state: &AppState,
        method: &str,
        uri: &str,
        body: Vec<u8>,
    ) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
        let response = app(state.clone())
            .oneshot(
                axum::http::Request::builder()
                    .method(method)
                    .uri(uri)
                    .body(Body::from(body))
                    .expect("request"),
            )
            .await
            .expect("infallible");
        let (parts, body) = response.into_parts();
        (
            parts.status,
            parts.headers,
            body.collect().await.expect("body").to_bytes().to_vec(),
        )
    }

    // Given a stored session
    // When an image is uploaded and read back, and others are refused
    // Then the row round-trips with nosniff and every refusal has its status and reason
    #[tokio::test]
    async fn attachments_upload_download_and_refusals() {
        let (_dir, state) = test_state();
        let session = Ulid::generate();
        state
            .history()
            .record_session(session, "/w", "m", false)
            .await
            .expect("record");
        let png = crate::session::attachments::fixtures::png(7, 9);

        let uri = format!("/v1/sessions/{session}/attachments?name=dir%2Fshot.jpg");
        let (status, _, body) = call(&state, "POST", &uri, png.clone()).await;
        assert_eq!(status, StatusCode::OK);
        let image: serde_json::Value = serde_json::from_slice(&body).expect("json");
        assert_eq!(image["media_type"], "image/png");
        assert_eq!(image["name"], "shot.jpg");
        assert_eq!(
            (image["width"].as_u64(), image["height"].as_u64()),
            (Some(7), Some(9))
        );
        let id = image["attachment_id"].as_str().expect("id");

        let (status, headers, body) = call(
            &state,
            "GET",
            &format!("/v1/sessions/{session}/attachments/{id}"),
            vec![],
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, png);
        assert_eq!(headers["content-type"], "image/png");
        assert_eq!(headers["x-content-type-options"], "nosniff");

        let other = Ulid::generate();
        let (status, _, _) = call(
            &state,
            "GET",
            &format!("/v1/sessions/{other}/attachments/{id}"),
            vec![],
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let cases: [(String, Vec<u8>, StatusCode, &str); 4] = [
            (
                format!("/v1/sessions/{other}/attachments"),
                png.clone(),
                StatusCode::NOT_FOUND,
                "unknown_session",
            ),
            (
                uri.clone(),
                b"<html><body>not a picture</body></html>".to_vec(),
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "unsupported_type",
            ),
            (
                uri.clone(),
                crate::session::attachments::fixtures::png(9000, 1),
                StatusCode::BAD_REQUEST,
                "too_wide",
            ),
            (
                uri.clone(),
                vec![0; crate::session::attachments::MAX_IMAGE_BYTES + 1],
                StatusCode::PAYLOAD_TOO_LARGE,
                "unsupported_type",
            ),
        ];
        for (uri, body, expected, reason) in cases {
            let (status, _, body) = call(&state, "POST", &uri, body).await;
            assert_eq!(status, expected, "{reason}");
            let value: serde_json::Value = serde_json::from_slice(&body).expect("json error body");
            assert!(value.get("error").is_some());
            if expected != StatusCode::PAYLOAD_TOO_LARGE {
                assert_eq!(value["reason"], reason);
            } else {
                assert_eq!(value["reason"], "too_large");
            }
        }
    }

    // Given an upload whose body stream fails with a distinctive message
    // When the attachment handler reads it
    // Then the client gets a stable 400 message, never the transport's error text
    #[tokio::test]
    async fn unreadable_upload_body_is_a_stable_400() {
        let (_dir, state) = test_state();
        let session = Ulid::generate();
        state
            .history()
            .record_session(session, "/w", "m", false)
            .await
            .expect("record");
        let failing = futures::stream::iter([Err::<axum::body::Bytes, _>(std::io::Error::other(
            "upload-stream-sentinel",
        ))]);
        let response = app(state)
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri(format!("/v1/sessions/{session}/attachments"))
                    .body(Body::from_stream(failing))
                    .expect("request"),
            )
            .await
            .expect("infallible");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        let value: serde_json::Value = serde_json::from_slice(&body).expect("json error body");
        assert_eq!(
            value["error"],
            "malformed request body: the upload body could not be read"
        );
    }

    // Given a session POST with a malformed body
    // When the handler runs
    // Then 400 with the shared {"error": ...} shape (not a panic/plain text)
    #[tokio::test]
    async fn an_attachment_store_failure_is_a_500_without_its_detail() {
        let response = attachment_error_response(crate::session::attachments::AttachmentError::Db(
            "no such table: attachments (/home/me/.local/share/withnav/withnav.db)".into(),
        ));
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let body = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        let body: serde_json::Value = serde_json::from_slice(&body).expect("json");
        assert_eq!(
            body,
            json!({
                "error": "the attachment store failed; see the server log",
                "reason": "attachments_failed",
            })
        );
    }

    /// One value of every [`ServerError`] variant. The `match` has no wildcard, so a new variant
    /// fails to compile here until its wire bytes are pinned below.
    fn every_server_error() -> Vec<ServerError> {
        use crate::mcp::McpUiError as M;
        let all = vec![
            ServerError::SessionArchived {
                session: "s1".into(),
                reason: "moved".into(),
            },
            ServerError::ChildNotParked,
            ServerError::ChildReadOnly,
            ServerError::ShuttingDown,
            ServerError::BudgetTopupLimit,
            ServerError::SubagentCapacity { capacity: 3 },
            ServerError::SubagentSettings("bad".into()),
            ServerError::SessionTreeTooDeep {
                session: "s1".into(),
                max: 8,
            },
            ServerError::Bind(std::io::Error::other("taken")),
            ServerError::SessionNotFound("s1".into()),
            ServerError::InboxFull,
            ServerError::SessionStopping,
            ServerError::ResumeRequired,
            ServerError::PermissionStale,
            ServerError::SecretStale,
            ServerError::SecretNotSaved,
            ServerError::AttachmentStore,
            ServerError::NonTextContent,
            ServerError::NonLoopbackBind("0.0.0.0:1".parse().expect("address")),
            ServerError::Config(crate::error::ConfigError::Invalid("x".into())),
            ServerError::Model(crate::error::ProviderError::MissingApiKey),
            ServerError::MalformedBody("x".into()),
            ServerError::Mcp(M::InvalidRequest("bad")),
            ServerError::Mcp(M::InvalidParams {
                method: "tools/call",
                detail: "d".into(),
            }),
            ServerError::Mcp(M::UnknownServer),
            ServerError::Mcp(M::UnknownTool),
            ServerError::Mcp(M::Unavailable),
            ServerError::Mcp(M::Rejected {
                method: "tools/call",
                detail: "d".into(),
            }),
            ServerError::Mcp(M::InvalidResponse {
                method: "tools/call",
            }),
            ServerError::Mcp(M::ResponseTooLarge { limit_mib: 4 }),
            ServerError::Mcp(M::Timeout {
                method: "tools/call",
            }),
            ServerError::NoContextWindow {
                alias: "a".into(),
                provider: "p".into(),
                model: "m".into(),
                models_path: "/m.json".into(),
            },
            ServerError::ModelIdentityChanged {
                session: "s1".into(),
                alias: "a".into(),
                saved: "p/x".into(),
                current: "p/y".into(),
                models_path: "/m.json".into(),
            },
            ServerError::SavedResolutionInvalid {
                session: "s1".into(),
                reason: "r".into(),
            },
            ServerError::UnknownAgent {
                agent: "x".into(),
                available: "build".into(),
            },
            ServerError::SavedAgentUnavailable {
                session: "s1".into(),
                agent: "x".into(),
                reason: "r".into(),
            },
            ServerError::UnknownVariant {
                alias: "a".into(),
                variant: "v".into(),
                offered: "none".into(),
            },
            ServerError::DefaultVariantUnavailable {
                alias: "a".into(),
                variant: "v".into(),
                models_path: "/m.json".into(),
            },
            ServerError::VariantUnavailable {
                session: "s1".into(),
                alias: "a".into(),
                variant: "v".into(),
                models_path: "/m.json".into(),
            },
            ServerError::VariantOfferUnknown {
                alias: "a".into(),
                variant: "v".into(),
            },
            ServerError::ImpossibleBudget {
                alias: "a".into(),
                reason: "r".into(),
            },
            ServerError::History("h".into()),
        ];
        for error in &all {
            match error {
                ServerError::SessionArchived { .. }
                | ServerError::ChildNotParked
                | ServerError::ChildReadOnly
                | ServerError::ShuttingDown
                | ServerError::BudgetTopupLimit
                | ServerError::SubagentCapacity { .. }
                | ServerError::SubagentSettings(_)
                | ServerError::SessionTreeTooDeep { .. }
                | ServerError::Bind(_)
                | ServerError::SessionNotFound(_)
                | ServerError::InboxFull
                | ServerError::SessionStopping
                | ServerError::ResumeRequired
                | ServerError::PermissionStale
                | ServerError::SecretStale
                | ServerError::SecretNotSaved
                | ServerError::AttachmentStore
                | ServerError::NonTextContent
                | ServerError::NonLoopbackBind(_)
                | ServerError::Config(_)
                | ServerError::Model(_)
                | ServerError::MalformedBody(_)
                | ServerError::Mcp(_)
                | ServerError::NoContextWindow { .. }
                | ServerError::ModelIdentityChanged { .. }
                | ServerError::SavedResolutionInvalid { .. }
                | ServerError::UnknownAgent { .. }
                | ServerError::SavedAgentUnavailable { .. }
                | ServerError::UnknownVariant { .. }
                | ServerError::DefaultVariantUnavailable { .. }
                | ServerError::VariantUnavailable { .. }
                | ServerError::VariantOfferUnknown { .. }
                | ServerError::ImpossibleBudget { .. }
                | ServerError::History(_) => {}
            }
        }
        all
    }

    // Given one value of every server error
    // When each goes through the single error funnel
    // Then its status, content type and body bytes are exactly the ones clients were built on
    #[tokio::test]
    async fn every_server_error_keeps_its_status_and_body_bytes() {
        let mut seen = Vec::new();
        for error in every_server_error() {
            let response = error_response(error);
            let status = response.status().as_u16();
            let content_type = response.headers()["content-type"]
                .to_str()
                .expect("ascii")
                .to_owned();
            let body = response
                .into_body()
                .collect()
                .await
                .expect("body")
                .to_bytes();
            assert_eq!(content_type, "application/json");
            seen.push(format!(
                "{status} {}",
                String::from_utf8(body.to_vec()).expect("utf-8")
            ));
        }
        let expected: &[&str] = &[
            "403 {\"error\":\"session s1 is a read-only archive: moved\",\"reason\":\"session_archived\",\"resume_disabled_reason\":\"moved\"}",
            "409 {\"error\":\"child is not parked on its step budget\"}",
            "403 {\"error\":\"child sessions are read-only to clients\",\"reason\":\"child_read_only\"}",
            "503 {\"error\":\"the WithNav server is shutting down; start a new conversation after it restarts\",\"reason\":\"shutting_down\"}",
            "409 {\"error\":\"top-up limit reached; the Captain can continue it\",\"reason\":\"budget_topup_limit\"}",
            "429 {\"error\":\"subagent capacity reached: 3 children are running; wait for one to finish\",\"reason\":\"subagent_capacity\"}",
            "500 {\"error\":\"subagent settings unavailable: bad\"}",
            "500 {\"error\":\"session s1 has more than 8 ancestors: its conversation tree is corrupt, so its secrets owner is unknown\"}",
            "500 {\"error\":\"server bind error: taken\"}",
            "404 {\"error\":\"session not found: s1\"}",
            "503 {\"accepted\":false,\"reason\":\"inbox_full\"}",
            "409 {\"error\":\"session is stopping; command rejected\"}",
            "409 {\"error\":\"conversation is stopped; resume it first\",\"reason\":\"resume_required\"}",
            "409 {\"error\":\"no such permission request is waiting: it was answered, cancelled or never existed\",\"reason\":\"permission_stale\"}",
            "409 {\"error\":\"no such secret request is waiting: it was answered, cancelled or never existed\",\"reason\":\"secret_stale\"}",
            "500 {\"error\":\"the secret could not be saved; see the server log\",\"reason\":\"secret_not_saved\"}",
            "500 {\"error\":\"the attachment store failed; see the server log\",\"reason\":\"attachments_failed\"}",
            "400 {\"error\":\"message content must be text\"}",
            "500 {\"error\":\"non-loopback bind refused: 0.0.0.0:1 (pass --allow-non-loopback to override)\"}",
            "500 {\"error\":\"invalid models.json: x\"}",
            "500 {\"error\":\"model resolution error: no API key found for provider\"}",
            "400 {\"error\":\"malformed request body: x\"}",
            "400 {\"error\":\"bad\",\"reason\":\"mcp_invalid_request\"}",
            "400 {\"error\":\"MCP server refused the tools/call arguments: d\",\"reason\":\"mcp_invalid_params\"}",
            "404 {\"error\":\"unknown MCP server\",\"reason\":\"mcp_unknown_server\"}",
            "404 {\"error\":\"unknown MCP tool\",\"reason\":\"mcp_unknown_tool\"}",
            "503 {\"error\":\"MCP server is unavailable\",\"reason\":\"mcp_unavailable\"}",
            "502 {\"error\":\"MCP server rejected tools/call: d\",\"reason\":\"mcp_rejected\"}",
            "502 {\"error\":\"invalid MCP tools/call response\",\"reason\":\"mcp_invalid_response\"}",
            "502 {\"error\":\"MCP tool response is larger than 4 MiB\",\"reason\":\"mcp_response_too_large\"}",
            "504 {\"error\":\"MCP tools/call timed out\",\"reason\":\"mcp_timeout\"}",
            "422 {\"error\":\"Chat alias 'a' (provider 'p', model 'm') has no known context window: the provider's model list did not report one. Set \\\"context_window\\\" for it in /m.json, or make the provider reachable and try again.\",\"reason\":\"no_context_window\"}",
            "409 {\"error\":\"Session s1 was started on p/x and alias 'a' now maps to p/y. A conversation never moves to another model on its own: point 'a' back at the saved model in /m.json, or start a new session.\",\"reason\":\"model_identity_changed\"}",
            "500 {\"error\":\"Session s1 has an unreadable saved model resolution (r); it cannot be resumed until the sessions.model_resolution column of that row is fixed or cleared.\"}",
            "400 {\"error\":\"unknown agent 'x': the primary agents are build\"}",
            "409 {\"error\":\"Session s1 runs as agent 'x', which is not available (r); add the agent back or fix its file to resume it. The conversation is kept as it is.\",\"reason\":\"saved_agent_unavailable\"}",
            "422 {\"error\":\"model alias 'a' has no variant 'v'; none\",\"reason\":\"unknown_variant\"}",
            "500 {\"error\":\"alias 'a' has default_variant 'v', which it does not offer now (a generated variant comes from the provider's reported effort tiers). Fix `default_variant` for 'a' in /m.json, or name a variant when creating the session.\"}",
            "409 {\"error\":\"Session s1 runs with variant 'v', but alias 'a' no longer offers it. A conversation never changes variant on its own: add the variant back to 'a' in /m.json (or make the provider report that effort tier again), or start a new session.\",\"reason\":\"variant_unavailable\"}",
            "503 {\"error\":\"cannot confirm that alias 'a' offers variant 'v': its list of variants comes from the provider's model list, which is not available and has no earlier copy. Try again when the provider is reachable.\",\"reason\":\"variant_offer_unknown\"}",
            "422 {\"error\":\"Chat alias 'a' cannot be used: r\",\"reason\":\"impossible_context_budget\"}",
            "500 {\"error\":\"history store error: h\"}",
        ];
        assert_eq!(seen, expected);
    }

    #[tokio::test]
    async fn malformed_create_body_is_a_structured_400() {
        let (_dir, state) = test_state();
        let response = app(state)
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1/sessions")
                    .header("content-type", "application/json")
                    .body(Body::from("{not json"))
                    .expect("request"),
            )
            .await
            .expect("infallible");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        let value: serde_json::Value = serde_json::from_slice(&body).expect("json body");
        assert!(
            value.get("error").is_some(),
            "structured 404/400 shape: {value}"
        );
    }
}
