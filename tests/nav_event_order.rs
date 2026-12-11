#![cfg(feature = "test-support")]
//! WithNav's public event order, pinned through the session service for the paths a host's
//! tool policy could touch: a yolo turn, a permission question answered once with a sibling
//! held behind it, a rule that allows and one that denies, an `ask` that yields while a sibling
//! waits, and a stopped conversation's bypass. Each list is the whole ordered stream of one
//! conversation with ids and times left out: a change here is a change in what every WithNav
//! client sees.

use std::time::Duration;

use serde_json::{Value, json};

use withnav::bus::event::EventEnvelope;
use withnav::permission::rules::Effect;
use withnav::provider::openai::ChatMessage;
use withnav::server::AppState;

mod common;
use common::TestEnv as Env;
use common::server::{TestServerConfig, captain_command};
use common::sse::{
    http_sse, spawn_capturing_provider, sse_body, text_response as done, tool_calls_chunk,
};

fn calls(calls: &[(&str, &str, Value)]) -> Vec<u8> {
    http_sse(&sse_body(&[&tool_calls_chunk(calls)]))
}

async fn all_events(state: &AppState, id: ulid::Ulid) -> Vec<EventEnvelope> {
    let sub = state.subscribe(id, None).await.expect("subscribe");
    match sub.replay {
        withnav::bus::ResumeOutcome::Replay(all) => all,
        other => panic!("expected replay, got {other:?}"),
    }
}

async fn wait_kind(state: &AppState, id: ulid::Ulid, kind: &str, count: usize) {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let seen = all_events(state, id)
                .await
                .into_iter()
                .filter(|e| e.kind == kind)
                .count();
            if seen >= count {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("session {id}: no {count} `{kind}` events"));
}

/// One line per event: its kind, then the call, tool, answer and approval it carries.
fn shape(events: &[EventEnvelope]) -> Vec<String> {
    events
        .iter()
        .filter(|e| e.kind != "context.estimated")
        .map(|e| {
            let p = &e.payload;
            let mut line = e.kind.clone();
            for key in ["tool_call_id", "name", "tool", "resolution", "status"] {
                if let Some(value) = p.get(key).and_then(Value::as_str) {
                    line.push_str(&format!(" {key}={value}"));
                }
            }
            if let Some(by) = p["metadata"]["approved_by"].as_str() {
                line.push_str(&format!(" approved_by={by}"));
            }
            if let Some(by) = p["metadata"]["denied_by"].as_str() {
                line.push_str(&format!(" denied_by={by}"));
            }
            line
        })
        .collect()
}

fn yolo(env: &Env) {
    let settings = env.root.join("cfg/config.json");
    let mut document: Value =
        serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    document["yolo"] = json!(true);
    std::fs::write(&settings, document.to_string()).unwrap();
}

fn assert_shape(actual: &[String], expected: &[&str]) {
    assert_eq!(
        actual,
        expected,
        "actual order:\n{}",
        actual
            .iter()
            .map(|l| format!("        \"{l}\","))
            .collect::<Vec<_>>()
            .join("\n")
    );
}

// Given yolo on
// When the model writes a file and runs a command in one message
// Then both run in order, each says yolo, and no question is asked
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yolo_turn_keeps_its_event_order() {
    let env = Env::new();
    let target = env.ws.join("y.txt");
    let provider = spawn_capturing_provider(vec![
        calls(&[
            ("w1", "write", json!({"path": target, "content": "y"})),
            ("b1", "bash", json!({"command": "true"})),
        ]),
        done("ok"),
    ])
    .await;
    let state = TestServerConfig::mock(&env.root, &provider.url)
        .rules_home(&env.root.join("home"))
        .state();
    yolo(&env);
    let id = state.create_session(&env.ws, None, false).await.unwrap();
    state.send(captain_command(id, "go".into())).await.unwrap();
    wait_kind(&state, id, "task.done", 1).await;
    assert!(target.exists());
    assert_shape(&shape(&all_events(&state, id).await), YOLO);
    state.close_session(id).await.unwrap();
}

const YOLO: &[&str] = &[
    "session.start",
    "message.received",
    "command.result name=watchdog",
    "turn.start",
    "llm.response",
    "tool.pre_call tool_call_id=w1 name=write",
    "tool.post_call tool_call_id=w1 name=write status=ok approved_by=yolo",
    "tool.pre_call tool_call_id=b1 name=bash",
    "tool.post_call tool_call_id=b1 name=bash status=ok approved_by=yolo",
    "llm.response",
    "turn.end",
    "task.done status=done",
    "agent.state",
];

