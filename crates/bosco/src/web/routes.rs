//! Every route the host mounts, and the router built from that list alone.

use std::sync::Arc;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::Method;
use axum::middleware::{self, Next, from_fn_with_state};
use axum::response::Response;
use axum::routing::{MethodRouter, delete, get, patch, post, put};
use withnav_harness::session::attachments::MAX_IMAGE_BYTES;

use super::guard::{known_client, no_store_api, owner, page_header, public, read, source};
use super::*;
use crate::persona_files::MAX_FILE_BYTES;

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
const QUESTION: &str = "/api/v1/personas/{persona}/conversations/{id}/questions/{question_id}";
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
pub(super) const PAIR_EXCHANGE: &str = "/api/v1/pair/exchange";
const SIGN_IN: &str = "/api/v1/sign-in";
pub(super) const SIGN_IN_PASSWORD: &str = "/api/v1/sign-in/password";
pub(super) const SIGN_IN_OIDC: &str = "/api/v1/sign-in/oidc";
pub(super) const SIGN_IN_OIDC_CALLBACK: &str = "/api/v1/sign-in/oidc/callback";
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
const ADMIN_ACP: &str = "/api/v1/admin/acp-agents";
const ADMIN_ACP_AGENT: &str = "/api/v1/admin/acp-agents/{id}";
const ADMIN_ACP_TEST: &str = "/api/v1/admin/acp-agents-test";
const ADMIN_MCP: &str = "/api/v1/admin/mcp";
const ADMIN_MCP_SERVER: &str = "/api/v1/admin/mcp/{id}";
const ADMIN_MCP_TEST: &str = "/api/v1/admin/mcp-test";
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
const RIGHTS_APP: &str = "/api/v1/admin/rights/apps/{id}";
const RIGHTS_WITHDRAW: &str = "/api/v1/admin/rights/workflows/{id}/withdraw";
const AUTO_TASKS: &str = "/api/v1/auto-tasks";
const DISPLAYS: &str = "/api/v1/displays";
const DISPLAY_OFFER: &str = "/api/v1/displays/offer";
const DISPLAY: &str = "/api/v1/displays/{id}";
const DISPLAY_REFRESH: &str = "/api/v1/displays/{id}/refresh";
const PROPOSALS: &str = "/api/v1/proposals";
const PROPOSAL: &str = "/api/v1/proposals/{id}";
const PROPOSAL_ANSWER: &str = "/api/v1/proposals/{id}/answer";
const PROPOSAL_SECRET: &str = "/api/v1/proposals/{id}/secret";
const PROPOSAL_PREVIEW: &str = "/api/v1/proposals/{id}/preview";
const PROPOSAL_TEST_CASES: &str = "/api/v1/proposals/{id}/test-cases";
const BAR: &str = "/api/v1/bar";
const BAR_BADGES: &str = "/api/v1/bar/badges";
const BAR_SEEN: &str = "/api/v1/bar/seen";
const APPS: &str = "/api/v1/apps";
const APP: &str = "/api/v1/apps/{id}";
const APP_VIEW: &str = "/api/v1/apps/{id}/view";
const APP_PRESS: &str = "/api/v1/apps/{id}/press";
const APP_RETRY: &str = "/api/v1/apps/{id}/retry";
const APP_TRIGGER: &str = "/api/v1/apps/{id}/trigger";
const APP_MESSAGES: &str = "/api/v1/apps/{id}/messages";
const APP_BACK: &str = "/api/v1/apps/{id}/back";
const APP_REMOVAL: &str = "/api/v1/apps/{id}/removal";
const APP_EXPORT: &str = "/api/v1/apps/{id}/export";
const APP_TABLE: &str = "/api/v1/apps/{id}/export/{table}";
const ASIDE: &str = "/api/v1/apps-aside";
const ASIDE_EXPORT: &str = "/api/v1/apps-aside/{folder}/export";
const ASIDE_TABLE: &str = "/api/v1/apps-aside/{folder}/export/{table}";
const ASIDE_ERASE: &str = "/api/v1/apps-aside/{folder}/erase";
const ASIDE_RESTORE: &str = "/api/v1/apps-aside/{folder}/restore";
const APP_FILES: &str = "/api/v1/app-files";
const APP_MEDIA: &str = "/api/v1/app-media/{key}";
const APP_PAGE_OPEN: &str = "/api/v1/apps/{id}/page";
const APP_PAGE: &str = "/api/v1/app-page/{token}";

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
    route("GET", "/api/v1/questions", Class::Owner),
    route("POST", "/api/v1/questions/{id}", Class::Owner),
    route("GET", "/api/v1/reminders", Class::Read),
    route("POST", "/api/v1/reminders", Class::Owner),
    route("POST", "/api/v1/reminders/{id}/cancel", Class::Owner),
    route("GET", "/api/v1/reminder-firings", Class::Read),
    route("POST", "/api/v1/reminder-firings/{id}/ack", Class::Owner),
    route("GET", "/api/v1/scheduled-tasks", Class::Read),
    route("POST", "/api/v1/scheduled-tasks", Class::Owner),
    route("POST", "/api/v1/scheduled-tasks/{id}/stop", Class::Owner),
    route("GET", DISPLAYS, Class::Read),
    route("POST", DISPLAYS, Class::Owner),
    route("GET", DISPLAY_OFFER, Class::Owner),
    route("PATCH", DISPLAY, Class::Owner),
    route("DELETE", DISPLAY, Class::Owner),
    route("POST", DISPLAY_REFRESH, Class::Owner),
    route("GET", PROPOSALS, Class::Owner),
    route("GET", PROPOSAL, Class::Owner),
    route("POST", PROPOSAL_ANSWER, Class::Owner),
    route("PUT", PROPOSAL_SECRET, Class::Owner),
    route("POST", PROPOSAL_PREVIEW, Class::Owner),
    route("POST", PROPOSAL_TEST_CASES, Class::Owner),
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
    route("GET", ADMIN_ACP, Class::Owner),
    route("POST", ADMIN_ACP, Class::Owner),
    route("POST", ADMIN_ACP_TEST, Class::Owner),
    route("PUT", ADMIN_ACP_AGENT, Class::Owner),
    route("PATCH", ADMIN_ACP_AGENT, Class::Owner),
    route("DELETE", ADMIN_ACP_AGENT, Class::Owner),
    route("GET", ADMIN_MCP, Class::Owner),
    route("POST", ADMIN_MCP, Class::Owner),
    route("POST", ADMIN_MCP_TEST, Class::Owner),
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
    route("DELETE", RIGHTS_APP, Class::Owner),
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
    route("GET", BAR, Class::Owner),
    route("PUT", BAR, Class::Owner),
    route("GET", BAR_BADGES, Class::Owner),
    route("POST", BAR_SEEN, Class::Owner),
    route("GET", APPS, Class::Owner),
    route("GET", APP, Class::Owner),
    route("POST", APP_VIEW, Class::Owner),
    route("POST", APP_PRESS, Class::Owner),
    route("POST", APP_RETRY, Class::Owner),
    route("POST", APP_TRIGGER, Class::Owner),
    route("POST", APP_MESSAGES, Class::Owner),
    route("POST", APP_BACK, Class::Owner),
    route("POST", APP_REMOVAL, Class::Owner),
    route("GET", APP_EXPORT, Class::Owner),
    route("GET", APP_TABLE, Class::Owner),
    route("GET", ASIDE, Class::Owner),
    route("GET", ASIDE_EXPORT, Class::Owner),
    route("GET", ASIDE_TABLE, Class::Owner),
    route("POST", ASIDE_ERASE, Class::Owner),
    route("POST", ASIDE_RESTORE, Class::Owner),
    route("POST", APP_FILES, Class::Owner),
    route("GET", APP_MEDIA, Class::Owner),
    route("POST", APP_PAGE_OPEN, Class::Owner),
    route("GET", APP_PAGE, Class::Owner),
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
    route("POST", PERSONA_RESTORE, Class::Owner),
    route("GET", PERSONA_CHANGES, Class::Owner),
    route("GET", PERSONA_UPDATES, Class::Owner),
    route("POST", PERSONA_UPDATE, Class::Owner),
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
    route("POST", QUESTION, Class::Owner),
    route("GET", EVENTS, Class::Read),
    route("GET", SKILLS, Class::Read),
    route("GET", CONTEXT, Class::Read),
];

