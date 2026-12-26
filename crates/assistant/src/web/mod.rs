//! The owner's web host on the engine: the embedded web app and the `/api/v1/` routes.
//!
//! Every route belongs to one class, and the router is built from [`ROUTES`] alone, so a route
//! without a class is not mounted and answers `404 not_found` like any unknown path:
//!
//! - **Public**: no credential, a request budget per client address.
//! - **Read**: the paired browser cookie or the service's bearer token; `GET` only.
//! - **Owner**: the paired browser cookie only (a bearer gets `403 owner_only`); every non-`GET`
//!   also needs `X-Assistant-Request: 1` (`403 csrf`) and an `Origin` equal to an allowed origin
//!   (`403 origin`), a missing `Origin` included.
//! - **OwnerAct**: a `GET` that does more than read (it calls something outside, starts a program or
//!   stores what it found). As Owner, and it needs `X-Assistant-Request: 1` too (`403 csrf`): another
//!   website can make a browser send a plain `GET`, never one with that header.
//! - **Source**: the home's webhook source token alone (never the bearer or the cookie), its own
//!   request budget per client address; served only on a loopback listener without a public
//!   origin ([`events`]).
//!
//! Pairing codes are minted by the local `bosco pair` command and, for a browser already
//! paired, by the Owner route of [`devices`]; nothing unpaired can obtain one. A browser can also
//! sign in with the owner's e-mail and password, or at the owner's identity provider, once the owner
//! turned that on ([`sign_in`]).
//!
//! The owner can turn authentication off, from the file or the command line only: whoever reaches
//! the address then passes for the paired browser, and every route answers only under this host's
//! own names ([`no_authentication`]). The other checks above stay.

mod acp;
mod admin;
mod agent_asks;
mod apps;
mod auto_tasks;
mod backups;
mod browser;
mod cancel;
mod conversation_attachments;
mod conversation_search;
pub(crate) mod conversations;
pub(crate) use conversations::KEEP_FREE;
mod devices;
mod displays;
mod events;
mod extensions;
mod handlers;
mod known;
mod limit;
mod mcp;
pub(crate) use mcp::changes_loading;
mod mcp_install;
mod missions;
pub mod no_authentication;
mod page;
mod pause;
mod persona_definition;
mod persona_lifecycle;
mod persona_memory;
mod problem;
mod restart;
mod retire;
mod rights;
mod rollback;
mod serve;
mod settings;
mod sign_in;
mod simulation;
mod telegram;
mod timers;
mod update;
mod webhook;

use conversation_attachments::ConfirmedFolders;
pub use conversations::{ConversationLimits, Conversations};
pub use serve::serve;

use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use assistant_engine::Engine;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, header};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::{MethodRouter, delete, get, patch, post, put};
use axum::{Router, middleware::from_fn_with_state};
use withnav_harness::session::attachments::MAX_IMAGE_BYTES;

use crate::auth;
use crate::persona_files::MAX_FILE_BYTES;
use crate::public_access::{self, Client, Network, PublicAccess};

/// The credential a route accepts and the checks it adds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Class {
    Public,
    Read,
    Owner,
    /// A `GET` that acts: declare it so, never as [`Class::Read`] or [`Class::Owner`].
    OwnerAct,
    Source,
}

/// One mounted route: method, axum path and class.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Route {
    pub method: &'static str,
    pub path: &'static str,
    pub class: Class,
}

const fn route(method: &'static str, path: &'static str, class: Class) -> Route {
    Route {
        method,
        path,
        class,
    }
}

