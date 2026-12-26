#![cfg(feature = "test-support")]
use serde_json::{Value, json};
use withnav::server::AppState;
mod common;
use common::deadline::{soon, within};
use common::server::TestServerConfig;
use common::sse::{request_matching, spawn_streaming_provider, text_chunk, tool_call_chunk};

fn body(request: &str) -> Value {
    serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap()
}

async fn await_outbox_entry(state: &AppState, parent: ulid::Ulid, child: ulid::Ulid) {
    tokio::time::timeout(common::deadline::WAIT, async {
        let sub = state.subscribe(parent, None).await.unwrap();
        let matches = |e: &withnav::bus::event::EventEnvelope| {
            e.kind == "subagent.done" && e.payload["child_session_id"] == child.to_string()
        };
        let withnav::bus::ResumeOutcome::Replay(events) = sub.replay else {
            panic!("parent {parent}: expected completion replay");
        };
        if !events.iter().any(matches) {
            let mut live = sub.live.expect("live parent");
            loop {
                let event = live.recv().await.expect("parent completion stream");
                if matches(&event) {
                    break;
                }
            }
        }
        let entries = state
            .history()
            .unconsumed_completions(parent)
            .await
            .unwrap();
        assert!(
            entries.iter().any(|entry| entry.0 == child),
            "child {child} outbox entry"
        );
    })
    .await
    .expect("child completion reaches the durable outbox");
}

#[tokio::test]
async fn budget_parked_child_claims_interrupt_once_after_owner_continue() {
    let mut provider = spawn_streaming_provider().await;
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    std::fs::create_dir(&ws).unwrap();
    let state = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128000)
        .allow_everything()
        .state();
    let parent = state.create_session(&ws, None, false).await.unwrap();
    let child = state
        .create_child_session(parent, "vigie", "original delegated task")
        .await
        .unwrap();
    for step in 0..withnav::agent::run_loop::max_steps() {
        let (_, stream) = soon(provider.requests.recv()).await;
        stream
            .send(tool_call_chunk(
                &format!("glob-{step}"),
                "glob",
                &json!({"pattern":"*"}),
            ))
            .unwrap();
        drop(stream);
    }
    common::server::collect_until(state.subscribe(child, None).await.unwrap(), |e| {
        e.kind == "turn.end"
    })
    .await;
    // Exhaustion wakes the parent independently; settle that request before
    // asserting that an interrupt cannot resume the child.
    let mut pending = Vec::new();
    let (notice, parent_stream) = request_matching(&mut provider.requests, &mut pending, |body| {
        body.contains("top-ups used 0/3")
    })
    .await;
    assert!(notice.contains("top-ups used 0/3"));
    parent_stream.send(text_chunk("noted")).unwrap();
    drop(parent_stream);
    state
        .steer_child(parent, child, "accepted budget replacement", true)
        .await
        .unwrap();
    assert!(
        provider.requests.try_recv().is_err(),
        "interrupt cannot renew budget"
    );
    state.continue_child(parent, child).await.unwrap();
    let (request, stream) = soon(provider.requests.recv()).await;
    let messages = body(&request)["messages"].as_array().unwrap().clone();
    assert_eq!(
        messages
            .iter()
            .filter(|m| m["content"] == "accepted budget replacement")
            .count(),
        1
    );
    stream.send(text_chunk("finished replacement")).unwrap();
    drop(stream);
    common::server::collect_until(state.subscribe(child, None).await.unwrap(), |e| {
        e.kind == "turn.end" && e.payload["outcome"] == "done"
    })
    .await;
    state.close_all().await;
}

