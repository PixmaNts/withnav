#![cfg(feature = "test-support")]
use serde_json::json;
use ulid::Ulid;
use withnav::bus::event::{EventEnvelope, EventKind};
use withnav::provider::openai::{ChatMessage, UserProvenance};
use withnav::session::store::HistoryStore;
mod common;
use common::deadline::{soon, within};
use common::server::TestServerConfig;
use common::sse::{spawn_streaming_provider, text_chunk};

#[tokio::test]
async fn failed_second_steer_commit_preserves_the_acknowledged_prefix_after_restore() {
    let mut provider = within(spawn_streaming_provider()).await;
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    std::fs::create_dir(&ws).unwrap();
    let service = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128000)
        .state();
    let parent = soon(service.create_session(&ws, None, false)).await;
    soon(service.send(common::server::text_command(parent, "work"))).await;
    let (_, parent_stream) = soon(provider.requests.recv()).await;
    let a = soon(service.create_child_with_delivery(parent, "vigie", "A", "steer")).await;
    let (_, stream_a) = soon(provider.requests.recv()).await;
    let b = soon(service.create_child_with_delivery(parent, "vigie", "B", "steer")).await;
    let (_, stream_b) = soon(provider.requests.recv()).await;
    stream_a
        .send(text_chunk("first committed finding"))
        .unwrap();
    drop(stream_a);
    within(async {
        while service
            .history()
            .unconsumed_completions(parent)
            .await
            .unwrap()
            .len()
            != 1
        {
            tokio::task::yield_now().await;
        }
    })
    .await;
    stream_b.send(text_chunk("second pending finding")).unwrap();
    drop(stream_b);
    within(async {
        while service
            .history()
            .unconsumed_completions(parent)
            .await
            .unwrap()
            .len()
            != 2
        {
            tokio::task::yield_now().await;
        }
    })
    .await;
    service.fail_delivery_commit(2);
    parent_stream
        .send(common::sse::tool_call_chunk(
            "boundary",
            "glob",
            &json!({"pattern":"*"}),
        ))
        .unwrap();
    drop(parent_stream);
    within(async {
        loop {
            let events = service
                .history()
                .replay(parent, None, u64::MAX)
                .await
                .unwrap();
            if events
                .iter()
                .any(|e| e.kind == "turn.end" && e.payload["outcome"] == "error")
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await;
    soon(service.close_session(parent)).await;
    let loaded = soon(service.history().load(parent)).await.unwrap();
    let transcript = serde_json::to_string(&loaded.transcript).unwrap();
    assert!(transcript.contains("first committed finding"));
    assert!(!transcript.contains("second pending finding"));
    let pending = soon(service.history().unconsumed_completions(parent)).await;
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].0, b);
    service.fail_delivery_commit(0);
    soon(service.create_or_resume_session(&ws, None, false, Some(parent))).await;
    let (request, resumed) = soon(provider.requests.recv()).await;
    assert!(request.contains("first committed finding"));
    assert!(request.contains("second pending finding"));
    let events = soon(service.history().replay(parent, None, u64::MAX)).await;
    for child in [a, b] {
        assert_eq!(
            events
                .iter()
                .filter(|e| e.kind == "message.received"
                    && e.payload["source"] == "subagent"
                    && e.payload["child_session_id"] == child.to_string())
                .count(),
            1
        );
    }
    drop(resumed);
    within(service.close_all()).await;
}

#[tokio::test]
async fn delivered_result_is_live_and_replayed_once_before_the_woken_turn() {
    let mut provider = within(spawn_streaming_provider()).await;
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    std::fs::create_dir(&ws).unwrap();
    let service = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128000)
        .state();
    let parent = soon(service.create_session(&ws, None, false)).await;
    let mut subscription = soon(service.subscribe(parent, None)).await;
    let child = soon(service.create_child_session(parent, "vigie", "inspect")).await;
    let (_, stream) = soon(provider.requests.recv()).await;
    stream
        .send(text_chunk(&"parser finding ".repeat(3000)))
        .unwrap();
    drop(stream);
    let mut result = None;
    loop {
        let event = soon(subscription.live.as_mut().unwrap().recv()).await;
        if event.kind == "message.received" && event.payload["source"] == "subagent" {
            assert!(result.is_none());
            assert_eq!(event.payload["child_session_id"], child.to_string());
            assert_eq!(event.payload["agent"], "vigie");
            assert_eq!(event.payload["outcome"], "done");
            assert_eq!(event.payload["target"], "agent:main");
            assert_eq!(event.payload["mode"], "next-turn");
            assert!(event.payload["content"].as_str().unwrap().len() <= 16 * 1024);
            result = Some(event);
        } else if event.kind == "turn.start" {
            assert!(result.as_ref().unwrap().seq < event.seq);
            break;
        }
    }
    let (_, parent_stream) = soon(provider.requests.recv()).await;
    let replay = soon(service.history().replay(parent, None, u64::MAX)).await;
    let messages = replay
        .iter()
        .filter(|e| e.kind == "message.received" && e.payload["source"] == "subagent")
        .collect::<Vec<_>>();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0], &result.unwrap());
    drop(parent_stream);
    within(service.close_all()).await;
}

