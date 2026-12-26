//! The editor context: creating a session with `editor: true`
//! uses its explicitly assigned build model and sends the cognition role prompt as a
//! SECOND system message after the agent loop's own contract — observed on
//! the wire as the request the provider receives (wiremock).
//!
//! Also the conversation-feed seam: a feed shared with the AppState means
//! a navigator session registers itself, captain events build the digest,
//! and a wake posted through the feed lands as a navigator-sourced
//! `message.received` that drives a real turn — queued behind a pending
//! `ask` when the cognition is yielded, delivered right after the Captain's
//! answer. The same holds for an editor flow's `wake` posted through the
//! feed's flow poster: it starts a turn on an idle conversation and is held
//! behind a pending `ask` or permission request.

use std::path::Path;
use std::time::Duration;

use serde_json::Value;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer};

use withnav::server::AppState;

mod common;
use common::server::{TestServerConfig, collect_until, send_text, wait_for};
use common::sse::{sse_response, wait_for_request};

fn test_state(tmp: &Path, base_url: &str) -> AppState {
    test_state_with_feed(tmp, base_url, None)
}

#[tokio::test]
async fn navigator_child_delivers_normally_without_joining_the_conversation_feed() {
    let server = MockServer::start().await;
    let done =
        r#"{"choices":[{"index":0,"delta":{"content":"child result"},"finish_reason":"stop"}]}"#;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(sse_response(&[done]))
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let feed = withnav::navigator::ConversationFeed::new();
    let state = test_state_with_feed(tmp.path(), &server.uri(), Some(feed.clone()));
    let ws = tmp.path().join("ws");
    std::fs::create_dir(&ws).unwrap();
    let parent = state.create_session(&ws, None, true).await.unwrap();
    let subscription = state.subscribe(parent, None).await.unwrap();
    send_text(&state, parent, "inspect with a child").await;
    collect_until(subscription, |event| event.kind == "turn.end").await;
    let subscription = state.subscribe(parent, None).await.unwrap();
    let child = state
        .service()
        .create_child_session(parent, "vigie", "inspect child")
        .await
        .unwrap();
    let events = collect_until(subscription, |event| {
        event.kind == "message.received" && event.payload["source"] == "subagent"
    })
    .await;
    assert!(events.iter().any(|event| event.kind == "subagent.done"));
    assert_eq!(feed.active_session(), Some(parent));
    let requests = server.received_requests().await.unwrap();
    let child_body: Value = requests
        .iter()
        .map(|request| serde_json::from_slice::<Value>(&request.body).unwrap())
        .find(|body| {
            body["messages"].as_array().unwrap().iter().any(|message| {
                message["content"]
                    .as_str()
                    .is_some_and(|text| text.contains("inspect child"))
            })
        })
        .unwrap();
    let tools: Vec<_> = child_body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|tool| tool["function"]["name"].as_str())
        .collect();
    for tool in ["task", "steer_subagent", "decide_subagent", "intent"] {
        assert!(!tools.contains(&tool), "child {child} cannot use {tool}");
    }
    assert!(!state.history().meta(child).await.unwrap().unwrap().editor);
    assert!(
        !child_body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| { message["content"] == withnav::navigator::COGNITION_PROMPT })
    );
    state.close_all().await;
}

fn test_state_with_feed(
    tmp: &Path,
    base_url: &str,
    conversation: Option<withnav::navigator::ConversationFeed>,
) -> AppState {
    TestServerConfig::mock(tmp, base_url)
        .model_alias("cognition", "mock-opus")
        .assigned_navigator_state_with_conversation(conversation)
}