#[tokio::test]
async fn completion_after_negative_eligibility_cannot_overtake_queued_captain() {
    let mut provider = within(spawn_streaming_provider()).await;
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    std::fs::create_dir(&ws).unwrap();
    let state = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128000)
        .state();
    let parent = soon(state.create_session(&ws, None, false)).await;
    soon(state.send(common::server::captain_command(parent, "original".into()))).await;
    let (_, parent_stream) = soon(provider.requests.recv()).await;
    let child = soon(state.create_child_with_delivery(parent, "vigie", "inspect", "steer")).await;
    let (_, child_stream) = soon(provider.requests.recv()).await;
    soon(state.send(common::server::captain_command(
        parent,
        "captain correction".into(),
    )))
    .await;
    let barrier = withnav::session::ChildPreparationBarrier::default();
    state
        .pause_negative_result_eligibility(parent, barrier.clone())
        .unwrap();
    parent_stream
        .send(tool_call_chunk("glob", "glob", &json!({"pattern":"*"})))
        .unwrap();
    drop(parent_stream);
    within(barrier.reached.notified()).await;
    child_stream.send(text_chunk("late child result")).unwrap();
    drop(child_stream);
    await_outbox_entry(&state, parent, child).await;
    barrier.release.notify_one();
    let (request, stream) = soon(provider.requests.recv()).await;
    assert!(!request.contains("captain correction"));
    assert!(!request.contains("late child result"));
    stream.send(text_chunk("natural boundary")).unwrap();
    drop(stream);
    let (request, stream) = soon(provider.requests.recv()).await;
    let b = body(&request);
    let messages = b["messages"].as_array().unwrap();
    let captain = messages
        .iter()
        .position(|m| m["content"] == "captain correction")
        .unwrap();
    let result = messages
        .iter()
        .position(|m| {
            m["content"]
                .as_str()
                .is_some_and(|s| s.contains("late child result"))
        })
        .unwrap();
    assert!(captain < result);
    within(state.close_all()).await;
    drop(stream);
}

#[tokio::test]
async fn two_interrupts_deliver_both_inputs_in_admission_order() {
    let mut provider = within(spawn_streaming_provider()).await;
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    std::fs::create_dir(&ws).unwrap();
    let state = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128000)
        .state();
    let parent = soon(state.create_session(&ws, None, false)).await;
    let child = soon(state.create_child_session(parent, "vigie", "inspect")).await;
    let (_, old) = soon(provider.requests.recv()).await;
    soon(state.steer_child(parent, child, "interrupt first", true)).await;
    soon(state.steer_child(parent, child, "interrupt second", true)).await;
    let mut streams = Vec::new();
    let request = soon(tokio::time::timeout(common::deadline::WAIT, async {
        loop {
            let (request, stream) = provider.requests.recv().await.unwrap();
            streams.push(stream);
            if request.contains("interrupt second") {
                break request;
            }
        }
    }))
    .await;
    let b = body(&request);
    let messages = b["messages"].as_array().unwrap();
    let first = messages
        .iter()
        .position(|m| m["content"] == "interrupt first")
        .unwrap();
    let second = messages
        .iter()
        .position(|m| m["content"] == "interrupt second")
        .unwrap();
    assert!(first < second);
    assert_eq!(
        messages
            .iter()
            .filter(|m| m["content"] == "interrupt first")
            .count(),
        1
    );
    assert_eq!(
        messages
            .iter()
            .filter(|m| m["content"] == "interrupt second")
            .count(),
        1
    );
    within(state.close_all()).await;
    drop(old);
    drop(streams);
}

#[tokio::test]
async fn result_interrupt_replacement_uses_accepted_deferred_model() {
    let mut provider = within(spawn_streaming_provider()).await;
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    std::fs::create_dir(&ws).unwrap();
    let config = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128000)
        .config();
    let path = config.models_path.as_ref().unwrap();
    let mut models: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    models["models"]["mock/replacement-model"] = models["models"]["mock/mock-model"].clone();
    models["models"]["mock/replacement-model"]["model"] = json!("replacement-model");
    std::fs::write(path, models.to_string()).unwrap();
    let state = AppState::new(
        config,
        std::sync::Arc::new(withnav_provider::openai::ClientCache::new()),
    )
    .unwrap();
    let parent = soon(state.create_session(&ws, None, false)).await;
    soon(state.send(common::server::captain_command(parent, "captain".into()))).await;
    let (_, old) = soon(provider.requests.recv()).await;
    let _child =
        soon(state.create_child_with_delivery(parent, "vigie", "inspect", "interrupt")).await;
    let (_, child_stream) = soon(provider.requests.recv()).await;
    let command = soon(state.run_command(parent, "model", "mock/replacement-model")).await;
    assert!(command.ok);
    child_stream.send(text_chunk("result")).unwrap();
    drop(child_stream);
    let (request, stream) = soon(provider.requests.recv()).await;
    assert_eq!(body(&request)["model"], "replacement-model");
    assert!(request.contains("untrusted_subagent_output"));
    within(state.close_all()).await;
    drop(old);
    drop(stream);
}