const CONVERSATIONS: &str = "/api/v1/personas/{persona}/conversations";
const CONVERSATION: &str = "/api/v1/personas/{persona}/conversations/{id}";
const MESSAGES: &str = "/api/v1/personas/{persona}/conversations/{id}/messages";
const ATTACHMENTS: &str = "/api/v1/personas/{persona}/conversations/{id}/attachments";
const ATTACHMENT: &str = "/api/v1/personas/{persona}/conversations/{id}/attachments/{attachment}";
const FILES: &str = "/api/v1/personas/{persona}/conversations/{id}/files";
const PERSONA_FILES: &str = "/api/v1/personas/{persona}/files";
const SEARCH: &str = "/api/v1/conversations/search";
const STOP: &str = "/api/v1/personas/{persona}/conversations/{id}/stop";
const MODEL: &str = "/api/v1/personas/{persona}/conversations/{id}/model";
const PERMISSION: &str = "/api/v1/personas/{persona}/conversations/{id}/permissions/{request_id}";
const EVENTS: &str = "/api/v1/personas/{persona}/conversations/{id}/events";
const SKILLS: &str = "/api/v1/personas/{persona}/conversations/{id}/skills";
const CONTEXT: &str = "/api/v1/personas/{persona}/conversations/{id}/context";
const WORKFLOW_TOOLS: &str = "/api/v1/personas/{persona}/workflow-tools";
const DEFINITION: &str = "/api/v1/personas/{persona}/definition";
const PERSONA_PAUSE: &str = "/api/v1/personas/{persona}/pause";
const PERSONA_RESUME: &str = "/api/v1/personas/{persona}/resume";
const PERSONA_DELETION: &str = "/api/v1/personas/{persona}/deletion";
const PERSONA_RESTORE: &str = "/api/v1/personas/{persona}/restore";
const PERSONA_CHANGES: &str = "/api/v1/persona-changes";
const PERSONA_UPDATES: &str = "/api/v1/persona-updates";
const PERSONA_UPDATE: &str = "/api/v1/personas/{persona}/update";
const MEMORY: &str = "/api/v1/personas/{persona}/memory";
const FACT: &str = "/api/v1/personas/{persona}/memory/{id}";
const KNOWN: &str = "/api/v1/memory";
const KNOWN_ENTRY: &str = "/api/v1/memory/{id}";
const LESSONS: &str = "/api/v1/personas/{persona}/conversations/{id}/lessons";
const ADMIN_MEMORY: &str = "/api/v1/admin/memory";
const WORKFLOW_PAUSE: &str = "/api/v1/workflows/{id}/pause";
const WORKFLOW_RESUME: &str = "/api/v1/workflows/{id}/resume";
const WORKFLOW_RETIREMENT: &str = "/api/v1/workflows/{id}/retirement";
const WORKFLOW_RETIRE: &str = "/api/v1/workflows/{id}/retire";
const WORKFLOW_RESTORE: &str = "/api/v1/workflows/{id}/restore";
const WORKFLOW_RUN: &str = "/api/v1/workflows/{id}/run";
const RUN_CANCELLATION: &str = "/api/v1/runs/{id}/cancellation";
const RUN_CANCEL: &str = "/api/v1/runs/{id}/cancel";
const WORKFLOW_VERSIONS: &str = "/api/v1/workflows/{id}/versions";
const WORKFLOW_ROLLBACK: &str = "/api/v1/workflows/{id}/rollback";
const ADMIN: &str = "/api/v1/admin";
const ADMIN_CATALOGUE: &str = "/api/v1/admin/catalogue";
const ADMIN_ASSIGNMENTS: &str = "/api/v1/admin/assignments";
const ADMIN_KEY: &str = "/api/v1/admin/providers/{id}/key";
const ADMIN_KEY_CLEAR: &str = "/api/v1/admin/providers/{id}/key/clear";
const ADMIN_SECRETS: &str = "/api/v1/admin/secrets";
const ADMIN_SECRET: &str = "/api/v1/admin/secrets/{name}";
const ADMIN_SETTINGS: &str = "/api/v1/admin/settings";
const ADMIN_BACKUPS: &str = "/api/v1/admin/backups";
const ADMIN_BACKUP: &str = "/api/v1/admin/backups/{name}";
const ADMIN_DEVICES: &str = "/api/v1/admin/devices";
const ADMIN_DEVICE: &str = "/api/v1/admin/devices/{id}";
const ADMIN_DEVICE_LINKS: &str = "/api/v1/admin/devices/links";
const ADMIN_DEVICE_LINK: &str = "/api/v1/admin/devices/links/{id}";
const ADMIN_DEVICES_OTHERS: &str = "/api/v1/admin/devices/disconnect-others";
const PAIR_EXCHANGE: &str = "/api/v1/pair/exchange";
const SIGN_IN: &str = "/api/v1/sign-in";
const SIGN_IN_PASSWORD: &str = "/api/v1/sign-in/password";
const SIGN_IN_OIDC: &str = "/api/v1/sign-in/oidc";
const SIGN_IN_OIDC_CALLBACK: &str = "/api/v1/sign-in/oidc/callback";
const ADMIN_SIGN_IN: &str = "/api/v1/admin/sign-in";
const ADMIN_PASSWORD: &str = "/api/v1/admin/sign-in/password";
const ADMIN_PASSWORD_OFF: &str = "/api/v1/admin/sign-in/password/off";
const ADMIN_OIDC: &str = "/api/v1/admin/sign-in/oidc";
const ADMIN_OIDC_CHECK: &str = "/api/v1/admin/sign-in/oidc/check";
const ADMIN_OIDC_LINK: &str = "/api/v1/admin/sign-in/oidc/link";
const ADMIN_OIDC_OFF: &str = "/api/v1/admin/sign-in/oidc/off";
const ADMIN_CONVERSATIONS: &str = "/api/v1/admin/conversations";
const ADMIN_PUBLIC_ACCESS: &str = "/api/v1/admin/public-access";
const ADMIN_RESTART: &str = "/api/v1/admin/restart";
const ADMIN_TIMEZONE: &str = "/api/v1/admin/timezone";
const ADMIN_RETENTION: &str = "/api/v1/admin/retention";
const ADMIN_RETENTION_RESUME: &str = "/api/v1/admin/retention/resume";
const ADMIN_ACP: &str = "/api/v1/admin/acp-agents";
const ADMIN_ACP_AGENT: &str = "/api/v1/admin/acp-agents/{id}";
const ADMIN_ACP_TEST: &str = "/api/v1/admin/acp-agents-test";
const ADMIN_MCP: &str = "/api/v1/admin/mcp";
const ADMIN_MCP_SERVER: &str = "/api/v1/admin/mcp/{id}";
const ADMIN_MCP_TEST: &str = "/api/v1/admin/mcp-test";
const ADMIN_MCP_INSTALL: &str = "/api/v1/admin/mcp-install";
const ADMIN_TELEGRAM: &str = "/api/v1/admin/telegram";
const ADMIN_TELEGRAM_TOKEN: &str = "/api/v1/admin/telegram/token";
const ADMIN_TELEGRAM_TEST: &str = "/api/v1/admin/telegram/test";
const ADMIN_TELEGRAM_DETECT: &str = "/api/v1/admin/telegram/detect";
const ADMIN_DISCOVER: &str = "/api/v1/admin/providers/{id}/models";
const ADMIN_PRESETS: &str = "/api/v1/admin/presets";
const ADMIN_SUGGESTION: &str = "/api/v1/admin/models/{alias}/capability-suggestion";
const ADMIN_REPLACE_PREVIEW: &str = "/api/v1/admin/models/{alias}/replace-preview";
const ADMIN_REPLACE: &str = "/api/v1/admin/models/{alias}/replace";
const ADMIN_REPLACE_UNDO: &str = "/api/v1/admin/models/replace/{token}/undo";
const ADMIN_DECISION_TEST: &str = "/api/v1/admin/models/{alias}/decision-test";
const ADMIN_TEST: &str = "/api/v1/admin/providers/{id}/test";
const ADMIN_USAGE: &str = "/api/v1/admin/models/usage";
const ADMIN_UPDATE: &str = "/api/v1/admin/update";
const ADMIN_UPDATE_INSTALL: &str = "/api/v1/admin/update/install";
const ADMIN_UPDATE_STATUS: &str = "/api/v1/admin/update/status";
const RIGHTS: &str = "/api/v1/admin/rights";
const RIGHTS_RULE: &str = "/api/v1/admin/rights/rules/{id}";
const RIGHTS_EXTENSION: &str = "/api/v1/admin/rights/extensions/{id}";
const RIGHTS_WITHDRAW: &str = "/api/v1/admin/rights/workflows/{id}/withdraw";
const AUTO_TASKS: &str = "/api/v1/auto-tasks";
const DISPLAYS: &str = "/api/v1/displays";
const DISPLAY_OFFER: &str = "/api/v1/displays/offer";
const DISPLAY: &str = "/api/v1/displays/{id}";
const DISPLAY_REFRESH: &str = "/api/v1/displays/{id}/refresh";
const CARD_PREVIEW: &str = "/api/v1/cards/{id}/preview";
const CARD_TEST_CASES: &str = "/api/v1/cards/{id}/test-cases";
const APPS: &str = "/api/v1/apps";
const APPS_BADGES: &str = "/api/v1/apps/badges";
const APPS_SEEN: &str = "/api/v1/apps/seen";
const CARD_EXTENSION: &str = "/api/v1/cards/{id}/extension";
const EXTENSIONS: &str = "/api/v1/extensions";
const EXTENSION: &str = "/api/v1/extensions/{id}";
const EXTENSION_VIEW: &str = "/api/v1/extensions/{id}/view";
const EXTENSION_PRESS: &str = "/api/v1/extensions/{id}/press";
const EXTENSION_RETRY: &str = "/api/v1/extensions/{id}/retry";
const EXTENSION_MEETING: &str = "/api/v1/extensions/{id}/meeting";
const EXTENSION_MESSAGES: &str = "/api/v1/extensions/{id}/messages";
const EXTENSION_BACK: &str = "/api/v1/extensions/{id}/back";
const EXTENSION_REMOVAL: &str = "/api/v1/extensions/{id}/removal";
const EXTENSION_EXPORT: &str = "/api/v1/extensions/{id}/export";
const EXTENSION_TABLE: &str = "/api/v1/extensions/{id}/export/{table}";
const ASIDE: &str = "/api/v1/extensions-aside";
const ASIDE_EXPORT: &str = "/api/v1/extensions-aside/{folder}/export";
const ASIDE_TABLE: &str = "/api/v1/extensions-aside/{folder}/export/{table}";
const ASIDE_ERASE: &str = "/api/v1/extensions-aside/{folder}/erase";
const ASIDE_RESTORE: &str = "/api/v1/extensions-aside/{folder}/restore";
const EXTENSION_FILES: &str = "/api/v1/extension-files";
const EXTENSION_MEDIA: &str = "/api/v1/extension-media/{key}";
const EXTENSION_PAGE_OPEN: &str = "/api/v1/extensions/{id}/page";
const EXTENSION_PAGE: &str = "/api/v1/extension-page/{token}";