// Given a session created with editor context against a scripted
// wiremock provider
// When a message is posted and the turn completes
// Then the request the provider received carries TWO system messages — the
//      agent loop's own contract FIRST, COGNITION_PROMPT SECOND — before
//      the user message; the session resolved the `cognition` alias; and the
//      `intent` tool is offered (no conversation feed is involved).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn editor_context_sends_the_pair_programmer_prompt_as_second_system_message() {
    let server = MockServer::start().await;
    let done =
        r#"{"choices":[{"index":0,"delta":{"content":"guide answer"},"finish_reason":"stop"}]}"#;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .and(header("authorization", "Bearer test-key"))
        .respond_with(sse_response(&[done]))
        .expect(1)
        .mount(&server)
        .await;

    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().to_path_buf();
    let state = test_state(&root, &server.uri());
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws).expect("ws dir");

    let id = state
        .create_session(&ws, None, true)
        .await
        .expect("create navigator session");
    assert_eq!(
        state.session_summary(id).await.expect("summary").model,
        "mock/mock-opus",
        "the editor context uses the configured build model"
    );
    let sub = state.subscribe(id, None).await.expect("subscribe");

    // Post the message through the same route core POST /messages uses.
    let ack = send_text(&state, id, "hello there").await;
    assert!(ack.accepted);

    let events = collect_until(sub, |e| e.kind == "turn.end").await;
    assert!(
        events
            .iter()
            .any(|e| e.kind == "turn.end" && e.payload["outcome"] == "done"),
        "the scripted turn completed: {:?}",
        events.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>()
    );

    // The wire request: the cognition prompt rides as the SECOND system
    // message, behind the agent loop's own contract, ahead of the user turn.
    let requests = server.received_requests().await;
    let requests = requests.expect("wiremock retains requests");
    assert_eq!(requests.len(), 1, "exactly one provider call");
    let body: Value =
        serde_json::from_slice(&requests[0].body).expect("request body is the chat request");
    assert_eq!(body["model"], "mock-opus");
    let messages = body["messages"].as_array().expect("messages array");
    let roles: Vec<&str> = messages
        .iter()
        .map(|m| m["role"].as_str().unwrap_or(""))
        .collect();
    let system_count = roles.iter().filter(|r| **r == "system").count();
    assert_eq!(
        system_count, 2,
        "two system messages (loop contract + cognition role): {roles:?}"
    );
    assert_eq!(messages[0]["role"], "system", "loop contract first");
    assert_eq!(messages[1]["role"], "system", "cognition prompt second");
    let role = messages[1]["content"].as_str().unwrap();
    assert!(role.starts_with("You are Nav · The Navigator"));
    assert!(role.ends_with(withnav::navigator::COGNITION_PROMPT));
    assert_eq!(messages[2]["role"], "user");
    assert_eq!(messages[2]["content"], "hello there");
    let tools: Vec<&str> = body["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .filter_map(|t| t["function"]["name"].as_str())
        .collect();
    assert!(tools.contains(&"intent"), "intent tool offered: {tools:?}");
    for tool in ["task", "steer_subagent", "decide_subagent"] {
        assert!(tools.contains(&tool), "root tool {tool}: {tools:?}");
    }
}

/// A fresh subscription: replay (the whole retained history) then live, in
/// the same shape `collect_until` drains.
async fn subscribe(state: &AppState, id: ulid::Ulid) -> withnav::session::Subscription {
    state.subscribe(id, None).await.expect("subscribe")
}