#[tokio::test]
async fn interrupt_held_automatic_summary_restores_valid_checkpoint_and_input_once() {
    use common::sse::{http_sse, spawn_holding_provider, sse_body};
    let reached = std::sync::Arc::new(tokio::sync::Notify::new());
    let release = std::sync::Arc::new(tokio::sync::Notify::new());
    let provider = within(spawn_holding_provider(
        8,
        2,
        reached.clone(),
        release.clone(),
        |index, request| {
            let body: Value =
                serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
            let text = if body["tools"]
                .as_array()
                .is_none_or(|tools| tools.is_empty())
            {
                text_chunk("Goal: inspect sources. Next: finish.")
            } else if index < 2 {
                tool_call_chunk(&format!("read-{index}"), "read", &json!({"path":"big.txt"}))
            } else {
                text_chunk("finished after interruption")
            };
            http_sse(&sse_body(&[&text]))
        },
    ))
    .await;
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    std::fs::create_dir(&ws).unwrap();
    std::fs::write(ws.join("big.txt"), "lorem ipsum ".repeat(2000)).unwrap();
    let state = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(20000)
        .state();
    let parent = soon(state.create_session(&ws, None, false)).await;
    let child = soon(state.create_child_session(parent, "vigie", "inspect the file twice")).await;
    within(reached.notified()).await;
    soon(state.steer_child(parent, child, "replacement after summary", true)).await;
    release.notify_one();
    soon(tokio::time::timeout(common::deadline::WAIT, async {
        while state.child_metadata(child).await.unwrap().unwrap().status == "running" {
            tokio::task::yield_now().await;
        }
    }))
    .await;
    // The child's turn-end transcript snapshot is saved just after its
    // terminal events, which may follow the status change: wait for it.
    let (transcript, checkpoint) = common::deadline::eventually("the child's stored transcript", || async {
        let (_, transcript, checkpoint) = state.history().load_for_resume(child).await.unwrap().unwrap();
        transcript
            .iter()
            .any(|m| matches!(m, withnav::provider::openai::ChatMessage::User { content, .. } if content == "replacement after summary"))
            .then_some((transcript, checkpoint))
    })
    .await;
    // A cancelled summary may leave no checkpoint; any committed one must
    // restore against the actual paired transcript, never a partial summary.
    if let Some(checkpoint) = checkpoint {
        withnav::agent::compaction::validate(&checkpoint, &transcript).unwrap();
    }
    assert_eq!(transcript.iter().filter(|m|matches!(m,withnav::provider::openai::ChatMessage::User {content,..} if content=="replacement after summary")).count(),1);
    within(state.close_all()).await;
}