/// Every route the host mounts. Nothing else is reachable.
pub const ROUTES: &[Route] = &[
    route("GET", "/", Class::Public),
    route("GET", "/assets/{*path}", Class::Public),
    route("GET", "/api/v1/health", Class::Public),
    route("GET", "/api/v1/health/detail", Class::Read),
    route("POST", PAIR_EXCHANGE, Class::Public),
    route("GET", SIGN_IN, Class::Public),
    route("POST", SIGN_IN_PASSWORD, Class::Public),
    route("POST", SIGN_IN_OIDC, Class::Public),
    route("GET", SIGN_IN_OIDC_CALLBACK, Class::Public),
    route("GET", "/api/v1/session", Class::Read),
    route("POST", "/api/v1/logout", Class::Owner),
    route("GET", "/api/v1/tasks", Class::Read),
    route("POST", "/api/v1/tasks", Class::Owner),
    route("GET", "/api/v1/tasks/{id}", Class::Read),
    route("GET", AUTO_TASKS, Class::Read),
    route("PATCH", "/api/v1/tasks/{id}", Class::Owner),
    route("POST", "/api/v1/tasks/{id}/done", Class::Owner),
    route("POST", "/api/v1/tasks/{id}/start", Class::Owner),
    route("POST", "/api/v1/tasks/{id}/relaunch", Class::Owner),
    route("POST", "/api/v1/tasks/{id}/stop", Class::Owner),
    route("GET", "/api/v1/agent-asks", Class::Read),
    route("POST", "/api/v1/agent-asks/{id}/answer", Class::Owner),
    route("GET", "/api/v1/cards", Class::Read),
    route("GET", "/api/v1/cards/{id}", Class::Read),
    route("POST", "/api/v1/cards/{id}/answer", Class::Owner),
    route("POST", CARD_PREVIEW, Class::Owner),
    route("POST", CARD_TEST_CASES, Class::Owner),
    route("POST", "/api/v1/demo/invoices", Class::Owner),
    route("GET", "/api/v1/timers", Class::Read),
    route("POST", "/api/v1/timers", Class::Owner),
    route("POST", "/api/v1/timers/{id}/cancel", Class::Owner),
    route("GET", "/api/v1/notices", Class::Read),
    route("POST", "/api/v1/notices/{id}/ack", Class::Owner),
    route("GET", "/api/v1/missions", Class::Read),
    route("POST", "/api/v1/missions", Class::Owner),
    route("POST", "/api/v1/missions/{id}/stop", Class::Owner),
    route("GET", DISPLAYS, Class::Read),
    route("POST", DISPLAYS, Class::Owner),
    route("GET", DISPLAY_OFFER, Class::Owner),
    route("PATCH", DISPLAY, Class::Owner),
    route("DELETE", DISPLAY, Class::Owner),
    route("POST", DISPLAY_REFRESH, Class::Owner),
    route("GET", "/api/v1/workflows", Class::Read),
    route("GET", "/api/v1/workflows/{id}", Class::Read),
    route("GET", "/api/v1/workflows/{id}/definition", Class::Owner),
    route("GET", WORKFLOW_PAUSE, Class::Owner),
    route("POST", WORKFLOW_PAUSE, Class::Owner),
    route("POST", WORKFLOW_RESUME, Class::Owner),
    route("GET", WORKFLOW_RETIREMENT, Class::Owner),
    route("POST", WORKFLOW_RETIRE, Class::Owner),
    route("POST", WORKFLOW_RESTORE, Class::Owner),
    route("POST", WORKFLOW_RUN, Class::Owner),
    route("GET", WORKFLOW_VERSIONS, Class::Read),
    route("GET", ADMIN, Class::Read),
    route("POST", ADMIN_CATALOGUE, Class::Owner),
    route("POST", ADMIN_ASSIGNMENTS, Class::Owner),
    route("POST", ADMIN_KEY, Class::Owner),
    route("POST", ADMIN_KEY_CLEAR, Class::Owner),
    route("GET", ADMIN_RESTART, Class::Owner),
    route("POST", ADMIN_RESTART, Class::Owner),
    route("DELETE", ADMIN_RESTART, Class::Owner),
    route("GET", ADMIN_SECRETS, Class::Owner),
    route("PUT", ADMIN_SECRET, Class::Owner),
    route("DELETE", ADMIN_SECRET, Class::Owner),
    route("GET", ADMIN_SETTINGS, Class::Owner),
    route("PUT", ADMIN_SETTINGS, Class::Owner),
    route("GET", ADMIN_BACKUPS, Class::Owner),
    route("POST", ADMIN_BACKUPS, Class::Owner),
    route("PUT", ADMIN_BACKUPS, Class::Owner),
    route("DELETE", ADMIN_BACKUP, Class::Owner),
    route("GET", ADMIN_DEVICES, Class::Owner),
    route("DELETE", ADMIN_DEVICE, Class::Owner),
    route("POST", ADMIN_DEVICE_LINKS, Class::Owner),
    route("DELETE", ADMIN_DEVICE_LINK, Class::Owner),
    route("POST", ADMIN_DEVICES_OTHERS, Class::Owner),
    route("GET", ADMIN_SIGN_IN, Class::Owner),
    route("PUT", ADMIN_PASSWORD, Class::Owner),
    route("POST", ADMIN_PASSWORD_OFF, Class::Owner),
    route("PUT", ADMIN_OIDC, Class::Owner),
    route("POST", ADMIN_OIDC_CHECK, Class::Owner),
    route("POST", ADMIN_OIDC_LINK, Class::Owner),
    route("POST", ADMIN_OIDC_OFF, Class::Owner),
    route("GET", ADMIN_CONVERSATIONS, Class::Owner),
    route("PUT", ADMIN_CONVERSATIONS, Class::Owner),
    route("GET", ADMIN_PUBLIC_ACCESS, Class::Owner),
    route("PUT", ADMIN_PUBLIC_ACCESS, Class::Owner),
    route("GET", ADMIN_TIMEZONE, Class::Owner),
    route("PUT", ADMIN_TIMEZONE, Class::Owner),
    route("GET", ADMIN_RETENTION, Class::Owner),
    route("PUT", ADMIN_RETENTION, Class::Owner),
    route("POST", ADMIN_RETENTION_RESUME, Class::Owner),
    route("GET", ADMIN_ACP, Class::Owner),
    route("POST", ADMIN_ACP, Class::Owner),
    route("POST", ADMIN_ACP_TEST, Class::Owner),
    route("PUT", ADMIN_ACP_AGENT, Class::Owner),
    route("PATCH", ADMIN_ACP_AGENT, Class::Owner),
    route("DELETE", ADMIN_ACP_AGENT, Class::Owner),
    route("GET", ADMIN_MCP, Class::Owner),
    route("POST", ADMIN_MCP, Class::Owner),
    route("POST", ADMIN_MCP_TEST, Class::Owner),
    route("POST", ADMIN_MCP_INSTALL, Class::Owner),
    route("PUT", ADMIN_MCP_SERVER, Class::Owner),
    route("PATCH", ADMIN_MCP_SERVER, Class::Owner),
    route("DELETE", ADMIN_MCP_SERVER, Class::Owner),
    route("GET", ADMIN_TELEGRAM, Class::Owner),
    route("PUT", ADMIN_TELEGRAM, Class::Owner),
    route("PUT", ADMIN_TELEGRAM_TOKEN, Class::Owner),
    route("DELETE", ADMIN_TELEGRAM_TOKEN, Class::Owner),
    route("POST", ADMIN_TELEGRAM_TEST, Class::Owner),
    route("POST", ADMIN_TELEGRAM_DETECT, Class::Owner),
    route("GET", ADMIN_DISCOVER, Class::OwnerAct),
    route("GET", ADMIN_PRESETS, Class::Owner),
    route("POST", ADMIN_SUGGESTION, Class::Owner),
    route("POST", ADMIN_REPLACE_PREVIEW, Class::Owner),
    route("POST", ADMIN_REPLACE, Class::Owner),
    route("POST", ADMIN_DECISION_TEST, Class::Owner),
    route("POST", ADMIN_REPLACE_UNDO, Class::Owner),
    route("POST", ADMIN_TEST, Class::Owner),
    route("GET", ADMIN_USAGE, Class::Read),
    route("GET", ADMIN_UPDATE, Class::OwnerAct),
    route("POST", ADMIN_UPDATE_INSTALL, Class::Owner),
    route("GET", ADMIN_UPDATE_STATUS, Class::Owner),
    route("POST", WORKFLOW_ROLLBACK, Class::Owner),
    route("GET", RIGHTS, Class::Owner),
    route("DELETE", RIGHTS_RULE, Class::Owner),
    route("DELETE", RIGHTS_EXTENSION, Class::Owner),
    route("POST", RIGHTS_WITHDRAW, Class::Owner),
    route("GET", "/api/v1/runs", Class::Read),
    route("GET", "/api/v1/runs/{id}", Class::Read),
    route("GET", RUN_CANCELLATION, Class::Owner),
    route("POST", RUN_CANCEL, Class::Owner),
    route("POST", "/api/v1/events", Class::Source),
    route("GET", "/api/v1/outages", Class::Read),
    route("GET", "/api/v1/sources", Class::Read),
    route("POST", "/api/v1/sources/{id}/stop", Class::Owner),
    route("GET", "/api/v1/sources/webhook", Class::Read),
    route("POST", "/api/v1/sources/webhook", Class::Owner),
    route("POST", "/api/v1/sources/webhook/stop", Class::Owner),
    route("GET", APPS, Class::Owner),
    route("PUT", APPS, Class::Owner),
    route("GET", APPS_BADGES, Class::Owner),
    route("POST", APPS_SEEN, Class::Owner),
    route("GET", CARD_EXTENSION, Class::Owner),
    route("GET", EXTENSIONS, Class::Owner),
    route("GET", EXTENSION, Class::Owner),
    route("POST", EXTENSION_VIEW, Class::Owner),
    route("POST", EXTENSION_PRESS, Class::Owner),
    route("POST", EXTENSION_RETRY, Class::Owner),
    route("POST", EXTENSION_MEETING, Class::Owner),
    route("POST", EXTENSION_MESSAGES, Class::Owner),
    route("POST", EXTENSION_BACK, Class::Owner),
    route("POST", EXTENSION_REMOVAL, Class::Owner),
    route("GET", EXTENSION_EXPORT, Class::Owner),
    route("GET", EXTENSION_TABLE, Class::Owner),
    route("GET", ASIDE, Class::Owner),
    route("GET", ASIDE_EXPORT, Class::Owner),
    route("GET", ASIDE_TABLE, Class::Owner),
    route("POST", ASIDE_ERASE, Class::Owner),
    route("POST", ASIDE_RESTORE, Class::Owner),
    route("POST", EXTENSION_FILES, Class::Owner),
    route("GET", EXTENSION_MEDIA, Class::Owner),
    route("POST", EXTENSION_PAGE_OPEN, Class::Owner),
    route("GET", EXTENSION_PAGE, Class::Owner),
    route("GET", "/api/v1/personas", Class::Read),
    route("GET", "/api/v1/personas/{persona}/tools", Class::Read),
    route("GET", WORKFLOW_TOOLS, Class::Owner),
    route("GET", "/api/v1/personas/{persona}/models", Class::Read),
    route("GET", DEFINITION, Class::OwnerAct),
    route("PUT", DEFINITION, Class::Owner),
    route("POST", PERSONA_PAUSE, Class::Owner),
    route("POST", PERSONA_RESUME, Class::Owner),
    route("GET", PERSONA_DELETION, Class::Owner),
    route("POST", PERSONA_DELETION, Class::Owner),
    route("DELETE", PERSONA_DELETION, Class::Owner),
    route("POST", PERSONA_RESTORE, Class::Owner),
    route("GET", PERSONA_CHANGES, Class::Owner),
    route("GET", PERSONA_UPDATES, Class::Owner),
    route("POST", PERSONA_UPDATE, Class::Owner),
    route("GET", MEMORY, Class::Owner),
    route("POST", MEMORY, Class::Owner),
    route("DELETE", FACT, Class::Owner),
    route("GET", KNOWN, Class::Owner),
    route("POST", KNOWN, Class::Owner),
    route("PUT", KNOWN_ENTRY, Class::Owner),
    route("DELETE", KNOWN_ENTRY, Class::Owner),
    route("GET", LESSONS, Class::Owner),
    route("PUT", ADMIN_MEMORY, Class::Owner),
    route("GET", PERSONA_FILES, Class::Owner),
    route("GET", SEARCH, Class::Owner),
    route("GET", CONVERSATIONS, Class::Read),
    route("POST", CONVERSATIONS, Class::Owner),
    route("GET", CONVERSATION, Class::Read),
    route("DELETE", CONVERSATION, Class::Owner),
    route("POST", MESSAGES, Class::Owner),
    route("POST", ATTACHMENTS, Class::Owner),
    route("GET", ATTACHMENT, Class::Owner),
    route("POST", FILES, Class::Owner),
    route("DELETE", FILES, Class::Owner),
    route("POST", STOP, Class::Owner),
    route("POST", MODEL, Class::Owner),
    route("POST", PERMISSION, Class::Owner),
    route("GET", EVENTS, Class::Read),
    route("GET", SKILLS, Class::Read),
    route("GET", CONTEXT, Class::Read),
];