// Given no rule for writes, the default rule that allows a workspace read and a deny rule for bash
// When the model writes, reads and runs bash in one message, and the Captain allows the write once
// Then the write asks first, runs on the answer, and the read runs and bash is denied after it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answered_question_with_held_siblings_keeps_its_event_order() {
    let env = Env::new();
    let target = env.ws.join("a.txt");
    std::fs::write(env.ws.join("r.txt"), "r").unwrap();
    let provider = spawn_capturing_provider(vec![
        calls(&[
            ("w1", "write", json!({"path": target, "content": "a"})),
            ("r1", "read", json!({"path": env.ws.join("r.txt")})),
            ("b1", "bash", json!({"command": "true"})),
        ]),
        done("ok"),
    ])
    .await;
    let state = TestServerConfig::mock(&env.root, &provider.url)
        .rules_home(&env.root.join("home"))
        .rule("bash", "*", Effect::Deny)
        .state();
    let id = state.create_session(&env.ws, None, false).await.unwrap();
    state.send(captain_command(id, "go".into())).await.unwrap();
    wait_kind(&state, id, "permission.requested", 1).await;
    wait_kind(&state, id, "turn.end", 1).await;
    let requested = all_events(&state, id)
        .await
        .into_iter()
        .find(|e| e.kind == "permission.requested")
        .unwrap();
    let request: ulid::Ulid = requested.payload["request_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    state
        .answer_permission(
            id,
            request,
            withnav::agent::permissions::PermissionDecision::AllowOnce,
        )
        .await
        .unwrap();
    wait_kind(&state, id, "task.done", 1).await;
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "a");
    assert_shape(&shape(&all_events(&state, id).await), ANSWERED);
    state.close_session(id).await.unwrap();
}

const ANSWERED: &[&str] = &[
    "session.start",
    "message.received",
    "command.result name=watchdog",
    "turn.start",
    "llm.response",
    "command.result name=flow_notice",
    "permission.requested tool_call_id=w1 tool=write",
    "turn.end",
    "agent.state",
    "permission.resolved tool_call_id=w1 resolution=allow_once",
    "turn.start",
    "tool.pre_call tool_call_id=w1 name=write",
    "tool.post_call tool_call_id=w1 name=write status=ok approved_by=captain",
    "tool.pre_call tool_call_id=r1 name=read",
    "tool.post_call tool_call_id=r1 name=read status=ok approved_by=rule",
    "tool.pre_call tool_call_id=b1 name=bash",
    "tool.post_call tool_call_id=b1 name=bash status=denied denied_by=rule",
    "llm.response",
    "turn.end",
    "task.done status=done",
    "agent.state",
];

// Given every call allowed
// When the model asks the Captain a question and reads a file in the same message
// Then the turn yields on the question and the sibling read is settled as interrupted
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ask_with_a_sibling_keeps_its_event_order() {
    let env = Env::new();
    let provider = spawn_capturing_provider(vec![calls(&[
        ("r1", "read", json!({"path": env.ws.join("r.txt")})),
        ("q1", "ask", json!({"question": "which one?"})),
    ])])
    .await;
    let state = TestServerConfig::mock(&env.root, &provider.url)
        .rules_home(&env.root.join("home"))
        .allow_everything()
        .state();
    let id = state.create_session(&env.ws, None, false).await.unwrap();
    state.send(captain_command(id, "go".into())).await.unwrap();
    wait_kind(&state, id, "turn.end", 1).await;
    assert_shape(&shape(&all_events(&state, id).await), ASK);
    let yielded = all_events(&state, id)
        .await
        .into_iter()
        .find(|e| e.kind == "agent.yield")
        .unwrap();
    assert!(yielded.payload.to_string().contains("q1"), "{yielded:?}");
    let stored = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let stored = state.history().load(id).await.unwrap().unwrap();
            if stored
                .transcript
                .iter()
                .any(|m| matches!(m, ChatMessage::Tool { .. }))
            {
                return stored;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the settled sibling is stored");
    let tools: Vec<(String, String)> = stored
        .transcript
        .iter()
        .filter_map(|m| match m {
            ChatMessage::Tool {
                tool_call_id,
                content,
                ..
            } => Some((tool_call_id.clone(), content.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(tools.len(), 1, "{tools:?}");
    assert_eq!(tools[0].0, "r1");
    assert_eq!(tools[0].1, "interrupted: the call did not run");
    state.close_session(id).await.unwrap();
}

const ASK: &[&str] = &[
    "session.start",
    "message.received",
    "command.result name=watchdog",
    "turn.start",
    "llm.response",
    "agent.yield",
    "turn.end",
    "agent.state",
];

// Given a conversation whose bypass the Captain turned on, then stopped
// When the bypass is set on the stopped conversation, and when it is resumed
// Then the setter asks for a resume first, and the resume says bypass is off before anything runs
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_conversation_refuses_bypass_and_resumes_with_it_off() {
    use withnav::bus::runtime::bypass::BypassOrigin;
    let env = Env::new();
    let provider = spawn_capturing_provider(vec![]).await;
    let state = TestServerConfig::mock(&env.root, &provider.url)
        .rules_home(&env.root.join("home"))
        .state();
    let id = state.create_session(&env.ws, None, false).await.unwrap();
    state
        .set_bypass(id, true, BypassOrigin::Http)
        .await
        .unwrap();
    state.close_session(id).await.unwrap();
    assert!(matches!(
        state.set_bypass(id, true, BypassOrigin::Http).await,
        Err(withnav::error::ServerError::ResumeRequired)
    ));
    let (resumed, was_resumed) = state
        .create_or_resume_session(&env.ws, None, false, Some(id))
        .await
        .unwrap();
    assert!(was_resumed && resumed == id);
    let bypass: Vec<(bool, String)> = all_events(&state, id)
        .await
        .into_iter()
        .filter(|e| e.kind == "session.bypass")
        .map(|e| {
            (
                e.payload["enabled"].as_bool().unwrap(),
                e.payload["by"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        bypass,
        vec![
            (true, BypassOrigin::Http.by()),
            (false, BypassOrigin::Resume.by())
        ]
    );
    assert!(!state.session_summary(id).await.unwrap().bypass);
    state.close_session(id).await.unwrap();
}