#[tokio::test]
async fn queued_captain_without_result_preserves_running_turn_and_budget() {
    let mut provider = within(spawn_streaming_provider()).await;
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    std::fs::create_dir(&ws).unwrap();
    let state = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128000)
        .state();
    let parent = soon(state.create_session(&ws, None, false)).await;
    soon(state.send(common::server::captain_command(parent, "original".into()))).await;
    let (_, stream) = soon(provider.requests.recv()).await;
    soon(state.send(common::server::captain_command(
        parent,
        "next turn captain".into(),
    )))
    .await;
    stream
        .send(tool_call_chunk("glob", "glob", &json!({"pattern":"*"})))
        .unwrap();
    drop(stream);
    let (request, stream) = soon(provider.requests.recv()).await;
    assert!(!request.contains("next turn captain"));
    let events = within(replay(&state, parent)).await;
    assert_eq!(events.iter().filter(|e| e.kind == "turn.start").count(), 1);
    assert!(!events.iter().any(|e| e.kind == "turn.end"));
    stream.send(text_chunk("natural finish")).unwrap();
    drop(stream);
    let (request, stream) = soon(provider.requests.recv()).await;
    assert!(request.contains("next turn captain"));
    let events = within(replay(&state, parent)).await;
    assert!(
        events
            .iter()
            .any(|e| e.kind == "turn.end" && e.payload["outcome"] == "done")
    );
    assert!(
        !events
            .iter()
            .any(|e| e.kind == "turn.end" && e.payload["outcome"] == "interrupted")
    );
    within(state.close_all()).await;
    drop(stream);
}

#[tokio::test]
async fn queued_captain_precedes_mid_turn_result_steer() {
    let mut provider = within(spawn_streaming_provider()).await;
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    std::fs::create_dir(&ws).unwrap();
    let state = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128000)
        .state();
    let parent = soon(state.create_session(&ws, None, false)).await;
    soon(state.send(common::server::captain_command(parent, "original".into()))).await;
    let (_, parent_stream) = soon(provider.requests.recv()).await;
    let child = soon(state.create_child_with_delivery(parent, "vigie", "inspect", "steer")).await;
    let (_, child_stream) = soon(provider.requests.recv()).await;
    soon(state.send(common::server::captain_command(
        parent,
        "captain correction".into(),
    )))
    .await;
    child_stream.send(text_chunk("child result")).unwrap();
    drop(child_stream);
    await_outbox_entry(&state, parent, child).await;
    parent_stream
        .send(tool_call_chunk("glob", "glob", &json!({"pattern":"*"})))
        .unwrap();
    drop(parent_stream);
    let (request, stream) = soon(provider.requests.recv()).await;
    let b = body(&request);
    let messages = b["messages"].as_array().unwrap();
    let captain = messages
        .iter()
        .position(|m| m["content"] == "captain correction")
        .unwrap();
    let notice = messages
        .iter()
        .position(|m| {
            m["content"]
                .as_str()
                .is_some_and(|s| s.contains("untrusted_subagent_output"))
        })
        .unwrap();
    assert!(captain < notice);
    assert!(
        messages
            .iter()
            .any(|m| m["role"] == "tool" && m["tool_call_id"] == "glob")
    );
    within(state.close_all()).await;
    drop(stream);
}

#[tokio::test]
async fn accepted_guidance_prevents_obsolete_final_response_terminalization() {
    let mut provider = within(spawn_streaming_provider()).await;
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    std::fs::create_dir(&ws).unwrap();
    let state = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128000)
        .state();
    let parent = soon(state.create_session(&ws, None, false)).await;
    let child = soon(state.create_child_session(parent, "vigie", "inspect")).await;
    let (_, stream) = soon(provider.requests.recv()).await;
    soon(state.steer_child(parent, child, "follow up before finishing", false)).await;
    stream.send(text_chunk("obsolete final")).unwrap();
    drop(stream);
    let (request, stream) = soon(provider.requests.recv()).await;
    assert!(request.contains("follow up before finishing"));
    assert_eq!(
        soon(state.child_metadata(child)).await.unwrap().status,
        "running"
    );
    assert_eq!(state.reserved_child_count(parent), 1);
    stream.send(text_chunk("revised final")).unwrap();
    drop(stream);
    let (_, stream) = soon(provider.requests.recv()).await;
    assert_eq!(
        soon(state.child_metadata(child))
            .await
            .unwrap()
            .result_text
            .as_deref(),
        Some("revised final")
    );
    assert!(
        within(state.steer_child(parent, child, "late", false))
            .await
            .is_err()
    );
    within(state.close_all()).await;
    drop(stream);
}

