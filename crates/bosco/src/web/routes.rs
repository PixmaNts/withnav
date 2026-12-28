//! Every route the host mounts, each declared once with its method, path, class and handler, and
//! the router built from that list alone: a path or method outside it answers `404 not_found`.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::handler::Handler;
use axum::http::Method;
use axum::middleware::{self, Next, from_fn_with_state};
use axum::response::Response;
use axum::routing::{MethodRouter, delete, get, patch, post, put};
use withnav_harness::session::attachments::MAX_IMAGE_BYTES;

use super::guard::{guarded, known_client, no_store_api};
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

struct Declared(Route, MethodRouter<HostState>);

impl Class {
    fn route(
        self,
        method: &'static str,
        path: &'static str,
        handler: MethodRouter<HostState>,
    ) -> Declared {
        let route = Route {
            method,
            path,
            class: self,
        };
        Declared(route, handler)
    }

    fn get<T: 'static>(self, path: &'static str, handler: impl Handler<T, HostState>) -> Declared {
        self.route("GET", path, get(handler))
    }

    fn post<T: 'static>(self, path: &'static str, handler: impl Handler<T, HostState>) -> Declared {
        self.route("POST", path, post(handler))
    }

    fn put<T: 'static>(self, path: &'static str, handler: impl Handler<T, HostState>) -> Declared {
        self.route("PUT", path, put(handler))
    }

    fn patch<T: 'static>(
        self,
        path: &'static str,
        handler: impl Handler<T, HostState>,
    ) -> Declared {
        self.route("PATCH", path, patch(handler))
    }

    fn delete<T: 'static>(
        self,
        path: &'static str,
        handler: impl Handler<T, HostState>,
    ) -> Declared {
        self.route("DELETE", path, delete(handler))
    }
}

impl Declared {
    /// Its own body limit: every other route keeps axum's 2 MiB.
    fn limit(self, bytes: usize) -> Self {
        Self(self.0, self.1.layer(DefaultBodyLimit::max(bytes)))
    }
}

use Class::{Owner, OwnerAct, Public, Read, Source};

/// The paths the request budgets and the identity provider's callback name too.
pub(super) const PAIR_EXCHANGE: &str = "/api/v1/pair/exchange";
pub(super) const SIGN_IN_PASSWORD: &str = "/api/v1/sign-in/password";
pub(super) const SIGN_IN_OIDC: &str = "/api/v1/sign-in/oidc";
pub(super) const SIGN_IN_OIDC_CALLBACK: &str = "/api/v1/sign-in/oidc/callback";

/// Every route the host mounts. Nothing else is reachable.
pub fn routes() -> Vec<Route> {
    table().map(|Declared(route, _)| route).collect()
}

fn table() -> impl Iterator<Item = Declared> {
    [
        entry(),
        tasks(),
        schedules(),
        displays_and_proposals(),
        workflows(),
        models_and_secrets(),
        administration(),
        sign_in_settings(),
        outside_services(),
        rights_and_sources(),
        bar_and_apps(),
        personas(),
        conversations(),
        conversation_files(),
    ]
    .into_iter()
    .flatten()
}

fn entry() -> Vec<Declared> {
    vec![
        Public.get("/", page::page),
        Public.get("/assets/{*path}", page::asset),
        Public.get("/api/v1/health", session::health),
        Read.get("/api/v1/health/detail", session::health_detail),
        Public.post(PAIR_EXCHANGE, session::exchange),
        Public.get("/api/v1/sign-in", sign_in::ways),
        Public
            .post(SIGN_IN_PASSWORD, sign_in::with_password)
            .limit(sign_in::MAX_BODY),
        Public.post(SIGN_IN_OIDC, sign_in::oidc::start),
        Public.get(SIGN_IN_OIDC_CALLBACK, sign_in::oidc::callback),
        Read.get("/api/v1/session", session::session),
        Owner.post("/api/v1/logout", session::logout),
    ]
}