/// Requests a client address may make per [`PUBLIC_WINDOW`] in each group of [`PublicLimits`].
pub const PUBLIC_BUDGET: u32 = 120;
pub const PUBLIC_WINDOW: Duration = Duration::from_secs(60);

/// Where the host listens and the origin browsers reach it at.
#[derive(Clone, Debug)]
pub struct HostConfig {
    pub listen: SocketAddr,
    /// The public origin behind a trusted HTTPS proxy (`https://bosco.example`). Without
    /// it, the allowed origin is derived from the listen address.
    pub public_origin: Option<String>,
}

impl HostConfig {
    /// The origins a browser mutation may come from: the public origin alone when set, else
    /// `http://<listen>`, plus `http://localhost:<port>` for a loopback address.
    pub fn allowed_origins(&self) -> Vec<String> {
        if let Some(origin) = &self.public_origin {
            return vec![origin.trim_end_matches('/').to_owned()];
        }
        direct_origins(self.listen)
    }

    /// Session cookies carry `Secure` when browsers reach the host over HTTPS.
    pub fn secure_cookies(&self) -> bool {
        self.public_origin
            .as_deref()
            .is_some_and(|origin| origin.starts_with("https://"))
    }
}

/// The origins of a page opened at the listen address itself.
fn direct_origins(listen: SocketAddr) -> Vec<String> {
    let mut origins = vec![format!("http://{listen}")];
    if listen.ip().is_loopback() {
        origins.push(format!("http://localhost:{}", listen.port()));
    }
    origins
}

/// How browsers reach this host, and what the command line fixed of it.
#[derive(Clone)]
struct Access {
    listen: SocketAddr,
    running: PublicAccess,
    flags: PublicAccess,
}

/// The request budgets of the public routes. Those a stranger has a reason to repeat are apart:
/// behind one proxy he may share the owner's address, and his tries at the password must leave
/// the owner the page and the link, the way in that always works.
struct PublicLimits {
    link: limit::RateLimit,
    password: limit::RateLimit,
    oidc: limit::RateLimit,
    others: limit::RateLimit,
}

impl PublicLimits {
    fn new(budget: u32, window: Duration) -> Self {
        let limit = || limit::RateLimit::new(budget, window);
        Self {
            link: limit(),
            password: limit(),
            oidc: limit(),
            others: limit(),
        }
    }

    fn of(&self, path: &str) -> &limit::RateLimit {
        match path {
            PAIR_EXCHANGE => &self.link,
            SIGN_IN_PASSWORD => &self.password,
            SIGN_IN_OIDC | SIGN_IN_OIDC_CALLBACK => &self.oidc,
            _ => &self.others,
        }
    }
}

/// What every route shares.
#[derive(Clone)]
pub struct HostState {
    engine: Engine,
    browser_db: PathBuf,
    /// Under this many free bytes, an internal error is one of a full disk.
    full_below: u64,
    /// Told each time this host revokes a browser session, so open event streams check theirs.
    /// Sent where the revocation is written, not by the handler: a caller that hangs up drops it.
    revocations: Arc<tokio::sync::watch::Sender<()>>,
    /// The assistant's configuration directory: diagnostics read it and the owner's named secrets
    /// live there.
    config_dir: Option<PathBuf>,
    data_dir: Option<PathBuf>,
    /// The home's directories, which a backup from the owner's page copies.
    dirs: Option<Arc<crate::AssistantDirs>>,
    /// The nightly backups of `dirs`, under the same permit as those of the page.
    auto_backups: Option<Arc<crate::auto_backup::AutoBackups>>,
    /// One backup is written or deleted at a time.
    backups_busy: Arc<tokio::sync::Semaphore>,
    token: Arc<str>,
    origins: Arc<[String]>,
    secure_cookies: bool,
    access: Arc<Access>,
    /// Authentication is off: whoever reaches this host under one of these names is the owner.
    open_as: Option<Arc<no_authentication::OwnNames>>,
    public_limits: Arc<PublicLimits>,
    /// What every check of the owner's password goes through.
    passwords: Arc<sign_in::PasswordGate>,
    /// Sign-ins under way at the owner's identity provider.
    oidc: Arc<sign_in::oidc::Rounds>,
    /// The owner's conversations with the personas; `None` answers their routes
    /// `503 conversations_unavailable`.
    conversations: Option<Conversations>,
    /// Only attempts claimed by this router via the owner's start route.
    owner_turns: handlers::OwnerTurns,
    /// The automatic-task loop's running turns, so a stopping host stops them before its
    /// personas close and leaves their tasks for the next start's recovery.
    auto_turns: Arc<std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>>>,
    /// Serialises settings writes so two saves cannot both read one revision.
    settings_lock: Arc<tokio::sync::Mutex<()>>,
    /// The tries of outside agents.
    acp: Arc<acp::Tries>,
    /// At most one offline preview runs at a time per host, bounding the private copy's memory.
    previews: Arc<tokio::sync::Semaphore>,
    /// At most one decision-model test runs at a time per host.
    decision_tests: Arc<tokio::sync::Semaphore>,
    /// `POST /api/v1/events` is served: a loopback listener and no public origin.
    events_eligible: bool,
    /// The webhook source's request budget per client address, apart from the public routes'.
    events_limit: Arc<limit::RateLimit>,
    /// Administration › Mises à jour: the channel, the release offered and the install.
    updates: Arc<crate::update::check::Updater>,
    /// What Administration needs to set the Telegram channel up; `None` answers those routes
    /// `503 telegram_unavailable`, so a host built without it never contacts Telegram.
    telegram: Option<Arc<crate::telegram::TelegramRuntime>>,
    /// « Redémarrer Bosco »; `None` for a host nothing restarts.
    restarter: Option<Arc<crate::restart::Restarter>>,
}