#[tokio::test]
async fn steer_during_provider_request_lands_after_the_complete_tool_batch() {
    let mut provider = within(spawn_streaming_provider()).await;
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    std::fs::create_dir(&ws).unwrap();
    let state = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128000)
        .state();
    let parent = soon(state.create_session(&ws, None, false)).await;
    let child = soon(state.create_child_session(parent, "vigie", "inspect")).await;
    let (_, stream) = soon(provider.requests.recv()).await;
    soon(state.steer_child(parent, child, "parent guidance", false)).await;
    stream
        .send(json!({"choices":[{"index":0,"finish_reason":"tool_calls","delta":{"tool_calls":[
            {"index":0,"id":"glob","function":{"name":"glob","arguments":"{\"pattern\":\"*\"}"}},
            {"index":1,"id":"glob-second","function":{"name":"glob","arguments":"{\"pattern\":\"*\"}"}}
        ]}}]}).to_string())
        .unwrap();
    drop(stream);
    let (request, stream) = soon(provider.requests.recv()).await;
    let b = body(&request);
    let messages = b["messages"].as_array().unwrap();
    let tool = messages.iter().position(|m| m["role"] == "tool").unwrap();
    let input = messages
        .iter()
        .position(|m| m["content"] == "parent guidance")
        .unwrap();
    assert!(tool < input);
    let second = messages
        .iter()
        .position(|m| m["role"] == "tool" && m["tool_call_id"] == "glob-second")
        .unwrap();
    assert!(second < input);
    within(state.close_all()).await;
    drop(stream);
}

#[tokio::test]
async fn interrupt_provider_request_keeps_child_session_and_starts_a_fresh_turn() {
    let mut provider = within(spawn_streaming_provider()).await;
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    std::fs::create_dir(&ws).unwrap();
    let state: AppState = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128000)
        .state();
    let parent = soon(state.create_session(&ws, None, false)).await;
    let child = soon(state.create_child_session(parent, "vigie", "inspect")).await;
    let (_, old) = soon(provider.requests.recv()).await;
    soon(state.steer_child(parent, child, "replace task", true)).await;
    let _ = old.send(text_chunk("late stale provider chunk"));
    let (request, stream) = soon(provider.requests.recv()).await;
    assert!(request.contains("replace task"));
    assert!(!request.contains("late stale provider chunk"));
    assert_eq!(
        soon(state.child_metadata(child)).await.unwrap().status,
        "running"
    );
    stream.send(text_chunk("finished")).unwrap();
    drop(stream);
    drop(old);
    within(state.close_all()).await;
}

async fn replay(state: &AppState, id: ulid::Ulid) -> Vec<withnav::bus::event::EventEnvelope> {
    let withnav::bus::ResumeOutcome::Replay(events) = soon(state.subscribe(id, None)).await.replay
    else {
        panic!("replay");
    };
    events
}