fn handler(route: &Route) -> MethodRouter<HostState> {
    match (route.method, route.path) {
        ("GET", "/") => get(page::page),
        ("GET", "/assets/{*path}") => get(page::asset),
        ("GET", "/api/v1/health") => get(session::health),
        ("GET", "/api/v1/health/detail") => get(session::health_detail),
        ("POST", PAIR_EXCHANGE) => post(session::exchange),
        ("GET", SIGN_IN) => get(sign_in::ways),
        ("POST", SIGN_IN_PASSWORD) => {
            post(sign_in::with_password).layer(DefaultBodyLimit::max(sign_in::MAX_BODY))
        }
        ("POST", SIGN_IN_OIDC) => post(sign_in::oidc::start),
        ("GET", SIGN_IN_OIDC_CALLBACK) => get(sign_in::oidc::callback),
        ("GET", "/api/v1/session") => get(session::session),
        ("POST", "/api/v1/logout") => post(session::logout),
        ("GET", "/api/v1/tasks") => get(tasks::tasks),
        ("POST", "/api/v1/tasks") => post(tasks::create_task),
        ("GET", "/api/v1/tasks/{id}") => get(tasks::task),
        ("GET", AUTO_TASKS) => get(auto_tasks::status),
        ("PATCH", "/api/v1/tasks/{id}") => patch(tasks::edit_task),
        ("POST", "/api/v1/tasks/{id}/done") => post(tasks::finish_task),
        ("POST", "/api/v1/tasks/{id}/start") => post(tasks::start_task),
        ("POST", "/api/v1/tasks/{id}/relaunch") => post(tasks::relaunch_task),
        ("POST", "/api/v1/tasks/{id}/stop") => post(tasks::stop_task),
        ("GET", "/api/v1/questions") => get(questions::list),
        ("POST", "/api/v1/questions/{id}") => post(questions::answer),
        ("GET", "/api/v1/reminders") => get(reminders::list),
        ("POST", "/api/v1/reminders") => post(reminders::create),
        ("POST", "/api/v1/reminders/{id}/cancel") => post(reminders::cancel),
        ("GET", "/api/v1/reminder-firings") => get(reminders::firings),
        ("POST", "/api/v1/reminder-firings/{id}/ack") => post(reminders::acknowledge),
        ("GET", "/api/v1/scheduled-tasks") => get(scheduled_tasks::list),
        ("POST", "/api/v1/scheduled-tasks") => post(scheduled_tasks::create),
        ("POST", "/api/v1/scheduled-tasks/{id}/stop") => post(scheduled_tasks::stop),
        ("GET", DISPLAYS) => get(displays::list),
        ("POST", DISPLAYS) => post(displays::create),
        ("GET", DISPLAY_OFFER) => get(displays::offered),
        ("PATCH", DISPLAY) => patch(displays::change),
        ("DELETE", DISPLAY) => delete(displays::remove),
        ("POST", DISPLAY_REFRESH) => post(displays::refresh),
        ("GET", PROPOSALS) => get(proposals::list),
        ("GET", PROPOSAL) => get(proposals::one),
        ("POST", PROPOSAL_ANSWER) => post(proposals::answer),
        ("PUT", PROPOSAL_SECRET) => put(proposals::secret),
        ("POST", PROPOSAL_PREVIEW) => post(simulation::preview),
        ("POST", PROPOSAL_TEST_CASES) => post(simulation::test_cases),
        ("GET", "/api/v1/workflows") => get(workflows::list),
        ("GET", "/api/v1/workflows/{id}") => get(workflows::detail),
        ("GET", "/api/v1/workflows/{id}/definition") => get(workflows::definition),
        ("GET", WORKFLOW_PAUSE) => get(workflows::read_pause),
        ("POST", WORKFLOW_PAUSE) => post(workflows::pause),
        ("POST", WORKFLOW_RESUME) => post(workflows::resume),
        ("GET", WORKFLOW_RETIREMENT) => get(workflows::read_retirement),
        ("POST", WORKFLOW_RETIRE) => post(workflows::retire),
        ("POST", WORKFLOW_RESTORE) => post(workflows::restore),
        ("POST", WORKFLOW_RUN) => post(workflows::run_now),
        ("GET", WORKFLOW_VERSIONS) => get(workflows::versions),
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
        ("POST", ADMIN_MCP_TEST) => post(mcp::test),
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
        ("POST", WORKFLOW_ROLLBACK) => post(workflows::rollback),
        ("GET", RIGHTS) => get(rights::view),
        ("DELETE", RIGHTS_RULE) => delete(rights::withdraw_rule),
        ("DELETE", RIGHTS_APP) => delete(rights::withdraw_app),
        ("POST", RIGHTS_WITHDRAW) => post(rights::withdraw_right),
        ("GET", "/api/v1/runs") => get(workflows::runs),
        ("GET", "/api/v1/runs/{id}") => get(workflows::run),
        ("GET", RUN_CANCELLATION) => get(workflows::read_cancellation),
        ("POST", RUN_CANCEL) => post(workflows::cancel),
        ("POST", "/api/v1/events") => post(sources::submit),
        ("GET", "/api/v1/outages") => get(sources::outages),
        ("GET", "/api/v1/sources") => get(sources::sources),
        ("POST", "/api/v1/sources/{id}/stop") => post(sources::stop_source),
        ("GET", "/api/v1/sources/webhook") => get(sources::status),
        ("POST", "/api/v1/sources/webhook") => post(sources::create_webhook),
        ("POST", "/api/v1/sources/webhook/stop") => post(sources::stop),
        ("GET", BAR) => get(bar::get),
        ("PUT", BAR) => put(bar::put),
        ("GET", BAR_BADGES) => get(bar::badges),
        ("POST", BAR_SEEN) => post(bar::seen),
        ("GET", APPS) => get(apps::list),
        ("GET", APP) => get(apps::detail),
        ("POST", APP_VIEW) => post(apps::view),
        ("POST", APP_PRESS) => post(apps::press),
        ("POST", APP_RETRY) => post(apps::retry),
        ("POST", APP_TRIGGER) => post(apps::trigger),
        ("POST", APP_MESSAGES) => post(apps::messages),
        ("POST", APP_BACK) => post(apps::back),
        ("POST", APP_REMOVAL) => post(apps::removal),
        ("GET", APP_EXPORT) => get(apps::export),
        ("GET", APP_TABLE) => get(apps::export_table),
        ("GET", ASIDE) => get(apps::aside),
        ("GET", ASIDE_EXPORT) => get(apps::aside_export),
        ("GET", ASIDE_TABLE) => get(apps::aside_table),
        ("POST", ASIDE_ERASE) => post(apps::aside_erase),
        ("POST", ASIDE_RESTORE) => post(apps::aside_restore),
        ("POST", APP_FILES) => {
            // Room past the limit, so that the refusal names the file.
            let limit = crate::apps::MAX_BINARY + (1 << 20);
            post(apps::file).layer(DefaultBodyLimit::max(limit))
        }
        ("GET", APP_MEDIA) => get(apps::media),
        ("POST", APP_PAGE_OPEN) => post(apps::open_page),
        ("GET", APP_PAGE) => get(apps::page),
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
        ("POST", PERSONA_RESTORE) => post(persona_lifecycle::restore),
        ("GET", PERSONA_CHANGES) => get(persona_lifecycle::changes),
        ("GET", PERSONA_UPDATES) => get(persona_definition::updates),
        ("POST", PERSONA_UPDATE) => post(persona_definition::answer_update),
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
        ("POST", QUESTION) => post(conversations::answer_question),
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
        .layer(middleware::from_fn(no_store_api))
        .layer(from_fn_with_state(state.clone(), known_client))
        // Outermost: a request under another name learns nothing, not even which paths exist.
        .layer(from_fn_with_state(
            state.clone(),
            no_authentication::own_names_only,
        ))
        .with_state(state)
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