fn tasks() -> Vec<Declared> {
    vec![
        Read.get("/api/v1/tasks", tasks::list),
        Owner.post("/api/v1/tasks", tasks::create),
        Read.get("/api/v1/tasks/{id}", tasks::detail),
        Read.get("/api/v1/auto-tasks", auto_tasks::status),
        Owner.patch("/api/v1/tasks/{id}", tasks::edit),
        Owner.post("/api/v1/tasks/{id}/done", tasks::finish),
        Owner.post("/api/v1/tasks/{id}/start", tasks::start),
        Owner.post("/api/v1/tasks/{id}/relaunch", tasks::relaunch),
        Owner.post("/api/v1/tasks/{id}/stop", tasks::stop),
        Owner.get("/api/v1/questions", questions::list),
        Owner.post("/api/v1/questions/{id}", questions::answer),
    ]
}

fn schedules() -> Vec<Declared> {
    vec![
        Read.get("/api/v1/reminders", reminders::list),
        Owner.post("/api/v1/reminders", reminders::create),
        Owner.post("/api/v1/reminders/{id}/cancel", reminders::cancel),
        Read.get("/api/v1/reminder-firings", reminders::firings),
        Owner.post("/api/v1/reminder-firings/{id}/ack", reminders::acknowledge),
        Read.get("/api/v1/scheduled-tasks", scheduled_tasks::list),
        Owner.post("/api/v1/scheduled-tasks", scheduled_tasks::create),
        Owner.post("/api/v1/scheduled-tasks/{id}/stop", scheduled_tasks::stop),
    ]
}

fn displays_and_proposals() -> Vec<Declared> {
    vec![
        Read.get("/api/v1/displays", displays::list),
        Owner.post("/api/v1/displays", displays::create),
        Owner.get("/api/v1/displays/offer", displays::offered),
        Owner.patch("/api/v1/displays/{id}", displays::change),
        Owner.delete("/api/v1/displays/{id}", displays::remove),
        Owner.post("/api/v1/displays/{id}/refresh", displays::refresh),
        Owner.get("/api/v1/proposals", proposals::list),
        Owner.get("/api/v1/proposals/{id}", proposals::one),
        Owner.post("/api/v1/proposals/{id}/answer", proposals::answer),
        Owner.put("/api/v1/proposals/{id}/secret", proposals::secret),
        Owner.post("/api/v1/proposals/{id}/preview", simulation::preview),
        Owner.post("/api/v1/proposals/{id}/test-cases", simulation::test_cases),
    ]
}

fn workflows() -> Vec<Declared> {
    vec![
        Read.get("/api/v1/workflows", workflows::list),
        Read.get("/api/v1/workflows/{id}", workflows::detail),
        Owner.get("/api/v1/workflows/{id}/definition", workflows::definition),
        Owner.get("/api/v1/workflows/{id}/pause", workflows::read_pause),
        Owner.post("/api/v1/workflows/{id}/pause", workflows::pause),
        Owner.post("/api/v1/workflows/{id}/resume", workflows::resume),
        Owner.get(
            "/api/v1/workflows/{id}/retirement",
            workflows::read_retirement,
        ),
        Owner.post("/api/v1/workflows/{id}/retire", workflows::retire),
        Owner.post("/api/v1/workflows/{id}/restore", workflows::restore),
        Owner.post("/api/v1/workflows/{id}/run", workflows::run_now),
        Read.get("/api/v1/workflows/{id}/versions", workflows::versions),
        Owner.post("/api/v1/workflows/{id}/rollback", workflows::rollback),
        Read.get("/api/v1/runs", workflows::runs),
        Read.get("/api/v1/runs/{id}", workflows::run),
        Owner.get(
            "/api/v1/runs/{id}/cancellation",
            workflows::read_cancellation,
        ),
        Owner.post("/api/v1/runs/{id}/cancel", workflows::cancel),
    ]
}