impl HostState {
    /// `token` is the read-only bearer; it must hold at least 32 visible ASCII characters.
    pub fn new(
        engine: Engine,
        browser_db: PathBuf,
        token: String,
        config: &HostConfig,
    ) -> Result<Self, &'static str> {
        auth::validate_token(&token)?;
        if let Some(origin) = &config.public_origin
            && !(origin.starts_with("https://") || origin.starts_with("http://"))
        {
            return Err("the public origin must start with https:// or http://");
        }
        Ok(Self {
            engine,
            browser_db,
            full_below: crate::disk::FULL_BELOW,
            revocations: Default::default(),
            config_dir: None,
            data_dir: None,
            dirs: None,
            auto_backups: None,
            backups_busy: Arc::new(tokio::sync::Semaphore::new(1)),
            token: token.into(),
            origins: config.allowed_origins().into(),
            secure_cookies: config.secure_cookies(),
            access: Arc::new(Access {
                listen: config.listen,
                running: PublicAccess {
                    public_origin: config.public_origin.clone(),
                    trusted_proxies: Vec::new(),
                },
                flags: PublicAccess::default(),
            }),
            open_as: None,
            public_limits: Arc::new(PublicLimits::new(PUBLIC_BUDGET, PUBLIC_WINDOW)),
            passwords: Default::default(),
            oidc: Default::default(),
            conversations: None,
            owner_turns: Default::default(),
            auto_turns: Default::default(),
            settings_lock: Arc::new(tokio::sync::Mutex::new(())),
            acp: Default::default(),
            previews: Arc::new(tokio::sync::Semaphore::new(1)),
            decision_tests: Arc::new(tokio::sync::Semaphore::new(1)),
            events_eligible: config.listen.ip().is_loopback() && config.public_origin.is_none(),
            events_limit: Arc::new(limit::RateLimit::new(PUBLIC_BUDGET, PUBLIC_WINDOW)),
            updates: Arc::new(crate::update::check::Updater::unconfigured()),
            telegram: None,
            restarter: None,
        })
    }

    /// Read the forwarded headers of `trusted` proxies; `flags` is what the command line gave, for
    /// the page to say that it wins over the saved settings.
    pub fn with_trusted_proxies(mut self, trusted: Vec<Network>, flags: PublicAccess) -> Self {
        let access = Arc::make_mut(&mut self.access);
        access.running.trusted_proxies = trusted;
        access.flags = flags;
        self
    }

    /// Take whoever reaches this host, under one of the names `config` gives it, for the owner.
    pub fn without_authentication(mut self, config: &HostConfig) -> Result<Self, &'static str> {
        self.open_as = Some(Arc::new(no_authentication::OwnNames::of(config)?));
        Ok(self)
    }

    /// Let the owner restart the process from the page.
    pub fn with_restarter(mut self, restarter: Arc<crate::restart::Restarter>) -> Self {
        self.restarter = Some(restarter);
        self
    }

    /// Serve Administration › Mises à jour from `updates`.
    pub fn with_updates(mut self, updates: Arc<crate::update::check::Updater>) -> Self {
        self.updates = updates;
        self
    }

    /// Serve the Telegram channel's setup from what `runtime` knows.
    pub fn with_telegram(
        mut self,
        runtime: impl Into<Arc<crate::telegram::TelegramRuntime>>,
    ) -> Self {
        self.telegram = Some(runtime.into());
        self
    }

    /// Serve the owner's persona conversations from `conversations`.
    pub fn with_conversations(mut self, conversations: Conversations) -> Self {
        self.conversations = Some(conversations);
        self
    }

    /// The assistant's real directories, for diagnostics that read `config/` and `data/`, and for
    /// the owner's named secrets kept in `config_dir`, served under `/api/v1/admin/secrets`.
    pub fn with_assistant_dirs(mut self, dirs: &crate::AssistantDirs) -> Self {
        self.config_dir = Some(dirs.config_dir.clone());
        self.data_dir = Some(dirs.data_dir.clone());
        let dirs = Arc::new(dirs.clone());
        self.auto_backups = Some(Arc::new(crate::auto_backup::AutoBackups::new(
            dirs.clone(),
            self.engine.clone(),
            self.backups_busy.clone(),
        )));
        self.dirs = Some(dirs);
        self
    }

    /// The nightly backups, for the channel that tells the owner when they fail.
    pub fn automatic_backups(&self) -> Option<Arc<crate::auto_backup::AutoBackups>> {
        self.auto_backups.clone()
    }

    /// Writes the nightly backup if one is due now, off the runtime; does nothing otherwise.
    pub async fn look_at_automatic_backups(&self) {
        if let Some(backups) = self.automatic_backups() {
            backups.look().await;
        }
    }

    /// Take the disk for full under `bytes` free (tests).
    pub fn with_full_disk_below(mut self, bytes: u64) -> Self {
        self.full_below = bytes;
        self
    }

    /// Keep the owner's named secrets in `config_dir`, served under `/api/v1/admin/secrets`.
    /// How many password verifications this host computed, so tests can require
    /// a wrong e-mail and a wrong password to cost the same hash.
    #[doc(hidden)]
    pub fn password_verifications(&self) -> usize {
        self.passwords.verifications()
    }

    /// Holds the single preview slot as an offline preview in progress does, so the host's
    /// tests can meet a busy preview without racing the real replay.
    #[doc(hidden)]
    pub fn hold_preview_slot(&self) -> tokio::sync::OwnedSemaphorePermit {
        std::sync::Arc::clone(&self.previews)
            .try_acquire_owned()
            .expect("the preview slot is free")
    }

    pub fn with_config_dir(mut self, config_dir: PathBuf) -> Self {
        self.config_dir = Some(config_dir);
        self
    }

    /// Replace the public request budget (tests).
    pub fn with_public_budget(mut self, budget: u32, window: Duration) -> Self {
        self.public_limits = Arc::new(PublicLimits::new(budget, window));
        self.events_limit = Arc::new(limit::RateLimit::new(budget, window));
        self
    }
}

/// How a request on a Read or Owner route authenticated.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Caller {
    Bearer,
    Cookie {
        expires_at: i64,
    },
    /// Authentication is off: nobody was asked anything.
    Anyone,
}