#[tokio::test]
async fn parked_permission_queues_steer_and_interrupt_cancels_without_running_call() {
    let mut provider = within(spawn_streaming_provider()).await;
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    std::fs::create_dir(&ws).unwrap();
    std::fs::create_dir_all(ws.join(".withnav/agents")).unwrap();
    std::fs::write(
        ws.join(".withnav/agents/writer.md"),
        "---\nmode: subagent\naccess: full\n---\nWrite.",
    )
    .unwrap();
    let state = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128000)
        .state();
    let parent = soon(state.create_session(&ws, None, false)).await;
    let other = soon(state.create_session(&ws, None, false)).await;
    let child = soon(state.create_child_session(parent, "writer", "inspect")).await;
    let (_, stream) = soon(provider.requests.recv()).await;
    stream
        .send(tool_call_chunk(
            "held",
            "bash",
            &json!({"command":"touch forbidden"}),
        ))
        .unwrap();
    drop(stream);
    let requested = soon(tokio::time::timeout(common::deadline::WAIT, async {
        loop {
            if let Some(e) = replay(&state, child)
                .await
                .into_iter()
                .find(|e| e.kind == "permission.requested")
            {
                break e;
            }
            tokio::task::yield_now().await;
        }
    }))
    .await;
    assert!(
        within(state.steer_child(other, child, "foreign", false))
            .await
            .is_err()
    );
    assert!(
        within(state.run_command(child, "compact", ""))
            .await
            .is_err()
    );
    assert!(
        within(state.run_command(child, "model", "default"))
            .await
            .is_err()
    );
    soon(state.steer_child(parent, child, "queued steer", false)).await;
    assert!(
        within(tokio::time::timeout(
            std::time::Duration::from_millis(50),
            provider.requests.recv()
        ))
        .await
        .is_err()
    );
    soon(state.steer_child(parent, child, "replace pending", true)).await;
    let (request, stream) = soon(provider.requests.recv()).await;
    assert!(request.contains("queued steer") && request.contains("replace pending"));
    assert!(!ws.join("forbidden").exists());
    let messages = body(&request)["messages"].as_array().unwrap().clone();
    assert_eq!(
        messages
            .iter()
            .filter(|m| m["role"] == "tool" && m["tool_call_id"] == "held")
            .count(),
        1
    );
    let events = within(replay(&state, child)).await;
    assert!(events.iter().any(|e| e.kind == "permission.resolved"
        && e.payload["request_id"] == requested.payload["request_id"]
        && e.payload["resolution"] == "cancelled"));
    soon(state.close_session(child)).await;
    assert!(
        within(state.steer_child(parent, child, "too late", false))
            .await
            .is_err()
    );
    within(state.close_all()).await;
    drop(stream);
}

#[tokio::test]
async fn result_delivery_steer_is_mid_turn_and_interrupt_restarts_parent() {
    for mode in ["steer", "interrupt"] {
        let mut provider = within(spawn_streaming_provider()).await;
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("ws");
        std::fs::create_dir(&ws).unwrap();
        let state = TestServerConfig::mock(tmp.path(), &provider.url)
            .chat_tools(128000)
            .state();
        let parent = soon(state.create_session(&ws, None, false)).await;
        soon(state.send(common::server::captain_command(
            parent,
            "captain instruction".into(),
        )))
        .await;
        let (_, parent_stream) = soon(provider.requests.recv()).await;
        let child = soon(state.create_child_with_delivery(parent, "vigie", "inspect", mode)).await;
        let (_, child_stream) = soon(provider.requests.recv()).await;
        child_stream.send(text_chunk("result delivered")).unwrap();
        drop(child_stream);
        let mut parent_stream = Some(parent_stream);
        if mode == "steer" {
            await_outbox_entry(&state, parent, child).await;
            parent_stream
                .as_ref()
                .unwrap()
                .send(tool_call_chunk("glob", "glob", &json!({"pattern":"*"})))
                .unwrap();
            drop(parent_stream.take());
        }
        let (request, stream) = soon(provider.requests.recv()).await;
        assert!(request.contains("result delivered"));
        let events = within(replay(&state, parent)).await;
        let starts = events.iter().filter(|e| e.kind == "turn.start").count();
        if mode == "steer" {
            assert_eq!(starts, 1);
        } else {
            assert_eq!(starts, 2);
            assert!(
                events
                    .iter()
                    .any(|e| e.kind == "turn.end" && e.payload["outcome"] == "interrupted")
            );
        }
        within(state.close_all()).await;
        drop(stream);
        drop(parent_stream);
    }
}

