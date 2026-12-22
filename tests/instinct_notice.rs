#![cfg(feature = "test-support")]
//! What a conversation says about Instinct: nothing when the layer is not configured, the
//! reason when it is configured and cannot run.

use std::time::Duration;

use serde_json::{Value, json};
use withnav::bus::event::EventEnvelope;
use withnav::server::AppState;

mod common;
use common::TestEnv as Env;
use common::server::{TestServerConfig, captain_command};
use common::sse::{http_sse, spawn_responding_provider, sse_body, tool_calls_chunk};

/// A server whose model answers every request with a command, which asks for permission: the
/// point where the permission flow consults Instinct. `instinct` is the model assigned to the
/// layer in `config.json`.
async fn server(env: &Env, instinct: Option<&str>) -> AppState {
    let provider = spawn_responding_provider(8, |_, _| {
        http_sse(&sse_body(&[&tool_calls_chunk(&[(
            "b1",
            "bash",
            json!({"command": "true"}),
        )])]))
    })
    .await;
    let state = TestServerConfig::mock(&env.root, &provider.url)
        .rules_home(&env.root.join("home"))
        .state();
    if let Some(model) = instinct {
        let path = env.root.join("cfg/config.json");
        let mut settings: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        settings["layers"]["instinct"] = json!(model);
        std::fs::write(&path, settings.to_string()).unwrap();
    }
    state
}

/// The events of a session once its command waits for the Captain's answer.
async fn asked(state: &AppState, id: ulid::Ulid) -> Vec<EventEnvelope> {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let subscription = state.subscribe(id, None).await.unwrap();
            let withnav::bus::ResumeOutcome::Replay(events) = subscription.replay else {
                panic!("expected a replay");
            };
            if events.iter().any(|e| e.kind == "permission.requested") {
                return events;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the command asks for permission")
}

/// A new conversation of the same workspace, up to its first question.
async fn conversation(state: &AppState, env: &Env) -> Vec<EventEnvelope> {
    let id = state.create_session(&env.ws, None, false).await.unwrap();
    state.send(captain_command(id, "go".into())).await.unwrap();
    let events = asked(state, id).await;
    state.close_session(id).await.unwrap();
    events
}

async fn turn(instinct: Option<&str>) -> Vec<EventEnvelope> {
    let env = Env::new();
    conversation(&server(&env, instinct).await, &env).await
}

fn flow_notices(events: &[EventEnvelope]) -> usize {
    events
        .iter()
        .filter(|e| e.payload["name"] == "flow_notice")
        .count()
}

fn about_instinct(events: &[EventEnvelope]) -> Vec<Value> {
    events
        .iter()
        .filter(|e| e.kind == "command.result")
        .map(|e| e.payload.clone())
        .filter(|p| p.to_string().to_lowercase().contains("instinct"))
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_instinct_layer_that_is_not_configured_raises_no_notice() {
    assert_eq!(about_instinct(&turn(None).await), Vec::<Value>::new());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_configured_instinct_layer_that_cannot_run_says_why() {
    let notices = about_instinct(&turn(Some("gateway/absent")).await);
    let flow = notices
        .iter()
        .find(|p| p["name"] == "flow_notice")
        .expect("a flow notice");
    assert_eq!(flow["ok"], false);
    let error = flow["error"]
        .as_str()
        .expect("the notice carries its reason");
    assert!(
        error.starts_with("Instinct cannot run: ") && error.contains("gateway/absent"),
        "{error}"
    );
    let watchdog: Vec<_> = notices.iter().filter(|p| p["name"] == "watchdog").collect();
    assert_eq!(watchdog.len(), 1, "announced once: {watchdog:?}");
    let watchdog = watchdog[0];
    let message = watchdog["data"]["message"].as_str().unwrap();
    assert!(
        message.starts_with("Instinct cannot run: ")
            && message.contains("gateway/absent")
            && message.contains("500-step cap"),
        "{message}"
    );
}

// A subagent's call can be the first that Instinct fails to judge, and nobody reads the
// subagent's own stream: its parent's conversation must say so. An outage is remembered for the
// whole workspace, and a conversation opened meanwhile must hear of it too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_conversation_hears_once_of_a_failure_first_met_by_a_subagent() {
    let env = Env::new();
    let state = server(&env, Some("gateway/absent")).await;
    let parent = state.create_session(&env.ws, None, false).await.unwrap();
    let child = state
        .create_child_session(parent, "mousse", "look")
        .await
        .unwrap();
    assert_eq!(flow_notices(&asked(&state, child).await), 0);
    // The parent's stream shows the question of its subagent, after the notice.
    assert_eq!(flow_notices(&asked(&state, parent).await), 1);

    assert_eq!(flow_notices(&conversation(&state, &env).await), 1);
    state.close_all().await;
}
