use std::{
    env,
    net::SocketAddr,
    sync::{Arc, Mutex},
};

use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value as JsonValue, json};

mod engine;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Workflow {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub schema: JsonValue,
    pub steps: Vec<Step>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Step {
    pub id: String,
    pub when: Option<String>,
    pub tool: String,
    pub args: JsonValue,
}

#[derive(Clone, Debug, Serialize)]
pub struct AppState {
    pub workflows: Vec<Workflow>,
    pub outbox: Vec<JsonValue>,
    pub tasks: Vec<JsonValue>,
    pub trace: Vec<JsonValue>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            workflows: engine::examples(),
            outbox: vec![],
            tasks: vec![],
            trace: vec![],
        }
    }
}

#[derive(Clone)]
struct Shared(Arc<Mutex<AppState>>);

#[derive(Deserialize)]
struct RunRequest {
    kind: String,
    payload: JsonValue,
    workflows: Vec<Workflow>,
}

async fn state(State(shared): State<Shared>) -> Json<AppState> {
    Json(shared.0.lock().expect("state lock poisoned").clone())
}

async fn run(State(shared): State<Shared>, Json(request): Json<RunRequest>) -> Json<AppState> {
    let mut state = shared.0.lock().expect("state lock poisoned");
    if request.workflows.is_empty() {
        state.trace.clear();
        state
            .trace
            .push(json!({"status":"error","message":"workflow list must not be empty"}));
        let snapshot = json!({"status":"final_state","outbox":state.outbox,"tasks":state.tasks});
        state.trace.push(snapshot);
    } else {
        state.workflows = request.workflows;
        engine::run(&mut state, &request.kind, &request.payload);
    }
    Json(state.clone())
}

async fn page() -> impl IntoResponse {
    (
        StatusCode::OK,
        [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")],
        include_str!("page.html"),
    )
        .into_response()
}

fn app(shared: Shared) -> Router {
    Router::new()
        .route("/", get(page))
        .route("/api/state", get(state))
        .route("/api/run", post(run))
        .with_state(shared)
}

#[tokio::main]
async fn main() {
    let port = env::var("ASSISTANT_POC_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8787);
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("bind loopback listener");
    axum::serve(
        listener,
        app(Shared(Arc::new(Mutex::new(AppState::default())))),
    )
    .await
    .expect("serve prototype");
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invoice_then_receipt_smoke() {
        let mut state = AppState::default();
        engine::run(
            &mut state,
            "invoice",
            &json!({"amount": 125, "vendor":"Acme"}),
        );
        let notify = state.trace.iter().find(|e| e["tool"] == "notify").unwrap();
        assert_eq!(notify["condition_result"], true);
        assert_eq!(notify["condition"], "fields.amount >= 100");
        assert_eq!(notify["args"]["owner"], "owner");
        assert_eq!(notify["args"]["text"], "Invoice received");
        assert_eq!(notify["output"]["delivered"], true);
        assert_eq!(notify["condition_result"], true);
        assert_eq!(state.outbox.len(), 1);
        assert_eq!(state.tasks.len(), 1);
        assert_eq!(state.tasks[0]["title"], "Invoice review");
        let create_task = state
            .trace
            .iter()
            .find(|e| e["tool"] == "create_task")
            .unwrap();
        assert_eq!(create_task["args"]["title"], "Invoice review");
        assert_eq!(create_task["output"]["id"], "task-1");
        assert_eq!(create_task["args"]["vendor"], "Acme");
        engine::run(
            &mut state,
            "invoice",
            &json!({"amount": 50, "vendor":"Acme"}),
        );
        assert_eq!(state.trace[0]["condition_result"], false);
        assert_eq!(state.trace[0]["status"], "skipped");
        assert_eq!(state.trace[0]["condition"], "fields.amount >= 100");
        assert_eq!(state.trace.last().unwrap()["status"], "final_state");
        assert_eq!(state.outbox.len(), 1);
        engine::run(
            &mut state,
            "invoice",
            &json!({"amount":"invalid","vendor":"Acme"}),
        );
        assert_eq!(state.trace[0]["status"], "error");
        assert_eq!(state.trace.last().unwrap()["status"], "final_state");
        let id = state.tasks[0]["id"].clone();
        engine::run(&mut state, "receipt", &json!({"task_id": id}));
        assert_eq!(state.tasks[0]["status"], "done");
        let complete = state
            .trace
            .iter()
            .find(|e| e["status"] == "completed" && e["tool"] == "complete_task")
            .unwrap();
        assert_eq!(complete["output"]["status"], "done");
        assert_eq!(state.trace.last().unwrap()["status"], "final_state");
    }
}