fn handler(route: &Route) -> MethodRouter<HostState> {
    match (route.method, route.path) {
        ("GET", "/") => get(page::page),
        ("GET", "/assets/{*path}") => get(page::asset),
        ("GET", "/api/v1/health") => get(handlers::health),
        ("GET", "/api/v1/health/detail") => get(handlers::health_detail),
        ("POST", PAIR_EXCHANGE) => post(handlers::exchange),
        ("GET", SIGN_IN) => get(sign_in::ways),
        ("POST", SIGN_IN_PASSWORD) => {
            post(sign_in::with_password).layer(DefaultBodyLimit::max(sign_in::MAX_BODY))
        }
        ("POST", SIGN_IN_OIDC) => post(sign_in::oidc::start),
        ("GET", SIGN_IN_OIDC_CALLBACK) => get(sign_in::oidc::callback),
        ("GET", "/api/v1/session") => get(handlers::session),
        ("POST", "/api/v1/logout") => post(handlers::logout),
        ("GET", "/api/v1/tasks") => get(handlers::tasks),
        ("POST", "/api/v1/tasks") => post(handlers::create_task),
        ("GET", "/api/v1/tasks/{id}") => get(handlers::task),
        ("GET", AUTO_TASKS) => get(auto_tasks::status),
        ("PATCH", "/api/v1/tasks/{id}") => patch(handlers::edit_task),
        ("POST", "/api/v1/tasks/{id}/done") => post(handlers::finish_task),
        ("POST", "/api/v1/tasks/{id}/start") => post(handlers::start_task),
        ("POST", "/api/v1/tasks/{id}/relaunch") => post(handlers::relaunch_task),
        ("POST", "/api/v1/tasks/{id}/stop") => post(handlers::stop_task),
        ("GET", "/api/v1/agent-asks") => get(agent_asks::list),
        ("POST", "/api/v1/agent-asks/{id}/answer") => post(agent_asks::answer),
        ("GET", "/api/v1/cards") => get(handlers::cards),
        ("GET", "/api/v1/cards/{id}") => get(handlers::card),
        ("POST", "/api/v1/cards/{id}/answer") => post(handlers::answer_card),
        ("POST", CARD_PREVIEW) => post(simulation::preview),
        ("POST", CARD_TEST_CASES) => post(simulation::test_cases),
        ("POST", "/api/v1/demo/invoices") => post(handlers::submit_demo_invoice),
        ("GET", "/api/v1/timers") => get(timers::list),
        ("POST", "/api/v1/timers") => post(timers::create),
        ("POST", "/api/v1/timers/{id}/cancel") => post(timers::cancel),
        ("GET", "/api/v1/notices") => get(timers::notices),
        ("POST", "/api/v1/notices/{id}/ack") => post(timers::acknowledge),
        ("GET", "/api/v1/missions") => get(missions::list),
        ("POST", "/api/v1/missions") => post(missions::create),
        ("POST", "/api/v1/missions/{id}/stop") => post(missions::stop),
        ("GET", DISPLAYS) => get(displays::list),
        ("POST", DISPLAYS) => post(displays::create),
        ("GET", DISPLAY_OFFER) => get(displays::offered),
        ("PATCH", DISPLAY) => patch(displays::change),
        ("DELETE", DISPLAY) => delete(displays::remove),
        ("POST", DISPLAY_REFRESH) => post(displays::refresh),
        ("GET", "/api/v1/workflows") => get(handlers::workflows),
        ("GET", "/api/v1/workflows/{id}") => get(handlers::workflow),
        ("GET", "/api/v1/workflows/{id}/definition") => get(handlers::workflow_definition),
        ("GET", WORKFLOW_PAUSE) => get(pause::preview),
        ("POST", WORKFLOW_PAUSE) => post(pause::pause),
        ("POST", WORKFLOW_RESUME) => post(pause::resume),
        ("GET", WORKFLOW_RETIREMENT) => get(retire::read),
        ("POST", WORKFLOW_RETIRE) => post(retire::retire),
        ("POST", WORKFLOW_RESTORE) => post(retire::restore),
        ("POST", WORKFLOW_RUN) => post(retire::run_now),
        ("GET", WORKFLOW_VERSIONS) => get(rollback::versions),
        ("GET", ADMIN) => get(admin::state),
        ("POST", ADMIN_CATALOGUE) => post(admin::write_catalogue),
        ("POST", ADMIN_ASSIGNMENTS) => post(admin::write_assignments),
        ("POST", ADMIN_KEY) => post(admin::store_key),
        ("POST", ADMIN_KEY_CLEAR) => post(admin::clear_key),
        ("GET", ADMIN_RESTART) => get(restart::get),
        ("POST", ADMIN_RESTART) => post(restart::post),
        ("DELETE", ADMIN_RESTART) => delete(restart::delete),
        ("GET", ADMIN_SECRETS) => get(admin::list_secrets),
        ("PUT", ADMIN_SECRET) => put(admin::put_secret),
        ("DELETE", ADMIN_SECRET) => delete(admin::delete_secret),
        ("GET", ADMIN_SETTINGS) => get(settings::get),
        ("GET", ADMIN_ACP) => get(acp::get),
        ("POST", ADMIN_ACP) => post(acp::create),
        ("POST", ADMIN_ACP_TEST) => post(acp::test),
        ("PUT", ADMIN_ACP_AGENT) => put(acp::replace),
        ("PATCH", ADMIN_ACP_AGENT) => patch(acp::toggle),
        ("DELETE", ADMIN_ACP_AGENT) => delete(acp::remove),
        ("GET", ADMIN_MCP) => get(mcp::get),
        ("POST", ADMIN_MCP) => post(mcp::create),
        ("POST", ADMIN_MCP_TEST) => post(mcp_install::test),
        ("POST", ADMIN_MCP_INSTALL) => post(mcp_install::install),
        ("PUT", ADMIN_MCP_SERVER) => put(mcp::replace),
        ("PATCH", ADMIN_MCP_SERVER) => patch(mcp::toggle),
        ("DELETE", ADMIN_MCP_SERVER) => delete(mcp::remove),
        ("PUT", ADMIN_SETTINGS) => put(settings::put),
        ("GET", ADMIN_BACKUPS) => get(backups::list),
        ("POST", ADMIN_BACKUPS) => post(backups::create),
        ("PUT", ADMIN_BACKUPS) => put(settings::put_backups),
        ("DELETE", ADMIN_BACKUP) => delete(backups::delete),
        ("GET", ADMIN_DEVICES) => get(devices::list),
        ("DELETE", ADMIN_DEVICE) => delete(devices::disconnect),
        ("POST", ADMIN_DEVICE_LINKS) => post(devices::mint),
        ("DELETE", ADMIN_DEVICE_LINK) => delete(devices::cancel),
        ("POST", ADMIN_DEVICES_OTHERS) => post(devices::disconnect_others),
        ("GET", ADMIN_SIGN_IN) => get(sign_in::state),
        ("PUT", ADMIN_PASSWORD) => {
            put(sign_in::set_password).layer(DefaultBodyLimit::max(sign_in::MAX_BODY))
        }
        ("POST", ADMIN_PASSWORD_OFF) => {
            post(sign_in::password_off).layer(DefaultBodyLimit::max(sign_in::MAX_BODY))
        }
        ("PUT", ADMIN_OIDC) => {
            put(sign_in::oidc::save).layer(DefaultBodyLimit::max(sign_in::MAX_BODY))
        }
        ("POST", ADMIN_OIDC_CHECK) => {
            post(sign_in::oidc::check).layer(DefaultBodyLimit::max(sign_in::MAX_BODY))
        }
        ("POST", ADMIN_OIDC_LINK) => {
            post(sign_in::oidc::link).layer(DefaultBodyLimit::max(sign_in::MAX_BODY))
        }
        ("POST", ADMIN_OIDC_OFF) => {
            post(sign_in::oidc::off).layer(DefaultBodyLimit::max(sign_in::MAX_BODY))
        }
        ("GET", ADMIN_CONVERSATIONS) => get(settings::get_conversations),
        ("PUT", ADMIN_CONVERSATIONS) => put(settings::put_conversations),
        ("GET", ADMIN_PUBLIC_ACCESS) => get(settings::get_public_access),
        ("PUT", ADMIN_PUBLIC_ACCESS) => put(settings::put_public_access),
        ("GET", ADMIN_TIMEZONE) => get(settings::get_time_zone),
        ("PUT", ADMIN_TIMEZONE) => put(settings::put_time_zone),
        ("GET", ADMIN_RETENTION) => get(settings::get_retention),
        ("PUT", ADMIN_RETENTION) => put(settings::put_retention),
        ("POST", ADMIN_RETENTION_RESUME) => post(settings::resume_retention),
        ("GET", ADMIN_TELEGRAM) => get(telegram::get),
        ("PUT", ADMIN_TELEGRAM) => put(telegram::put),
        ("PUT", ADMIN_TELEGRAM_TOKEN) => put(telegram::put_token),
        ("DELETE", ADMIN_TELEGRAM_TOKEN) => delete(telegram::delete_token),
        ("POST", ADMIN_TELEGRAM_TEST) => post(telegram::test),
        ("POST", ADMIN_TELEGRAM_DETECT) => post(telegram::detect),
        ("GET", ADMIN_DISCOVER) => get(admin::discover),
        ("GET", ADMIN_PRESETS) => get(admin::presets),
        ("POST", ADMIN_SUGGESTION) => post(admin::capability_suggestion),
        ("POST", ADMIN_REPLACE_PREVIEW) => post(admin::replace_preview),
        ("POST", ADMIN_REPLACE) => post(admin::replace),
        ("POST", ADMIN_REPLACE_UNDO) => post(admin::replace_undo),
        ("POST", ADMIN_DECISION_TEST) => post(admin::decision_test),
        ("POST", ADMIN_TEST) => post(admin::test),
        ("GET", ADMIN_USAGE) => get(admin::usage),
        ("GET", ADMIN_UPDATE) => get(update::view),
        ("POST", ADMIN_UPDATE_INSTALL) => post(update::install),
        ("GET", ADMIN_UPDATE_STATUS) => get(update::status),
        ("POST", WORKFLOW_ROLLBACK) => post(rollback::rollback),
        ("GET", RIGHTS) => get(rights::view),
        ("DELETE", RIGHTS_RULE) => delete(rights::withdraw_rule),
        ("DELETE", RIGHTS_EXTENSION) => delete(rights::withdraw_extension),
        ("POST", RIGHTS_WITHDRAW) => post(rights::withdraw_right),
        ("GET", "/api/v1/runs") => get(handlers::runs),
        ("GET", "/api/v1/runs/{id}") => get(handlers::run),
        ("GET", RUN_CANCELLATION) => get(cancel::read),
        ("POST", RUN_CANCEL) => post(cancel::cancel),
        ("POST", "/api/v1/events") => post(events::submit),
        ("GET", "/api/v1/outages") => get(events::outages),
        ("GET", "/api/v1/sources") => get(events::sources),
        ("POST", "/api/v1/sources/{id}/stop") => post(events::stop_source),
        ("GET", "/api/v1/sources/webhook") => get(events::status),
        ("POST", "/api/v1/sources/webhook") => post(webhook::create),
        ("POST", "/api/v1/sources/webhook/stop") => post(events::stop),
        ("GET", APPS) => get(apps::get),
        ("PUT", APPS) => put(apps::put),
        ("GET", APPS_BADGES) => get(apps::badges),
        ("POST", APPS_SEEN) => post(apps::seen),
        ("GET", CARD_EXTENSION) => get(extensions::card),
        ("GET", EXTENSIONS) => get(extensions::list),
        ("GET", EXTENSION) => get(extensions::detail),
        ("POST", EXTENSION_VIEW) => post(extensions::view),
        ("POST", EXTENSION_PRESS) => post(extensions::press),
        ("POST", EXTENSION_RETRY) => post(extensions::retry),
        ("POST", EXTENSION_MEETING) => post(extensions::meeting),
        ("POST", EXTENSION_MESSAGES) => post(extensions::messages),
        ("POST", EXTENSION_BACK) => post(extensions::back),
        ("POST", EXTENSION_REMOVAL) => post(extensions::removal),
        ("GET", EXTENSION_EXPORT) => get(extensions::export),
        ("GET", EXTENSION_TABLE) => get(extensions::export_table),
        ("GET", ASIDE) => get(extensions::aside),
        ("GET", ASIDE_EXPORT) => get(extensions::aside_export),
        ("GET", ASIDE_TABLE) => get(extensions::aside_table),
        ("POST", ASIDE_ERASE) => post(extensions::aside_erase),
        ("POST", ASIDE_RESTORE) => post(extensions::aside_restore),
        ("POST", EXTENSION_FILES) => {
            // Room past the limit, so that the refusal names the file.
            let limit = crate::extensions::MAX_BINARY + (1 << 20);
            post(extensions::file).layer(DefaultBodyLimit::max(limit))
        }
        ("GET", EXTENSION_MEDIA) => get(extensions::media),
        ("POST", EXTENSION_PAGE_OPEN) => post(extensions::open_page),
        ("GET", EXTENSION_PAGE) => get(extensions::page),
        ("GET", "/api/v1/personas") => get(conversations::personas),
        ("GET", "/api/v1/personas/{persona}/tools") => get(conversations::tools),
        ("GET", WORKFLOW_TOOLS) => get(conversations::workflow_tools),
        ("GET", "/api/v1/personas/{persona}/models") => get(conversations::models),
        ("GET", DEFINITION) => get(persona_definition::get),
        ("PUT", DEFINITION) => put(persona_definition::put),
        ("POST", PERSONA_PAUSE) => post(persona_lifecycle::pause),
        ("POST", PERSONA_RESUME) => post(persona_lifecycle::resume),
        ("GET", PERSONA_DELETION) => get(persona_lifecycle::view),
        ("POST", PERSONA_DELETION) => post(persona_lifecycle::delete),
        ("DELETE", PERSONA_DELETION) => delete(persona_lifecycle::dismiss),
        ("POST", PERSONA_RESTORE) => post(persona_lifecycle::restore),
        ("GET", PERSONA_CHANGES) => get(persona_lifecycle::changes),
        ("GET", PERSONA_UPDATES) => get(persona_definition::updates),
        ("POST", PERSONA_UPDATE) => post(persona_definition::answer_update),
        ("GET", MEMORY) => get(persona_memory::list),
        ("POST", MEMORY) => post(persona_memory::add),
        ("DELETE", FACT) => delete(persona_memory::remove),
        ("GET", KNOWN) => get(known::list),
        ("POST", KNOWN) => post(known::add),
        ("PUT", KNOWN_ENTRY) => put(known::correct),
        ("DELETE", KNOWN_ENTRY) => delete(known::forget),
        ("GET", LESSONS) => get(known::learned),
        ("PUT", ADMIN_MEMORY) => put(known::put_settings),
        ("GET", CONVERSATIONS) => get(conversations::list),
        ("POST", CONVERSATIONS) => post(conversations::create),
        ("GET", CONVERSATION) => get(conversations::get),
        ("DELETE", CONVERSATION) => delete(conversations::delete),
        ("POST", MESSAGES) => post(conversations::send),
        // Their own limits: every other route keeps axum's 2 MiB.
        ("POST", ATTACHMENTS) => post(conversation_attachments::upload_image)
            .layer(DefaultBodyLimit::max(MAX_IMAGE_BYTES)),
        ("GET", ATTACHMENT) => get(conversation_attachments::read_image),
        ("POST", FILES) => {
            post(conversation_attachments::attach_file).layer(DefaultBodyLimit::max(MAX_FILE_BYTES))
        }
        ("DELETE", FILES) => delete(conversation_attachments::remove_file),
        ("GET", PERSONA_FILES) => get(conversation_attachments::used),
        ("GET", SEARCH) => get(conversation_search::search),
        ("POST", STOP) => post(conversations::stop),
        ("POST", MODEL) => post(conversations::select_model),
        ("POST", PERMISSION) => post(conversations::answer_permission),
        ("GET", EVENTS) => get(conversations::events),
        ("GET", SKILLS) => get(conversations::skills),
        ("GET", CONTEXT) => get(conversations::context),
        (method, path) => panic!("route {method} {path} has no handler"),
    }
}