fn models_and_secrets() -> Vec<Declared> {
    vec![
        Read.get("/api/v1/admin", admin::state),
        Owner.post("/api/v1/admin/catalogue", admin::write_catalogue),
        Owner.post("/api/v1/admin/assignments", admin::write_assignments),
        Owner.post("/api/v1/admin/providers/{id}/key", admin::store_key),
        Owner.post("/api/v1/admin/providers/{id}/key/clear", admin::clear_key),
        Owner.get("/api/v1/admin/secrets", admin::list_secrets),
        Owner.put("/api/v1/admin/secrets/{name}", admin::put_secret),
        Owner.delete("/api/v1/admin/secrets/{name}", admin::delete_secret),
        OwnerAct.get("/api/v1/admin/providers/{id}/models", admin::discover),
        Owner.get("/api/v1/admin/presets", admin::presets),
        Owner.post(
            "/api/v1/admin/models/{alias}/capability-suggestion",
            admin::capability_suggestion,
        ),
        Owner.post(
            "/api/v1/admin/models/{alias}/replace-preview",
            admin::replace_preview,
        ),
        Owner.post("/api/v1/admin/models/{alias}/replace", admin::replace),
        Owner.post(
            "/api/v1/admin/models/{alias}/decision-test",
            admin::decision_test,
        ),
        Owner.post(
            "/api/v1/admin/models/replace/{token}/undo",
            admin::replace_undo,
        ),
        Owner.post("/api/v1/admin/providers/{id}/test", admin::test),
        Read.get("/api/v1/admin/models/usage", admin::usage),
    ]
}

fn administration() -> Vec<Declared> {
    vec![
        Owner.get("/api/v1/admin/restart", restart::get),
        Owner.post("/api/v1/admin/restart", restart::post),
        Owner.delete("/api/v1/admin/restart", restart::delete),
        Owner.get("/api/v1/admin/settings", settings::get),
        Owner.put("/api/v1/admin/settings", settings::put),
        Owner.get("/api/v1/admin/conversations", settings::get_conversations),
        Owner.put("/api/v1/admin/conversations", settings::put_conversations),
        Owner.get("/api/v1/admin/public-access", settings::get_public_access),
        Owner.put("/api/v1/admin/public-access", settings::put_public_access),
        Owner.get("/api/v1/admin/timezone", settings::get_time_zone),
        Owner.put("/api/v1/admin/timezone", settings::put_time_zone),
        Owner.get("/api/v1/admin/retention", settings::get_retention),
        Owner.put("/api/v1/admin/retention", settings::put_retention),
        Owner.get("/api/v1/admin/backups", backups::list),
        Owner.post("/api/v1/admin/backups", backups::create),
        Owner.put("/api/v1/admin/backups", settings::put_backups),
        Owner.delete("/api/v1/admin/backups/{name}", backups::delete),
        OwnerAct.get("/api/v1/admin/update", update::view),
        Owner.post("/api/v1/admin/update/install", update::install),
        Owner.get("/api/v1/admin/update/status", update::status),
    ]
}

fn sign_in_settings() -> Vec<Declared> {
    let limit = sign_in::MAX_BODY;
    vec![
        Owner.get("/api/v1/admin/devices", devices::list),
        Owner.delete("/api/v1/admin/devices/{id}", devices::disconnect),
        Owner.post("/api/v1/admin/devices/links", devices::mint),
        Owner.delete("/api/v1/admin/devices/links/{id}", devices::cancel),
        Owner.post(
            "/api/v1/admin/devices/disconnect-others",
            devices::disconnect_others,
        ),
        Owner.get("/api/v1/admin/sign-in", sign_in::state),
        Owner
            .put("/api/v1/admin/sign-in/password", sign_in::set_password)
            .limit(limit),
        Owner
            .post("/api/v1/admin/sign-in/password/off", sign_in::password_off)
            .limit(limit),
        Owner
            .put("/api/v1/admin/sign-in/oidc", sign_in::oidc::save)
            .limit(limit),
        Owner
            .post("/api/v1/admin/sign-in/oidc/check", sign_in::oidc::check)
            .limit(limit),
        Owner
            .post("/api/v1/admin/sign-in/oidc/link", sign_in::oidc::link)
            .limit(limit),
        Owner
            .post("/api/v1/admin/sign-in/oidc/off", sign_in::oidc::off)
            .limit(limit),
    ]
}

