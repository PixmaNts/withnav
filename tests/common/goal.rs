//! A session with a `/goal`, its scripted models, and what the goal check left behind.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::Instant;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};
use withnav::server::AppState;
use withnav::session::goal_check::LOG_FILE;

use super::server::{
    TestServerConfig, collect_until_live, send_text, stored_events, temp_workspace, wait_for,
};
use super::sse::{sse_response, text_chunk, tool_calls_chunk};
use super::talk::Talk;

/// The model of the metacognition layer.
pub const META: &str = "meta-model";

pub struct Env {
    _tmp: tempfile::TempDir,
    pub state: AppState,
    pub ws: PathBuf,
    pub server: MockServer,
    pub log: PathBuf,
    /// The directory of the server's settings file.
    pub config: PathBuf,
}

/// A server whose cognition first gives the `script` answers, one per request, in order, with
/// every tool call allowed, then "done: all tests pass", and whose metacognition answers `meta`
/// (when `layer` assigns it).
pub async fn scripted_env(
    meta: ResponseTemplate,
    layer: bool,
    script: Vec<ResponseTemplate>,
) -> Env {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .and(body_partial_json(json!({ "model": META })))
        .respond_with(meta)
        .with_priority(1)
        .mount(&server)
        .await;
    let scripted = !script.is_empty();
    for answer in script {
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(answer)
            .up_to_n_times(1)
            .with_priority(2)
            .mount(&server)
            .await;
    }
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(sse_response(&[&text_chunk("done: all tests pass")]))
        .mount(&server)
        .await;
    let (tmp, ws) = temp_workspace();
    let mut config = TestServerConfig::mock(tmp.path(), &server.uri());
    if scripted {
        config = config.allow_everything();
    }
    if layer {
        config = config.extra_alias("metacognition", META);
    }
    let state = config.state();
    let log = tmp.path().join("data").join(LOG_FILE);
    let config = tmp.path().join("cfg");
    Env {
        _tmp: tmp,
        state,
        ws,
        server,
        log,
        config,
    }
}

/// One assistant message calling `bash` once per command, in order.
pub fn bash_calls(commands: &[impl AsRef<str>]) -> ResponseTemplate {
    let calls: Vec<(String, Value)> = commands
        .iter()
        .enumerate()
        .map(|(n, command)| (format!("call{n}"), json!({ "command": command.as_ref() })))
        .collect();
    let calls: Vec<(&str, &str, Value)> = calls
        .iter()
        .map(|(id, args)| (id.as_str(), "bash", args.clone()))
        .collect();
    sse_response(&[&tool_calls_chunk(&calls)])
}

pub async fn goal(state: &AppState, id: ulid::Ulid, arguments: &str) {
    let out = state.run_command(id, "goal", arguments).await.unwrap();
    assert!(out.ok, "/goal {arguments}: {out:?}");
}

/// Runs one turn to its end and returns the `turn_id` of its `turn.end`.
pub async fn turn(state: &AppState, id: ulid::Ulid, text: &str) -> String {
    let sub = state.follow(id).await;
    send_text(state, id, text).await;
    let events = collect_until_live(sub, |e| e.kind == "turn.end").await;
    let end = events.iter().rev().find(|e| e.kind == "turn.end").unwrap();
    end.payload["turn_id"].as_str().unwrap().to_string()
}

/// The goal checks written to the log.
pub fn lines(log: &Path) -> Vec<Value> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).expect("one JSON object per line"))
        .collect()
}

pub async fn wait_lines(log: &Path, n: usize) -> Vec<Value> {
    wait_for(&format!("{n} goal check lines"), || lines(log).len() >= n).await;
    lines(log)
}

async fn requests(server: &MockServer) -> impl Iterator<Item = Value> {
    server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .map(|r| serde_json::from_slice::<Value>(&r.body).unwrap())
}

/// The bodies of the requests sent to the cognition model, oldest first.
pub async fn cognition_requests(server: &MockServer) -> Vec<Value> {
    requests(server)
        .await
        .filter(|body| body["model"] != META)
        .collect()
}

/// The bodies of the requests sent to the metacognition model.
pub async fn meta_requests(server: &MockServer) -> Vec<Value> {
    requests(server)
        .await
        .filter(|body| body["model"] == META)
        .collect()
}

pub fn is_goal_check(payload: &Value) -> bool {
    payload["name"] == "goal_check"
}

/// The `goal_check` results a session published, oldest first.
pub async fn published(state: &AppState, id: ulid::Ulid) -> Vec<Value> {
    stored_events(state, id, "command.result")
        .await
        .into_iter()
        .map(|e| e.payload)
        .filter(is_goal_check)
        .collect()
}

/// Waits until `n` results are published (the event is stored a moment after the log line).
pub async fn wait_published(state: &AppState, id: ulid::Ulid, n: usize) -> Vec<Value> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let results = published(state, id).await;
        if results.len() >= n {
            return results;
        }
        assert!(Instant::now() < deadline, "no {n} published goal checks");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
