#![cfg(feature = "test-support")]
//! What a conversation says about Instinct: nothing when the layer is not configured, the
//! reason when it is configured and cannot run.

use std::time::Duration;

use serde_json::{Value, json};
use withnav::bus::event::EventEnvelope;

mod common;
use common::TestEnv as Env;
use common::server::{TestServerConfig, captain_command};
use common::sse::{
    http_sse, spawn_capturing_provider, sse_body, text_response as done, tool_calls_chunk,
};

/// The events of one turn whose command asks for permission, the point where the permission
/// flow consults Instinct. `instinct` is the model assigned to the layer in `config.json`.
async fn turn(instinct: Option<&str>) -> Vec<EventEnvelope> {
    let env = Env::new();
    let provider = spawn_capturing_provider(vec![
        http_sse(&sse_body(&[&tool_calls_chunk(&[(
            "b1",
            "bash",
            json!({"command": "true"}),
        )])])),
        done("ok"),
    ])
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
    let id = state.create_session(&env.ws, None, false).await.unwrap();
    state.send(captain_command(id, "go".into())).await.unwrap();
    let events = tokio::time::timeout(Duration::from_secs(20), async {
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
    .expect("the command asks for permission");
    state.close_session(id).await.unwrap();
    events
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