/// Stored history is authoritative even if a fast turn finished before
/// subscription. Match the message's own turn, not an earlier Captain's end.
async fn wait_for_completed_message_turn(
    state: &AppState,
    id: ulid::Ulid,
    source: &str,
    content: &str,
) -> Vec<withnav::bus::event::EventEnvelope> {
    let mut seen = Vec::new();
    let result = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let sub = subscribe(state, id).await;
            if let withnav::bus::ResumeOutcome::Replay(events) = sub.replay {
                seen = events;
                let message = seen.iter().find(|e| {
                    e.kind == "message.received"
                        && e.payload["source"] == source
                        && e.payload["content"] == content
                });
                if let Some(message) = message
                    && let Some(start) = seen
                        .iter()
                        .find(|e| e.kind == "turn.start" && e.seq > message.seq)
                    && seen.iter().any(|e| {
                        e.kind == "turn.end"
                            && e.seq > start.seq
                            && e.payload["turn_id"] == start.payload["turn_id"]
                            && e.payload["outcome"] == "done"
                    })
                {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(
        result.is_ok(),
        "timed out waiting for {source} message's completed turn; seen: {seen:?}"
    );
    seen
}

// Given a navigator conversation with one completed captain turn, stopped
// When it is resumed under a feed that never saw it
// Then the feed's digest holds that turn (captain and cognition), and no
//      `TurnEnded` is announced for it: replay rebuilds, it does not announce
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resumed_feed_rebuilds_without_announcing_old_turns() {
    let server = MockServer::start().await;
    let done = r#"{"choices":[{"index":0,"delta":{"content":"agreed, scope it locally"},"finish_reason":"stop"}]}"#;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(sse_response(&[done]))
        .mount(&server)
        .await;

    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().to_path_buf();
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws).expect("ws dir");
    let state = TestServerConfig::mock(&root, &server.uri())
        .model_alias("cognition", "mock-opus")
        .history_db(root.join("sessions.db"))
        .assigned_navigator_state_with_conversation(Some(
            withnav::navigator::ConversationFeed::new(),
        ));

    let id = state
        .create_session(&ws, None, true)
        .await
        .expect("create navigator session");
    let sub = state.subscribe(id, None).await.expect("subscribe");
    send_text(&state, id, "scope the auth removal").await;
    collect_until(sub, |e| e.kind == "turn.end").await;
    state.close_session(id).await.expect("close");

    // A second state over the same database: its feed has never seen the
    // conversation.
    let feed = withnav::navigator::ConversationFeed::new();
    let resumed_state = TestServerConfig::mock(&root, &server.uri())
        .model_alias("cognition", "mock-opus")
        .history_db(root.join("sessions.db"))
        .assigned_navigator_state_with_conversation(Some(feed.clone()));
    let mut announced = feed.subscribe();
    let (resumed_id, resumed) = resumed_state
        .create_or_resume_session(&ws, None, false, Some(id))
        .await
        .expect("resume");
    assert_eq!((resumed_id, resumed), (id, true));

    let mut digest = String::new();
    for _ in 0..40 {
        digest = feed.digest();
        if digest.contains("agreed, scope it locally") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        digest.contains("captain: scope the auth removal"),
        "{digest}"
    );
    assert!(
        digest.contains("cognition: agreed, scope it locally"),
        "{digest}"
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        announced.try_recv().is_err(),
        "the replayed turn is not announced"
    );
}

/// Posts `text` as an editor flow's `wake` to the feed's active conversation,
/// the path the navigator's flow effects use.
fn flow_wake(feed: &withnav::navigator::ConversationFeed, text: &str) -> Result<(), String> {
    let target = feed.snapshot().target.expect("an active conversation");
    feed.post_targeted_flow_note(&target, text.into(), "review".into(), "run".into(), true)
}

// Given a navigator conversation whose last turn is over
// When an editor flow posts a wake
// Then it starts a new turn whose provider request carries the note
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flow_wake_on_an_idle_conversation_starts_a_turn() {
    let server = MockServer::start().await;
    let done = r#"{"choices":[{"index":0,"delta":{"content":"noted"},"finish_reason":"stop"}]}"#;
    let wake_guard = Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .and(wiremock::matchers::body_string_contains("this edit drifts"))
        .respond_with(sse_response(&[done]))
        .with_priority(1)
        .expect(1..)
        .mount_as_scoped(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(sse_response(&[done]))
        .with_priority(5)
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().to_path_buf();
    let feed = withnav::navigator::ConversationFeed::new();
    let state = test_state_with_feed(&root, &server.uri(), Some(feed.clone()));
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws).expect("ws dir");
    let id = state.create_session(&ws, None, true).await.expect("create");

    assert!(feed.snapshot().target.is_none(), "no Captain message yet");
    send_text(&state, id, "add an auth remove command").await;
    wait_for_completed_message_turn(&state, id, "user:http", "add an auth remove command").await;
    wait_for("the Captain message to activate the session", || {
        feed.snapshot().target.is_some()
    })
    .await;

    assert_eq!(
        flow_wake(&feed, "wake: this edit drifts from the intent"),
        Ok(())
    );
    let requests = wait_for_request(&wake_guard, Duration::from_secs(20)).await;
    let body: Value = serde_json::from_slice(&requests[0].body).expect("json body");
    let last_user = body["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .rev()
        .find(|m| m["role"] == "user")
        .expect("a user message");
    let text = last_user["content"].as_str().expect("content");
    assert!(text.contains("this edit drifts from the intent"), "{text}");
    assert!(text.contains("<untrusted-flow-note>"), "{text}");
}

// Given a cognition that yields on `ask`
// When an editor flow posts a wake while the cognition waits on the Captain
// Then the wake starts no turn: the Captain's next message answers the ask
//      as the TOOL result and the wake reaches the provider after it; a
//      second wake inside the cooldown is refused, never queued
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flow_wake_while_the_cognition_yields_is_held_behind_the_ask_answer() {
    let server = MockServer::start().await;
    let ask = r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"ask_1","function":{"name":"ask","arguments":"{\"question\":\"remove which scope?\"}"}}]},"finish_reason":"tool_calls"}]}"#;
    let done = r#"{"choices":[{"index":0,"delta":{"content":"done"},"finish_reason":"stop"}]}"#;
    let wake_guard = Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .and(wiremock::matchers::body_string_contains("first wake"))
        .respond_with(sse_response(&[done]))
        .with_priority(3)
        .expect(1..)
        .mount_as_scoped(&server)
        .await;
    for (body, marker, priority) in [
        (done, "the local scope", 4u8),
        (ask, "add an auth remove command", 5),
    ] {
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .and(wiremock::matchers::body_string_contains(marker.to_string()))
            .respond_with(sse_response(&[body]))
            .with_priority(priority)
            .mount(&server)
            .await;
    }
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().to_path_buf();
    let feed = withnav::navigator::ConversationFeed::new();
    let state = test_state_with_feed(&root, &server.uri(), Some(feed.clone()));
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws).expect("ws dir");
    let id = state.create_session(&ws, None, true).await.expect("create");

    let sub = subscribe(&state, id).await;
    send_text(&state, id, "add an auth remove command").await;
    collect_until(sub, |e| {
        e.kind == "agent.state" && e.payload["to"] == "yielded"
    })
    .await;
    wait_for("the feed to see agent.yield", || {
        feed.is_waiting_on_captain()
    })
    .await;

    assert_eq!(flow_wake(&feed, "first wake"), Ok(()));
    assert_eq!(
        flow_wake(&feed, "second wake"),
        Err("wake cooldown".to_string())
    );
    // Holding a flow wake publishes no event (a flow note never becomes a
    // `message.received`), so this check can only give a wrongly started
    // turn time to reach the provider. The ordering check below backs it:
    // in the request that carries the wake, the Captain's answer is already
    // the ask's tool result, which a turn started by the wake could not hold.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let before: Vec<_> = server.received_requests().await.expect("wiremock retains");
    assert!(
        !before
            .iter()
            .any(|r| String::from_utf8_lossy(&r.body).contains("first wake")),
        "the held wake started no turn while the ask was open"
    );

    send_text(&state, id, "the local scope").await;
    let requests = wait_for_request(&wake_guard, Duration::from_secs(20)).await;
    let body: Value = serde_json::from_slice(&requests[0].body).expect("json body");
    let messages = body["messages"].as_array().expect("messages");
    let text = |m: &Value| m["content"].as_str().unwrap_or("").to_string();
    let answer_at = messages
        .iter()
        .position(|m| {
            m["role"] == "tool"
                && m["tool_call_id"] == "ask_1"
                && text(m).contains("the local scope")
        })
        .expect("the Captain's answer became the ask tool result");
    let wake_at = messages
        .iter()
        .position(|m| m["role"] == "user" && text(m).contains("first wake"))
        .expect("the wake as a user message");
    assert!(
        answer_at < wake_at,
        "the answer precedes the wake: {messages:?}"
    );
    assert!(
        !messages.iter().any(|m| text(m).contains("second wake")),
        "the refused wake never reaches the provider"
    );
}