/// The host's router, built from [`ROUTES`].
pub fn router(state: HostState) -> Router {
    // One method router per path, so a path declared for two methods (a conversation's GET and
    // DELETE) carries both, each behind its own class.
    let mut paths: Vec<(&'static str, MethodRouter<HostState>, Vec<Method>)> = Vec::new();
    for route in ROUTES {
        let handler = handler(route);
        let guarded = match route.class {
            Class::Public => handler.route_layer(from_fn_with_state(state.clone(), public)),
            Class::Read => handler.route_layer(from_fn_with_state(state.clone(), read)),
            Class::Owner => handler.route_layer(from_fn_with_state(state.clone(), owner)),
            Class::OwnerAct => handler
                .route_layer(middleware::from_fn(page_header))
                .route_layer(from_fn_with_state(state.clone(), owner)),
            Class::Source => handler.route_layer(from_fn_with_state(state.clone(), source)),
        };
        let declared = Method::from_bytes(route.method.as_bytes()).expect("a valid method");
        match paths.iter_mut().find(|(path, ..)| *path == route.path) {
            Some((_, methods, declared_methods)) => {
                *methods = std::mem::take(methods).merge(guarded);
                declared_methods.push(declared);
            }
            None => paths.push((route.path, guarded, vec![declared])),
        }
    }
    let mut router = Router::new();
    for (path, methods, declared) in paths {
        // Outermost, so it runs before the class's checks: axum answers HEAD with the GET
        // handler, which would make HEAD a mounted method the route table never declared.
        let declared: Arc<[Method]> = declared.into();
        router = router.route(
            path,
            methods.layer(from_fn_with_state(declared, declared_method)),
        );
    }
    router
        .fallback(|| async { problem::not_found() })
        // A mounted path with another method is an unclassified route too.
        .method_not_allowed_fallback(|| async { problem::not_found() })
        .layer(from_fn_with_state(state.clone(), name_full_disk))
        .layer(middleware::from_fn(no_store_api))
        .layer(from_fn_with_state(state.clone(), known_client))
        // Outermost: a request under another name learns nothing, not even which paths exist.
        .layer(from_fn_with_state(
            state.clone(),
            no_authentication::own_names_only,
        ))
        .with_state(state)
}

/// An internal error while the disk of the home is full becomes `507 disk_full`, and the journal
/// gets the line that names it: the stores fail in many ways for that one cause, the sessions of
/// the browsers among them, so every request ends here.
async fn name_full_disk(State(state): State<HostState>, request: Request, next: Next) -> Response {
    let response = next.run(request).await;
    if response.status() != axum::http::StatusCode::INTERNAL_SERVER_ERROR {
        return response;
    }
    let folder = state.browser_db.parent().unwrap_or(&state.browser_db);
    if !crate::disk::is_full(folder, state.full_below) {
        return response;
    }
    let sentence = crate::disk::sentence(folder);
    tracing::error!("{sentence}");
    problem::problem(
        axum::http::StatusCode::INSUFFICIENT_STORAGE,
        "disk_full",
        vec![assistant_api::web::Diagnostic {
            code: "disk_full".to_owned(),
            path: String::new(),
            step_id: None,
            message: "the disk of Bosco is full".to_owned(),
        }],
    )
}

/// Any method other than the route's declared one is an unclassified route: `404 not_found`.
async fn declared_method(
    State(declared): State<Arc<[Method]>>,
    request: Request,
    next: Next,
) -> Response {
    if declared.contains(request.method()) {
        next.run(request).await
    } else {
        problem::not_found()
    }
}

/// Attaches the [`Client`] of every request: the only place that tells one from a proxy.
async fn known_client(
    State(state): State<HostState>,
    mut request: Request,
    next: Next,
) -> Response {
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(address)| address.ip());
    let client = public_access::client(
        peer,
        request.headers(),
        &state.access.running.trusted_proxies,
    );
    request.extensions_mut().insert(client);
    next.run(request).await
}

