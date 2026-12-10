//! PROTOTYPE: the assistant-poc HTTP server: the axum routes over the application services of
//! `assistant-poc-app`, the start-up wiring and the embedded pages.

use std::{env, net::SocketAddr};

use assistant_poc_app::{App, Decision, ErrorKind, ProposeRequest, ReadRequest, Reply, RunRequest};
use assistant_poc_model::Model;
use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::IntoResponse,
    routing::{get, post},
};
use serde_json::Value as JsonValue;

#[cfg(test)]
mod api_tests;

type Answer = (StatusCode, Json<JsonValue>);

/// Sends a service's reply: 200 with its body, or the failure's status with the failure's body.
fn answer(reply: Reply) -> Answer {
    match reply {
        Ok(body) => (StatusCode::OK, Json(body)),
        Err(failure) => (status(failure.kind), Json(failure.body)),
    }
}

fn status(kind: ErrorKind) -> StatusCode {
    match kind {
        ErrorKind::BadRequest => StatusCode::BAD_REQUEST,
        ErrorKind::NotFound => StatusCode::NOT_FOUND,
        ErrorKind::Conflict => StatusCode::CONFLICT,
        ErrorKind::Internal => StatusCode::INTERNAL_SERVER_ERROR,
        ErrorKind::BadGateway => StatusCode::BAD_GATEWAY,
        ErrorKind::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
    }
}

async fn state(State(app): State<App>) -> Json<JsonValue> {
    Json(app.view())
}

async fn run(State(app): State<App>, Json(request): Json<RunRequest>) -> Answer {
    answer(app.run(request))
}

async fn task_done(State(app): State<App>, Path(id): Path<String>) -> Answer {
    answer(app.set_task(&id, true))
}

async fn task_reopen(State(app): State<App>, Path(id): Path<String>) -> Answer {
    answer(app.set_task(&id, false))
}

async fn propose(State(app): State<App>, Json(request): Json<ProposeRequest>) -> Answer {
    answer(app.propose(request).await)
}

async fn conversation(State(app): State<App>) -> Answer {
    answer(app.conversation())
}

async fn approve(State(app): State<App>, Json(decision): Json<Decision>) -> Answer {
    answer(app.decide(decision, true))
}

async fn refuse(State(app): State<App>, Json(decision): Json<Decision>) -> Answer {
    answer(app.decide(decision, false))
}

async fn workflow_enable(State(app): State<App>, Path(id): Path<String>) -> Answer {
    answer(app.set_workflow(&id, true))
}

async fn workflow_disable(State(app): State<App>, Path(id): Path<String>) -> Answer {
    answer(app.set_workflow(&id, false))
}

async fn read_mail(State(app): State<App>, Json(request): Json<ReadRequest>) -> Answer {
    answer(app.read_mail(request).await)
}

/// Takes the raw body: no body, `{}` and `{"workflow_id"}` are all valid.
async fn replay(State(app): State<App>, body: Bytes) -> Answer {
    answer(app.replay(&body))
}

async fn digest(State(app): State<App>) -> Answer {
    answer(app.digest().await)
}

/// Takes the raw body, so that a missing model answers 503 whatever the body.
async fn ask(State(app): State<App>, body: Bytes) -> Answer {
    answer(app.ask(&body).await)
}

async fn reclassify(State(app): State<App>, Path(id): Path<String>) -> Answer {
    answer(app.reclassify(&id).await)
}

async fn page() -> impl IntoResponse {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        include_str!("../web/dist-single/index.html"),
    )
        .into_response()
}

async fn legacy_page() -> impl IntoResponse {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        include_str!("page.html"),
    )
        .into_response()
}

fn app(app: App) -> Router {
    Router::new()
        .route("/", get(page))
        .route("/legacy", get(legacy_page))
        .route("/api/state", get(state))
        .route("/api/run", post(run))
        .route("/api/propose", post(propose))
        .route("/api/conversation", get(conversation))
        .route("/api/approve", post(approve))
        .route("/api/refuse", post(refuse))
        .route("/api/read-mail", post(read_mail))
        .route("/api/replay", post(replay))
        .route("/api/digest", post(digest))
        .route("/api/ask", post(ask))
        .route("/api/mails/{id}/reclassify", post(reclassify))
        .route("/api/tasks/{id}/done", post(task_done))
        .route("/api/tasks/{id}/reopen", post(task_reopen))
        .route("/api/workflows/{id}/enable", post(workflow_enable))
        .route("/api/workflows/{id}/disable", post(workflow_disable))
        .layer(middleware::from_fn(no_store))
        .with_state(app)
}

async fn no_store(request: Request, next: Next) -> impl IntoResponse {
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

#[tokio::main]
async fn main() {
    let port = env::var("ASSISTANT_POC_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8790);
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("bind loopback listener");
    let model = Model::from_env();
    // Refuse to start rather than run on state that would vanish or diverge from the file.
    let mut shared = assistant_poc_store::default_path()
        .and_then(|path| {
            eprintln!("assistant-poc: state file {}", path.display());
            assistant_poc_store::Store::open(&path)
        })
        .map_err(|error| error.to_string())
        .and_then(|store| App::open(store, model, None))
        .unwrap_or_else(|error| {
            eprintln!("assistant-poc: cannot use the state file: {error}");
            std::process::exit(1);
        });
    // Read after the state file, as before the split, so that a refused state file stops the
    // server before any mail configuration message.
    shared.mail_config = assistant_poc_app::config_from_env();
    // The coordinator is a separate process; its routes reach the page through this listener so
    // that the page stays on one origin. Without its directories the routes answer 404.
    let bound_port = listener.local_addr().map_or(port, |addr| addr.port());
    let mut router = app(shared.clone());
    match assistant_poc_coordinator::CoordinatorDirs::user() {
        Ok(dirs) => {
            match assistant_poc_coordinator::proxy::Link::new(&dirs, bound_port) {
                Ok(link) => router = router.merge(assistant_poc_coordinator::proxy::router(link)),
                Err(error) => eprintln!("assistant-poc: coordinator routes disabled: {error:#}"),
            }
            // The coordinator's MCP bridge over this same App: read-only tools under /mcp,
            // reachable only with the bridge token from the coordinator's 0600 file and never
            // from a page.
            match assistant_poc_coordinator::bridge::load_or_create_token(&dirs) {
                Ok(token) => {
                    router = router.merge(assistant_poc_coordinator::bridge::router(
                        shared, token, bound_port,
                    ));
                }
                Err(error) => {
                    eprintln!("assistant-poc: coordinator MCP bridge disabled: {error:#}")
                }
            }
        }
        Err(error) => eprintln!("assistant-poc: coordinator routes disabled: {error:#}"),
    }
    axum::serve(listener, router)
        .await
        .expect("serve prototype");
}