fn outside_services() -> Vec<Declared> {
    vec![
        Owner.get("/api/v1/admin/acp-agents", acp::get),
        Owner.post("/api/v1/admin/acp-agents", acp::create),
        Owner.post("/api/v1/admin/acp-agents-test", acp::test),
        Owner.put("/api/v1/admin/acp-agents/{id}", acp::replace),
        Owner.patch("/api/v1/admin/acp-agents/{id}", acp::toggle),
        Owner.delete("/api/v1/admin/acp-agents/{id}", acp::remove),
        Owner.get("/api/v1/admin/mcp", mcp::get),
        Owner.post("/api/v1/admin/mcp", mcp::create),
        Owner.post("/api/v1/admin/mcp-test", mcp::test),
        Owner.put("/api/v1/admin/mcp/{id}", mcp::replace),
        Owner.patch("/api/v1/admin/mcp/{id}", mcp::toggle),
        Owner.delete("/api/v1/admin/mcp/{id}", mcp::remove),
        Owner.get("/api/v1/admin/telegram", telegram::get),
        Owner.put("/api/v1/admin/telegram", telegram::put),
        Owner.put("/api/v1/admin/telegram/token", telegram::put_token),
        Owner.delete("/api/v1/admin/telegram/token", telegram::delete_token),
        Owner.post("/api/v1/admin/telegram/test", telegram::test),
        Owner.post("/api/v1/admin/telegram/detect", telegram::detect),
    ]
}

fn rights_and_sources() -> Vec<Declared> {
    vec![
        Owner.get("/api/v1/admin/rights", rights::view),
        Owner.delete("/api/v1/admin/rights/rules/{id}", rights::withdraw_rule),
        Owner.delete("/api/v1/admin/rights/apps/{id}", rights::withdraw_app),
        Owner.post(
            "/api/v1/admin/rights/workflows/{id}/withdraw",
            rights::withdraw_right,
        ),
        Source.post("/api/v1/events", sources::submit),
        Read.get("/api/v1/outages", sources::outages),
        Read.get("/api/v1/sources", sources::list),
        Owner.post("/api/v1/sources/{id}/stop", sources::stop_source),
        Read.get("/api/v1/sources/webhook", sources::webhook),
        Owner.post("/api/v1/sources/webhook", sources::create_webhook),
        Owner.post("/api/v1/sources/webhook/stop", sources::stop_webhook),
    ]
}

fn bar_and_apps() -> Vec<Declared> {
    vec![
        Owner.get("/api/v1/bar", bar::get),
        Owner.put("/api/v1/bar", bar::put),
        Owner.get("/api/v1/bar/badges", bar::badges),
        Owner.post("/api/v1/bar/seen", bar::seen),
        Owner.get("/api/v1/apps", apps::list),
        Owner.get("/api/v1/apps/{id}", apps::detail),
        Owner.post("/api/v1/apps/{id}/view", apps::view),
        Owner.post("/api/v1/apps/{id}/press", apps::press),
        Owner.post("/api/v1/apps/{id}/retry", apps::retry),
        Owner.post("/api/v1/apps/{id}/trigger", apps::trigger),
        Owner.post("/api/v1/apps/{id}/messages", apps::messages),
        Owner.post("/api/v1/apps/{id}/back", apps::back),
        Owner.post("/api/v1/apps/{id}/removal", apps::removal),
        Owner.get("/api/v1/apps/{id}/export", apps::export),
        Owner.get("/api/v1/apps/{id}/export/{table}", apps::export_table),
        Owner.get("/api/v1/apps-aside", apps::aside),
        Owner.get("/api/v1/apps-aside/{folder}/export", apps::aside_export),
        Owner.get(
            "/api/v1/apps-aside/{folder}/export/{table}",
            apps::aside_table,
        ),
        Owner.post("/api/v1/apps-aside/{folder}/erase", apps::aside_erase),
        Owner.post("/api/v1/apps-aside/{folder}/restore", apps::aside_restore),
        // Room past the limit, so that the refusal names the file.
        Owner
            .post("/api/v1/app-files", apps::file)
            .limit(crate::apps::MAX_BINARY + (1 << 20)),
        Owner.get("/api/v1/app-media/{key}", apps::media),
        Owner.post("/api/v1/apps/{id}/page", apps::open_page),
        Owner.get("/api/v1/app-page/{token}", apps::page),
    ]
}