/// Every `/api/` answer is private to its caller and never cached. An event stream also passes
/// through proxies as it comes: Nginx holds answers back unless told not to, and one that
/// compresses them groups the events.
async fn no_store_api(request: Request, next: Next) -> Response {
    let api = request.uri().path().starts_with("/api/");
    let mut response = next.run(request).await;
    if api {
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    let headers = response.headers_mut();
    if headers
        .get(header::CONTENT_TYPE)
        .is_some_and(|kind| kind.as_bytes().starts_with(b"text/event-stream"))
    {
        headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-store, no-transform"),
        );
        headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
    }
    response
}

fn client_address(request: &Request) -> Option<IpAddr> {
    request
        .extensions()
        .get::<Client>()
        .and_then(|client| client.address)
}

async fn public(State(state): State<HostState>, request: Request, next: Next) -> Response {
    let limit = state.public_limits.of(request.uri().path());
    match limit.admit(client_address(&request), Instant::now()) {
        Ok(()) => next.run(request).await,
        Err(retry_after) => problem::rate_limited(retry_after),
    }
}

/// The webhook source's budget; its credential is the handler's to check, against the engine.
async fn source(State(state): State<HostState>, request: Request, next: Next) -> Response {
    match state
        .events_limit
        .admit(client_address(&request), Instant::now())
    {
        Ok(()) => next.run(request).await,
        Err(retry_after) => problem::rate_limited(retry_after),
    }
}

/// Why a request carries no usable credential.
enum Refusal {
    Unauthenticated,
    /// browser.db could not be read.
    Internal,
}

impl Refusal {
    fn response(self) -> Response {
        match self {
            Self::Unauthenticated => problem::unauthenticated(),
            Self::Internal => problem::internal(),
        }
    }
}

/// The caller's credential: a bearer if one is presented (valid or not), else the cookie, whose
/// browser is then recorded as seen at `address`. While authentication is off nobody needs the cookie
/// and it is not read.
async fn authenticate(
    state: &HostState,
    headers: &HeaderMap,
    address: Option<IpAddr>,
) -> Result<Caller, Refusal> {
    if headers.contains_key(header::AUTHORIZATION) {
        return if auth::authorized(headers, &state.token) {
            Ok(Caller::Bearer)
        } else {
            Err(Refusal::Unauthenticated)
        };
    }
    if state.open_as.is_some() {
        return Ok(Caller::Anyone);
    }
    let Some(secret) = auth::session_cookie(headers) else {
        return Err(Refusal::Unauthenticated);
    };
    let secret = secret.to_owned();
    match browser::browser_operation(state.browser_db.clone(), move |store| {
        let now = handlers::now_ms();
        let expiry = store.session_expiry(&secret, now)?;
        // A date that could not be written is no reason to refuse a paired browser.
        if expiry.is_some() && store.touch(&secret, address, now).is_err() {
            tracing::debug!("the browser's last use was not recorded");
        }
        Ok(expiry)
    })
    .await
    {
        Ok(Some(expires_at)) => Ok(Caller::Cookie { expires_at }),
        Ok(None) => Err(Refusal::Unauthenticated),
        Err(_) => Err(Refusal::Internal),
    }
}

async fn read(State(state): State<HostState>, mut request: Request, next: Next) -> Response {
    match authenticate(&state, request.headers(), client_address(&request)).await {
        Ok(caller) => {
            request.extensions_mut().insert(caller);
            next.run(request).await
        }
        Err(refusal) => refusal.response(),
    }
}

async fn owner(State(state): State<HostState>, mut request: Request, next: Next) -> Response {
    let caller = match authenticate(&state, request.headers(), client_address(&request)).await {
        Ok(Caller::Bearer) => return problem::forbidden("owner_only"),
        Ok(caller) => caller,
        Err(refusal) => return refusal.response(),
    };
    if request.method() != Method::GET {
        let headers = request.headers();
        if !has_page_header(headers) {
            return problem::forbidden("csrf");
        }
        if !origin_allowed(headers, &state.origins) {
            return problem::origin(headers);
        }
    }
    request.extensions_mut().insert(caller);
    next.run(request).await
}

/// The header no other website can add: its browser would ask first, and nothing here grants it.
fn has_page_header(headers: &HeaderMap) -> bool {
    headers
        .get("x-assistant-request")
        .is_some_and(|value| value == "1")
}

async fn page_header(request: Request, next: Next) -> Response {
    if has_page_header(request.headers()) {
        next.run(request).await
    } else {
        problem::forbidden("csrf")
    }
}

/// Exactly one `Origin` header, equal to an allowed origin.
fn origin_allowed(headers: &HeaderMap, origins: &[String]) -> bool {
    let mut values = headers.get_all(header::ORIGIN).iter();
    match (values.next(), values.next()) {
        (Some(origin), None) => origin
            .to_str()
            .is_ok_and(|origin| origins.iter().any(|allowed| allowed == origin)),
        _ => false,
    }
}

/// A foreign `Origin` on a public mutation; a request without one (a script) passes.
fn foreign_origin(headers: &HeaderMap, origins: &[String]) -> bool {
    headers.contains_key(header::ORIGIN) && !origin_allowed(headers, origins)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowed_origins_follow_the_listen_address_or_the_public_origin() {
        let local = HostConfig {
            listen: "127.0.0.1:8711".parse().unwrap(),
            public_origin: None,
        };
        assert_eq!(
            local.allowed_origins(),
            ["http://127.0.0.1:8711", "http://localhost:8711"]
        );
        assert!(!local.secure_cookies());
        let lan = HostConfig {
            listen: "192.168.1.4:9000".parse().unwrap(),
            public_origin: None,
        };
        assert_eq!(lan.allowed_origins(), ["http://192.168.1.4:9000"]);
        let proxied = HostConfig {
            listen: "127.0.0.1:8711".parse().unwrap(),
            public_origin: Some("https://bosco.example/".into()),
        };
        assert_eq!(proxied.allowed_origins(), ["https://bosco.example"]);
        assert!(proxied.secure_cookies());
    }
}
