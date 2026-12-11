//! What a live session offers its model, read from the service: the same names, in the same
//! order, as the tools of the session's next provider request, after its agent's own policy;
//! nothing for a stopped session, which is never resumed to answer.

use std::time::Duration;

use serde_json::Value;

use withnav::server::AppState;

mod common;
use common::TestEnv as Env;
use common::server::{TestServerConfig, captain_command};
use common::sse::{http_sse, spawn_capturing_provider, sse_body, text_chunk};

fn text(reply: &str) -> Vec<u8> {
    http_sse(&sse_body(&[&text_chunk(reply)]))
}

fn offered(body: &str) -> Vec<String> {
    let request: Value = serde_json::from_str(body).unwrap();
    request["tools"]
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .map(|t| t["function"]["name"].as_str().unwrap().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

async fn turns_ended(state: &AppState, id: ulid::Ulid, count: usize) {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let sub = state.subscribe(id, None).await.unwrap();
            let ended = match sub.replay {
                withnav::bus::ResumeOutcome::Replay(all) => {
                    all.iter().filter(|e| e.kind == "turn.end").count()
                }
                other => panic!("{other:?}"),
            };
            if ended >= count {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the turn ended");
}

// Given a WithNav session
// When its tools are read before a turn, after the agent switches to one without a shell, and once stopped
// Then the live reads match the next request's tools exactly, and a stopped session has none
//      and stays stopped: no event is added and it is not resumed
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_advertised_tools_are_the_next_requests_and_none_once_stopped() {
    let env = Env::new();
    let provider = spawn_capturing_provider(vec![text("one"), text("two")]).await;
    let state = TestServerConfig::mock(&env.root, &provider.url)
        .chat_tools(128_000)
        .rules_home(&env.root.join("home"))
        .state();
    let agents = env.root.join("cfg/agents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::write(
        agents.join("no-bash.md"),
        "---\ndescription: No shell\nmode: primary\nmodel: mock/mock-model\ntools:\n  bash: false\n---\nWork without a shell.",
    )
    .unwrap();
    let id = state.create_session(&env.ws, None, false).await.unwrap();
    let before = state.advertised_tools(id).expect("live");
    state
        .send(captain_command(id, "first".into()))
        .await
        .unwrap();
    turns_ended(&state, id, 1).await;
    assert_eq!(before, offered(&provider.bodies()[0]));
    assert!(before.iter().any(|t| t == "write"), "{before:?}");

    assert!(state.run_command(id, "agent", "no-bash").await.unwrap().ok);
    let narrowed = state.advertised_tools(id).expect("live");
    let mut expected = before.clone();
    expected.retain(|t| t != "bash");
    assert_eq!(narrowed, expected);
    state
        .send(captain_command(id, "second".into()))
        .await
        .unwrap();
    turns_ended(&state, id, 2).await;
    assert_eq!(narrowed, offered(&provider.bodies()[1]));

    state.close_session(id).await.unwrap();
    let seq = state.session_summary(id).await.unwrap().current_seq;
    assert_eq!(state.advertised_tools(id), None);
    assert_eq!(state.session_summary(id).await.unwrap().current_seq, seq);
    assert_eq!(
        state.session_summary(id).await.unwrap().actor_state,
        "stopped"
    );
    assert_eq!(state.advertised_tools(ulid::Ulid::generate()), None);
    assert_eq!(provider.bodies().len(), 2);
}