fn personas() -> Vec<Declared> {
    vec![
        Read.get("/api/v1/personas", conversations::personas),
        Read.get("/api/v1/personas/{persona}/tools", conversations::tools),
        Owner.get(
            "/api/v1/personas/{persona}/workflow-tools",
            conversations::workflow_tools,
        ),
        Read.get("/api/v1/personas/{persona}/models", conversations::models),
        OwnerAct.get(
            "/api/v1/personas/{persona}/definition",
            persona_definition::get,
        ),
        Owner.put(
            "/api/v1/personas/{persona}/definition",
            persona_definition::put,
        ),
        Owner.post("/api/v1/personas/{persona}/pause", persona_lifecycle::pause),
        Owner.post(
            "/api/v1/personas/{persona}/resume",
            persona_lifecycle::resume,
        ),
        Owner.get(
            "/api/v1/personas/{persona}/deletion",
            persona_lifecycle::view,
        ),
        Owner.post(
            "/api/v1/personas/{persona}/deletion",
            persona_lifecycle::delete,
        ),
        Owner.post(
            "/api/v1/personas/{persona}/restore",
            persona_lifecycle::restore,
        ),
        Owner.get("/api/v1/persona-changes", persona_lifecycle::changes),
        Owner.get("/api/v1/persona-updates", persona_definition::updates),
        Owner.post(
            "/api/v1/personas/{persona}/update",
            persona_definition::answer_update,
        ),
        Owner.get(
            "/api/v1/personas/{persona}/files",
            conversation_attachments::used,
        ),
    ]
}

fn conversations() -> Vec<Declared> {
    vec![
        Owner.get("/api/v1/conversations/search", conversation_search::search),
        Read.get(
            "/api/v1/personas/{persona}/conversations",
            conversations::list,
        ),
        Owner.post(
            "/api/v1/personas/{persona}/conversations",
            conversations::create,
        ),
        Read.get(
            "/api/v1/personas/{persona}/conversations/{id}",
            conversations::get,
        ),
        Owner.delete(
            "/api/v1/personas/{persona}/conversations/{id}",
            conversations::delete,
        ),
        Owner.post(
            "/api/v1/personas/{persona}/conversations/{id}/messages",
            conversations::send,
        ),
        Owner.post(
            "/api/v1/personas/{persona}/conversations/{id}/stop",
            conversations::stop,
        ),
        Owner.post(
            "/api/v1/personas/{persona}/conversations/{id}/model",
            conversations::select_model,
        ),
        Owner.post(
            "/api/v1/personas/{persona}/conversations/{id}/questions/{question_id}",
            conversations::answer_question,
        ),
        Read.get(
            "/api/v1/personas/{persona}/conversations/{id}/events",
            conversations::events,
        ),
        Read.get(
            "/api/v1/personas/{persona}/conversations/{id}/skills",
            conversations::skills,
        ),
        Read.get(
            "/api/v1/personas/{persona}/conversations/{id}/context",
            conversations::context,
        ),
    ]
}

fn conversation_files() -> Vec<Declared> {
    vec![
        Owner
            .post(
                "/api/v1/personas/{persona}/conversations/{id}/attachments",
                conversation_attachments::upload_image,
            )
            .limit(MAX_IMAGE_BYTES),
        Owner.get(
            "/api/v1/personas/{persona}/conversations/{id}/attachments/{attachment}",
            conversation_attachments::read_image,
        ),
        Owner
            .post(
                "/api/v1/personas/{persona}/conversations/{id}/files",
                conversation_attachments::attach_file,
            )
            .limit(MAX_FILE_BYTES),
        Owner.delete(
            "/api/v1/personas/{persona}/conversations/{id}/files",
            conversation_attachments::remove_file,
        ),
    ]
}

/// The host's router, built from the table.
pub fn router(state: HostState) -> Router {
    // One method router per path, so a path declared for two methods (a conversation's GET and
    // DELETE) carries both, each behind its own class.
    let mut paths = BTreeMap::<_, (MethodRouter<HostState>, Vec<Method>)>::new();
    for Declared(route, handler) in table() {
        let (methods, declared) = paths.entry(route.path).or_default();
        *methods = std::mem::take(methods).merge(guarded(route.class, handler, &state));
        declared.push(route.method.parse().expect("a valid method"));
    }
    let mut router = Router::new();
    for (path, (methods, declared)) in paths {
        // Outermost, so it runs before the class's checks: axum answers HEAD with the GET
        // handler, which would make HEAD a mounted method the table never declared.
        let declared: Arc<[Method]> = declared.into();
        let only_declared = from_fn_with_state(declared, declared_method);
        router = router.route(path, methods.layer(only_declared));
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