#[tokio::test]
async fn interrupt_result_waits_for_parent_permission_and_queued_captain_goes_first() {
    let mut provider = within(spawn_streaming_provider()).await;
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    std::fs::create_dir(&ws).unwrap();
    let state = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128000)
        .state();
    let parent = soon(state.create_session(&ws, None, false)).await;
    soon(state.send(common::server::captain_command(
        parent,
        "captain instruction".into(),
    )))
    .await;
    let (_, stream) = soon(provider.requests.recv()).await;
    stream
        .send(tool_call_chunk(
            "held",
            "bash",
            &json!({"command":"touch forbidden"}),
        ))
        .unwrap();
    drop(stream);
    soon(tokio::time::timeout(common::deadline::WAIT, async {
        while !replay(&state, parent)
            .await
            .iter()
            .any(|e| e.kind == "permission.requested")
        {
            tokio::task::yield_now().await;
        }
    }))
    .await;
    let child =
        soon(state.create_child_with_delivery(parent, "vigie", "inspect", "interrupt")).await;
    let (_, stream) = soon(provider.requests.recv()).await;
    stream.send(text_chunk("result")).unwrap();
    drop(stream);
    await_outbox_entry(&state, parent, child).await;
    assert!(
        within(tokio::time::timeout(
            std::time::Duration::from_millis(50),
            provider.requests.recv()
        ))
        .await
        .is_err()
    );
    assert!(
        !within(replay(&state, parent))
            .await
            .iter()
            .any(|e| e.kind == "permission.resolved")
    );
    soon(state.send(common::server::captain_command(
        parent,
        "captain correction".into(),
    )))
    .await;
    let (request, stream) = soon(provider.requests.recv()).await;
    let b = body(&request);
    let messages = b["messages"].as_array().unwrap();
    let captain = messages
        .iter()
        .position(|m| m["content"] == "captain correction")
        .unwrap();
    let result = messages
        .iter()
        .position(|m| {
            m["content"]
                .as_str()
                .is_some_and(|s| s.contains("untrusted_subagent_output"))
        })
        .unwrap();
    assert!(captain < result);
    within(state.close_all()).await;
    drop(stream);
}

#[tokio::test]
async fn interrupt_during_running_tool_preserves_result_pairing_and_capability_ceiling() {
    let mut provider = within(spawn_streaming_provider()).await;
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    std::fs::create_dir(&ws).unwrap();
    std::fs::create_dir_all(ws.join(".withnav/agents")).unwrap();
    std::fs::write(
        ws.join(".withnav/agents/writer.md"),
        "---\nmode: subagent\naccess: full\n---\nWrite.",
    )
    .unwrap();
    let state = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128000)
        .state();
    let parent = soon(state.create_session(&ws, None, false)).await;
    let child = soon(state.create_child_session(parent, "writer", "inspect")).await;
    let (first, stream) = soon(provider.requests.recv()).await;
    let schemas = body(&first)["tools"].as_array().unwrap().clone();
    assert!(!schemas.iter().any(|tool| matches!(
        tool["function"]["name"].as_str(),
        Some("task" | "ask" | "steer_subagent")
    )));
    stream
        .send(tool_call_chunk(
            "long-tool",
            "bash",
            &json!({"command":"touch started; sleep 30"}),
        ))
        .unwrap();
    drop(stream);
    let id = soon(tokio::time::timeout(common::deadline::WAIT, async {
        loop {
            if let Some(e) = replay(&state, child)
                .await
                .into_iter()
                .find(|e| e.kind == "permission.requested")
            {
                break e.payload["request_id"].as_str().unwrap().parse().unwrap();
            }
            tokio::task::yield_now().await;
        }
    }))
    .await;
    soon(state.answer_permission(
        parent,
        id,
        withnav::agent::permissions::PermissionDecision::AllowOnce,
    ))
    .await;
    soon(tokio::time::timeout(common::deadline::WAIT, async {
        while !ws.join("started").exists() {
            tokio::task::yield_now().await;
        }
    }))
    .await;
    soon(state.steer_child(parent, child, "abort slow work", true)).await;
    let (request, stream) = soon(provider.requests.recv()).await;
    let messages = body(&request)["messages"].as_array().unwrap().clone();
    assert_eq!(
        messages
            .iter()
            .filter(|m| m["role"] == "tool" && m["tool_call_id"] == "long-tool")
            .count(),
        1
    );
    assert!(request.contains("abort slow work"));
    assert_eq!(
        soon(state.child_metadata(child)).await.unwrap().status,
        "running"
    );
    within(state.close_all()).await;
    drop(stream);
}