#[tokio::test]
async fn committed_transcript_message_replays_after_crash_before_live_publication() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("history.db");
    let parent = Ulid::generate();
    let child = Ulid::generate();
    let store = HistoryStore::open(&path).unwrap();
    for id in [parent, child] {
        soon(store.record_session(id, "/ws", "default", false)).await;
    }
    soon(store.create_child_link(
        child,
        "vigie".into(),
        "inspect".into(),
        "{}".into(),
        4,
        EventEnvelope::new(parent, 0, EventKind::SubagentSpawned, json!({})),
    ))
    .await;
    soon(store.finish_child_link(child, "done".into(), None, "answer".into())).await;
    let text = "bounded delivered answer";
    let transcript = vec![ChatMessage::User {
        content: text.into(),
        provenance: UserProvenance::Subagent,
        images: Vec::new(),
    }];
    let message = EventEnvelope::new(
        parent,
        1,
        EventKind::MessageReceived,
        json!({
            "command_id":child,"source":"subagent","target":"agent:main","mode":"next-turn",
            "content":text,"child_session_id":child,"agent":"vigie","outcome":"done"
        }),
    );
    // Execute the sequencer's durable callback, then lose the process before its emitter runs.
    soon(store.consume_completions_committed(
        parent,
        vec![child],
        transcript.clone(),
        Some(message.clone()),
    ))
    .await;
    drop(store);
    let recovered = HistoryStore::open(&path).unwrap();
    assert!(
        soon(recovered.unconsumed_completions(parent))
            .await
            .is_empty()
    );
    assert_eq!(
        serde_json::to_value(soon(recovered.load(parent)).await.unwrap().transcript).unwrap(),
        serde_json::to_value(&transcript).unwrap()
    );
    assert!(
        within(recovered.consume_completions_committed(
            parent,
            vec![child],
            transcript,
            Some(message.clone())
        ))
        .await
        .is_err()
    );
    let replay = soon(recovered.replay(parent, None, u64::MAX)).await;
    assert_eq!(
        replay
            .iter()
            .filter(|e| e.kind == "message.received")
            .count(),
        1
    );
    assert_eq!(replay.last().unwrap(), &message);
}

// Given an idle conversation whose wake delivery of a finished subagent fails to commit
// When the runtime stops on its own
// Then the stream ends with a `session.end` naming the failure, the session leaves the
//      registry, a message asks for a resume, and the resume runs a fresh runtime that
//      delivers the result that was never consumed
#[tokio::test]
async fn a_runtime_that_ends_on_its_own_is_closed_and_can_be_resumed() {
    let mut provider = within(spawn_streaming_provider()).await;
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    std::fs::create_dir(&ws).unwrap();
    let service = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128000)
        .state();
    let parent = soon(service.create_session(&ws, None, false)).await;
    let mut subscription = soon(service.subscribe(parent, None)).await;
    service.fail_delivery_commit(1);
    let child = soon(service.create_child_session(parent, "vigie", "inspect")).await;
    let (_, stream) = soon(provider.requests.recv()).await;
    stream.send(text_chunk("late finding")).unwrap();
    drop(stream);

    let end = within(async {
        loop {
            let event = subscription
                .live
                .as_mut()
                .unwrap()
                .recv()
                .await
                .expect("the stream ends with session.end");
            if event.kind == "session.end" {
                break event;
            }
        }
    })
    .await;
    let reason = end.payload["reason"].as_str().unwrap();
    assert!(
        reason.starts_with("runtime ended: subagent wake delivery failed")
            && reason.contains("injected delivery commit failure"),
        "{reason}"
    );
    within(async {
        while service.session_count() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await;

    let refused = within(service.send(common::server::text_command(parent, "anyone there?"))).await;
    assert!(
        matches!(refused, Err(withnav::error::ServerError::ResumeRequired)),
        "{refused:?}"
    );
    let summary = service.session_summary(parent).await.unwrap();
    assert_eq!(summary.actor_state, "stopped");

    // Once it fired, the injected failure stays armed: disarm it for the resume.
    service.fail_delivery_commit(0);
    soon(service.create_or_resume_session(&ws, None, false, Some(parent))).await;
    let (request, resumed) = soon(provider.requests.recv()).await;
    assert!(request.contains("late finding"), "{request}");
    let _ = child;
    drop(resumed);
    within(service.close_all()).await;
}