// Given a navigator conversation whose cognition waits on a permission request
// When an editor flow posts a wake
// Then the runtime holds it and the request stays open; once the Captain
//      answers and the turn ends, the wake is delivered
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flow_wake_never_cancels_an_open_permission_request() {
    let server = MockServer::start().await;
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().canonicalize().expect("canonical");
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws).expect("ws dir");
    let target = ws.join("note.txt");
    let write = serde_json::json!({"choices": [{"index": 0, "finish_reason": "tool_calls",
    "delta": {"tool_calls": [{"index": 0, "id": "w1", "function": {
        "name": "write",
        "arguments": serde_json::json!({"path": target, "content": "x"}).to_string(),
    }}]}}]})
    .to_string();
    let done = r#"{"choices":[{"index":0,"delta":{"content":"ok"},"finish_reason":"stop"}]}"#;
    let wake_guard = Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .and(wiremock::matchers::body_string_contains(
            "a wake while asking",
        ))
        .and(wiremock::matchers::body_string_contains(
            "\"role\":\"tool\"",
        ))
        .respond_with(sse_response(&[done]))
        .with_priority(2)
        .expect(1..)
        .mount_as_scoped(&server)
        .await;
    for (body, marker, priority) in [
        (done, "\"role\":\"tool\"", 3u8),
        (write.as_str(), "write the note", 5),
    ] {
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .and(wiremock::matchers::body_string_contains(marker.to_string()))
            .respond_with(sse_response(&[body]))
            .with_priority(priority)
            .mount(&server)
            .await;
    }
    let feed = withnav::navigator::ConversationFeed::new();
    let state = test_state_with_feed(&root, &server.uri(), Some(feed.clone()));
    let id = state.create_session(&ws, None, true).await.expect("create");

    send_text(&state, id, "write the note").await;
    let requested = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let sub = subscribe(&state, id).await;
            if let withnav::bus::ResumeOutcome::Replay(all) = sub.replay
                && let Some(found) = all.into_iter().find(|e| e.kind == "permission.requested")
            {
                break found;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the write must reach its permission request");
    let request_id: ulid::Ulid = requested.payload["request_id"]
        .as_str()
        .and_then(|id| id.parse().ok())
        .expect("request id");
    wait_for("the Captain message to activate the session", || {
        feed.snapshot().target.is_some()
    })
    .await;
    assert_eq!(flow_wake(&feed, "a wake while asking"), Ok(()));
    // Holding the wake publishes no event to wait on, so the check below
    // gives a wrongly delivered wake time to cancel the request. Backing it:
    // the request carrying the wake must also carry a tool result (the
    // permission's answer), and the allowed write must have happened.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let sub = subscribe(&state, id).await;
    let withnav::bus::ResumeOutcome::Replay(all) = sub.replay else {
        panic!("expected a replay");
    };
    assert!(
        !all.iter().any(|e| e.kind == "permission.resolved"),
        "the request is still open"
    );

    state
        .answer_permission(
            id,
            request_id,
            withnav::agent::permissions::PermissionDecision::AllowOnce,
        )
        .await
        .expect("answer");
    let requests = wait_for_request(&wake_guard, Duration::from_secs(20)).await;
    assert!(!requests.is_empty());
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "x");
}
