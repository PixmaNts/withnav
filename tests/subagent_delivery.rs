#![cfg(feature = "test-support")]
use std::time::Duration;

use serde_json::{Value, json};
use withnav::provider::openai::ChatMessage;
use withnav::server::AppState;

mod common;
use common::deadline::{WAIT, soon, within};
use common::sse::request_matching;
use common::talk::Talk;

async fn spawn_linked_child(
    state: &AppState,
    ws: &std::path::Path,
    agent: &str,
    prompt: &str,
) -> (ulid::Ulid, ulid::Ulid) {
    let parent = state.open(ws).await;
    let child = state.child(parent, agent, prompt).await;
    (parent, child)
}

/// A flow of unrelated requests must not hold off the deadline: the search gives
/// up once `WAIT` has passed in total, however often other requests arrive.
#[tokio::test(start_paused = true)]
#[should_panic(expected = "no provider request matched within")]
async fn request_matching_gives_up_despite_unrelated_requests() {
    let (tx, mut requests) = tokio::sync::mpsc::channel(8);
    tokio::spawn(async move {
        loop {
            let (stream, _) = tokio::sync::mpsc::unbounded_channel();
            if tx.send(("unrelated".to_string(), stream)).await.is_err() {
                return;
            }
            tokio::time::sleep(WAIT / 2).await;
        }
    });
    let mut pending = Vec::new();
    // Virtual time: this outer bound only fires if the search never gives up, and
    // its message differs from the one `should_panic` expects.
    if tokio::time::timeout(
        WAIT * 6,
        request_matching(&mut requests, &mut pending, |_| false),
    )
    .await
    .is_err()
    {
        panic!("request_matching never gave up");
    }
}

/// A parent request carrying a completed-child notice (`"outcome":"done"`).
fn is_completion_wake(body: &str) -> bool {
    let v: Value =
        serde_json::from_str(body.split_once("\r\n\r\n").unwrap().1).unwrap_or(Value::Null);
    v["messages"].as_array().is_some_and(|msgs| {
        msgs.iter().any(|m| {
            m["content"]
                .as_str()
                .and_then(|c| serde_json::from_str::<Value>(c).ok())
                .is_some_and(|n| n["outcome"] == "done")
        })
    })
}

/// A child's own turn: a request holding a message whose content is exactly
/// `goal`. A parent's wake notice also mentions the goal inside JSON, so a
/// substring match would take the parent's request for the child's.
fn is_child_turn(goal: &'static str) -> impl Fn(&str) -> bool {
    move |body: &str| {
        let v: Value =
            serde_json::from_str(body.split_once("\r\n\r\n").unwrap().1).unwrap_or(Value::Null);
        v["messages"]
            .as_array()
            .is_some_and(|msgs| msgs.iter().any(|m| m["content"].as_str() == Some(goal)))
    }
}

#[tokio::test]
async fn owner_continue_admits_one_budget_renewal_and_child_finishes() {
    use tower::ServiceExt;
    let mut provider = within(common::sse::spawn_streaming_provider()).await;
    let (tmp, ws) = temp_workspace();
    let state = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128_000)
        .allow_everything()
        .state();
    let parent = state.open(&ws).await;
    let other = state.open(&ws).await;
    let child = state.child(parent, "vigie", "inspect").await;
    let mut pending = Vec::new();
    let (_, first) = request_matching(
        &mut provider.requests,
        &mut pending,
        is_child_turn("inspect"),
    )
    .await;
    assert!(matches!(
        within(state.continue_child(parent, child)).await,
        Err(withnav::error::ServerError::ChildNotParked)
    ));
    assert!(matches!(
        within(state.continue_child(other, child)).await,
        Err(withnav::error::ServerError::ChildReadOnly)
    ));
    let steps = withnav::agent::run_loop::max_steps();
    let mut stream = Some(first);
    for index in 0..steps {
        let tx = stream.take().unwrap();
        tx.send(tool_call_chunk(
            &format!("read-{index}"),
            "glob",
            &json!({"pattern":"*"}),
        ))
        .unwrap();
        drop(tx);
        if index + 1 < steps {
            stream = Some(
                request_matching(
                    &mut provider.requests,
                    &mut pending,
                    is_child_turn("inspect"),
                )
                .await
                .1,
            );
        }
    }
    soon(tokio::time::timeout(WAIT, async {
        loop {
            if let withnav::bus::ResumeOutcome::Replay(events) = state.follow(child).await.replay
                && events
                    .iter()
                    .any(|e| e.kind == "agent.yield" && e.payload["kind"] == "budget")
            {
                break;
            }
            within(tokio::task::yield_now()).await;
        }
    }))
    .await;
    // The budget park woke the parent: its turn carries the notice with the
    // counts and evidence. The parent answers it, so its turn ends.
    let (notice, parent_turn) = request_matching(&mut provider.requests, &mut pending, |body| {
        body.contains("used its 50 steps")
    })
    .await;
    assert!(notice.contains("top-ups used 0/3"), "{notice}");
    if let withnav::bus::ResumeOutcome::Replay(events) = state.follow(parent).await.replay {
        assert!(
            events
                .iter()
                .any(|event| event.kind == "subagent.watchdog"
                    && event.payload["verdict"] == "budget")
        );
        assert!(!events.iter().any(|event| event.kind == "subagent.done"));
    } else {
        panic!("expected parent event replay");
    }

    assert!(notice.contains("inspect"), "{notice}");
    parent_turn
        .send(text_chunk("parent noted the park"))
        .unwrap();
    drop(parent_turn);
    let app = withnav::server::app(state.clone());
    let request = || {
        axum::http::Request::post(format!("/v1/sessions/{parent}/children/{child}/continue"))
            .body(axum::body::Body::empty())
            .unwrap()
    };
    let (a, b) = tokio::join!(
        app.clone().oneshot(request()),
        app.clone().oneshot(request())
    );
    let mut statuses = vec![a.unwrap().status().as_u16(), b.unwrap().status().as_u16()];
    statuses.sort();
    assert_eq!(statuses, vec![200, 409]);
    let (_, stream) = request_matching(
        &mut provider.requests,
        &mut pending,
        is_child_turn("inspect"),
    )
    .await;
    stream.send(text_chunk("child complete")).unwrap();
    drop(stream);
    // The parent's completion wake: a notice whose outcome is `done`. The earlier
    // budget notice is pending too and must not match.
    let (_, stream) =
        request_matching(&mut provider.requests, &mut pending, is_completion_wake).await;
    assert_eq!(state.link(child).await.status, "done");
    assert_eq!(state.reserved_child_count(parent), 0);
    within(state.close_all()).await;
    drop(stream);
}

/// Runs `child`'s steps to the budget boundary: `steps` tool calls on the
/// streaming provider, each answered by one request, then waits until its
/// budget yield is recorded.
async fn exhaust_child_budget(
    provider: &mut common::sse::StreamingProvider,
    pending: &mut Vec<(String, tokio::sync::mpsc::UnboundedSender<String>)>,
    state: &AppState,
    child: ulid::Ulid,
    first: tokio::sync::mpsc::UnboundedSender<String>,
    call_prefix: &str,
    steps: usize,
) {
    let mut stream = Some(first);
    for index in 0..steps {
        let tx = stream.take().unwrap();
        let mut chunk: Value = serde_json::from_str(&tool_call_chunk(
            &format!("{call_prefix}-{index}"),
            "glob",
            &json!({"pattern":"*"}),
        ))
        .unwrap();
        chunk["choices"][0]["delta"]["content"] = json!("Observable partial progress.");
        tx.send(chunk.to_string()).unwrap();
        drop(tx);
        if index + 1 < steps {
            stream = Some(
                request_matching(&mut provider.requests, pending, is_child_turn("inspect"))
                    .await
                    .1,
            );
        }
    }
    soon(tokio::time::timeout(WAIT, async {
        loop {
            if let withnav::bus::ResumeOutcome::Replay(events) = state.follow(child).await.replay
                && events
                    .iter()
                    .any(|e| e.kind == "agent.yield" && e.payload["kind"] == "budget")
            {
                break;
            }
            within(tokio::task::yield_now()).await;
        }
    }))
    .await;
}

/// A budget notice whose first history write fails still reaches the owner
/// once, with no further child turn and nobody stepping in.
#[tokio::test]
async fn failed_budget_notice_write_is_retried_and_delivered_once() {
    let mut provider = within(common::sse::spawn_streaming_provider()).await;
    let (tmp, ws) = temp_workspace();
    let state = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128_000)
        .allow_everything()
        .state();
    let (parent, child) = spawn_linked_child(&state, &ws, "vigie", "inspect").await;
    let mut pending = Vec::new();
    let (_, first) = request_matching(
        &mut provider.requests,
        &mut pending,
        is_child_turn("inspect"),
    )
    .await;
    state.fail_budget_notice_enqueue();
    let steps = withnav::agent::run_loop::max_steps();
    exhaust_child_budget(
        &mut provider,
        &mut pending,
        &state,
        child,
        first,
        "a",
        steps,
    )
    .await;
    let (notice, parent_turn) = within(request_matching(
        &mut provider.requests,
        &mut pending,
        |body| body.contains("used its 50 steps"),
    ))
    .await;
    assert!(
        !state.budget_notice_failure_armed(),
        "the first enqueue must have failed"
    );
    assert!(notice.contains("top-ups used 0/3"), "{notice}");
    let withnav::bus::ResumeOutcome::Replay(events) = state.follow(parent).await.replay else {
        panic!("expected parent event replay");
    };
    let notices = events
        .iter()
        .filter(|e| e.kind == "subagent.watchdog" && e.payload["verdict"] == "budget")
        .count();
    assert_eq!(notices, 1);
    assert!(
        soon(state.history().pending_completions(parent))
            .await
            .is_empty()
    );
    // The child stays parked: it made no request after its budget ran out.
    while let Ok(request) = provider.requests.try_recv() {
        pending.push(request);
    }
    assert!(
        !pending
            .iter()
            .any(|(body, _)| is_child_turn("inspect")(body)),
        "the parked child must not run another turn"
    );
    parent_turn.send(text_chunk("noted")).unwrap();
    drop(parent_turn);
    within(state.close_all()).await;
}

#[tokio::test]
async fn parent_tops_up_a_budget_parked_child_three_times_then_the_captain_continues() {
    let mut provider = within(common::sse::spawn_streaming_provider()).await;
    let (tmp, ws) = temp_workspace();
    let state = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128_000)
        .allow_everything()
        .state();
    let (parent, child) = spawn_linked_child(&state, &ws, "vigie", "inspect").await;
    let mut pending = Vec::new();
    let (_, first) = request_matching(
        &mut provider.requests,
        &mut pending,
        is_child_turn("inspect"),
    )
    .await;
    let steps = withnav::agent::run_loop::max_steps();
    let service = state.service();
    let foreign = state.open(&ws).await;
    assert!(matches!(
        within(service.decide_subagent(foreign, child, false, None)).await,
        Err(withnav::error::ServerError::ChildReadOnly)
    ));

    exhaust_child_budget(
        &mut provider,
        &mut pending,
        &state,
        child,
        first,
        "a",
        steps,
    )
    .await;
    // The first park woke the parent with 0/3 used; it answers the notice.
    let (notice, parent_turn) = request_matching(&mut provider.requests, &mut pending, |body| {
        body.contains("used its 50 steps")
    })
    .await;
    assert!(notice.contains("top-ups used 0/3"), "{notice}");
    parent_turn.send(text_chunk("noted")).unwrap();
    drop(parent_turn);

    // Three parent top-ups: each renews the budget, the child runs to the next park.
    for top in 1..=3u32 {
        within(service.decide_subagent(
            parent,
            child,
            false,
            Some("Continue the remaining inspection"),
        ))
        .await
        .unwrap_or_else(|e| panic!("top-up {top} refused: {e}"));
        let (_, stream) = request_matching(
            &mut provider.requests,
            &mut pending,
            is_child_turn("inspect"),
        )
        .await;
        exhaust_child_budget(
            &mut provider,
            &mut pending,
            &state,
            child,
            stream,
            &format!("t{top}"),
            steps,
        )
        .await;
        let (notice, parent_turn) =
            request_matching(&mut provider.requests, &mut pending, |body| {
                body.contains(&format!("top-ups used {top}/3"))
            })
            .await;
        assert!(notice.contains("steps"), "{notice}");
        parent_turn.send(text_chunk("noted")).unwrap();
        drop(parent_turn);
    }

    // The fourth is refused with the Captain's pointer; the child stays parked.
    let refused = within(service.decide_subagent(parent, child, false, None)).await;
    let message = refused.expect_err("fourth top-up refused").to_string();
    assert!(
        message.contains("top-up limit reached; the Captain can continue it"),
        "{message}"
    );
    // The Captain's continue still works after the cap and is not a top-up:
    // the child resumes and finishes.
    soon(state.continue_child(parent, child)).await;
    let (_, stream) = request_matching(
        &mut provider.requests,
        &mut pending,
        is_child_turn("inspect"),
    )
    .await;
    stream.send(text_chunk("child complete")).unwrap();
    drop(stream);
    let (_, wake) =
        request_matching(&mut provider.requests, &mut pending, is_completion_wake).await;
    drop(wake);
    assert_eq!(state.link(child).await.status, "done");
    within(state.close_all()).await;
}

/// A top-up that lands after the budget notice's first park check but before
/// its durable commit resumes the child: that notice is stale and must never
/// reach the parent. The next park's notice is delivered as usual.
#[tokio::test]
async fn topup_racing_the_budget_notice_never_delivers_a_stale_notice() {
    let mut provider = within(common::sse::spawn_streaming_provider()).await;
    let (tmp, ws) = temp_workspace();
    let state = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128_000)
        .allow_everything()
        .state();
    let (parent, child) = spawn_linked_child(&state, &ws, "vigie", "inspect").await;
    let mut pending = Vec::new();
    let (_, first) = request_matching(
        &mut provider.requests,
        &mut pending,
        is_child_turn("inspect"),
    )
    .await;
    let steps = withnav::agent::run_loop::max_steps();
    let service = state.service();
    let barrier = withnav::session::ChildPreparationBarrier::default();
    service.pause_budget_notice(barrier.clone());

    exhaust_child_budget(
        &mut provider,
        &mut pending,
        &state,
        child,
        first,
        "a",
        steps,
    )
    .await;
    soon(tokio::time::timeout(WAIT, barrier.reached.notified())).await;
    soon(service.decide_subagent(parent, child, false, None)).await;
    barrier.release.notify_one();
    soon(tokio::time::timeout(WAIT, barrier.reached.notified())).await;
    let outbox: i64 = rusqlite::Connection::open(tmp.path().join("history.db"))
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM completion_outbox WHERE parent_id=?1 AND outcome='watchdog'",
            [parent.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(outbox, 0, "the stale notice was committed for the parent");

    // The renewed child runs to its next park; that notice is the first the parent sees.
    let (_, stream) = request_matching(
        &mut provider.requests,
        &mut pending,
        is_child_turn("inspect"),
    )
    .await;
    exhaust_child_budget(
        &mut provider,
        &mut pending,
        &state,
        child,
        stream,
        "b",
        steps,
    )
    .await;
    let (notice, parent_turn) = within(request_matching(
        &mut provider.requests,
        &mut pending,
        |body| body.contains("used its 50 steps"),
    ))
    .await;
    assert!(
        !notice.contains("top-ups used 0/3"),
        "stale notice delivered: {notice}"
    );
    assert!(notice.contains("top-ups used 1/3"), "{notice}");
    let withnav::bus::ResumeOutcome::Replay(events) = state.follow(parent).await.replay else {
        panic!("expected parent event replay");
    };
    let budget_notices: Vec<_> = events
        .iter()
        .filter(|e| e.kind == "subagent.watchdog" && e.payload["verdict"] == "budget")
        .map(|e| e.payload["topups_used"].clone())
        .collect();
    assert_eq!(budget_notices, vec![json!(1)]);
    parent_turn.send(text_chunk("noted")).unwrap();
    drop(parent_turn);
    within(state.close_all()).await;
}

#[tokio::test]
async fn owner_stop_on_a_budget_park_terminalizes_with_partial_output() {
    let mut provider = within(common::sse::spawn_streaming_provider()).await;
    let (tmp, ws) = temp_workspace();
    let state = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128_000)
        .allow_everything()
        .state();
    let (parent, child) = spawn_linked_child(&state, &ws, "vigie", "inspect").await;
    let mut pending = Vec::new();
    let (_, first) = request_matching(
        &mut provider.requests,
        &mut pending,
        is_child_turn("inspect"),
    )
    .await;
    let steps = withnav::agent::run_loop::max_steps();
    exhaust_child_budget(
        &mut provider,
        &mut pending,
        &state,
        child,
        first,
        "s",
        steps,
    )
    .await;
    let (_, parent_turn) = request_matching(&mut provider.requests, &mut pending, |body| {
        body.contains("used its 50 steps")
    })
    .await;
    parent_turn.send(text_chunk("noted")).unwrap();
    drop(parent_turn);

    soon(state.service().decide_subagent(parent, child, true, None)).await;
    let meta = state.link(child).await;
    assert_eq!(meta.status, "stopped", "stop terminalizes the parked child");
    assert!(
        meta.result_text
            .as_deref()
            .unwrap()
            .contains("Observable partial progress.")
    );
    assert_eq!(
        state.reserved_child_count(parent),
        0,
        "capacity released once"
    );
    // The owner is told the child stopped at its budget, with the output so far.
    let (wake, parent_turn) = request_matching(&mut provider.requests, &mut pending, |body| {
        body.contains("stopped by owner at its step budget")
    })
    .await;
    // The request also carries this child's earlier budget-park notice: pick the
    // stop notice by its result, then check its structured fields.
    let notices = request_outputs(&wake);
    let notice = notices
        .iter()
        .find(|n| {
            n["child_session_id"] == child.to_string()
                && n["result"]
                    .as_str()
                    .is_some_and(|r| r.starts_with("stopped by owner at its step budget"))
        })
        .unwrap_or_else(|| panic!("no stop notice for the child: {notices:?}"));
    assert_eq!(notice["outcome"], "stopped", "{notice}");
    assert_eq!(notice["reason"], "budget", "{notice}");
    assert!(
        notice["result"]
            .as_str()
            .unwrap()
            .contains("Observable partial progress."),
        "the notice carries the partial output: {notice}"
    );
    drop(parent_turn);
    within(state.close_all()).await;
}

#[tokio::test]
async fn queued_captain_correction_precedes_completion_only_wake() {
    let mut provider = within(common::sse::spawn_streaming_provider()).await;
    let (tmp, ws) = temp_workspace();
    let state = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128_000)
        .state();
    let parent = state.open(&ws).await;
    state.say(parent, "original instruction").await;
    let (_, parent_stream) = provider.next().await;
    state.child(parent, "vigie", "inspect").await;
    let (_, child_stream) = provider.next().await;
    child_stream.send(text_chunk("child answer")).unwrap();
    drop(child_stream);
    within(notice_count(&state, parent, 1)).await;
    state.say(parent, "captain correction").await;
    parent_stream.send(text_chunk("old turn done")).unwrap();
    drop(parent_stream);
    let (request, stream) = soon(tokio::time::timeout(WAIT, provider.requests.recv()))
        .await
        .unwrap();
    let body: Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
    let messages = body["messages"].as_array().unwrap();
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
    assert_eq!(request_outputs(&request).len(), 1);
    stream.send(text_chunk("corrected")).unwrap();
    drop(stream);
    assert!(
        within(tokio::time::timeout(
            Duration::from_millis(50),
            provider.requests.recv()
        ))
        .await
        .is_err()
    );
    within(state.close_all()).await;
}

#[tokio::test]
async fn mirrored_child_permission_is_resolved_after_parent_stop_and_resume() {
    let mut provider = within(common::sse::spawn_streaming_provider()).await;
    let (tmp, ws) = temp_workspace();
    std::fs::create_dir_all(ws.join(".withnav/agents")).unwrap();
    std::fs::write(
        ws.join(".withnav/agents/writer.md"),
        "---\nmode: subagent\naccess: full\n---\nWrite.",
    )
    .unwrap();
    let state = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128_000)
        .state();
    let (parent, child) = spawn_linked_child(&state, &ws, "writer", "write").await;
    let (_, stream) = provider.next().await;
    stream
        .send(tool_call_chunk(
            "pending",
            "bash",
            &json!({"command":"true"}),
        ))
        .unwrap();
    drop(stream);
    let request = soon(tokio::time::timeout(WAIT, async {
        loop {
            if let withnav::bus::ResumeOutcome::Replay(events) = state.follow(parent).await.replay
                && let Some(e) = events
                    .into_iter()
                    .find(|e| e.kind == "permission.requested")
            {
                break e.payload["request_id"].clone();
            }
            within(tokio::task::yield_now()).await;
        }
    }))
    .await;
    state.close(parent).await;
    soon(state.create_or_resume_session(&ws, None, false, Some(parent))).await;
    let withnav::bus::ResumeOutcome::Replay(events) = state.follow(parent).await.replay else {
        panic!("replay");
    };
    let resolved = events
        .iter()
        .filter(|e| e.kind == "permission.resolved" && e.payload["request_id"] == request)
        .collect::<Vec<_>>();
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0].payload["child_session_id"], child.to_string());
    assert_eq!(resolved[0].payload["resolution"], "cancelled");
    within(state.close_all()).await;
}

#[tokio::test]
async fn abandoned_mirrored_permission_is_expired_on_resume() {
    let (tmp, ws) = temp_workspace();
    let config = TestServerConfig::unreachable(tmp.path())
        .chat_tools(128_000)
        .config();
    let store = withnav::session::store::HistoryStore::open(&config.history_db).unwrap();
    let parent = ulid::Ulid::generate();
    let child = ulid::Ulid::generate();
    let request = ulid::Ulid::generate();
    soon(store.record_session(parent, &ws.display().to_string(), "mock/mock-model", false)).await;
    soon(store.record_session(child, &ws.display().to_string(), "mock/mock-model", false)).await;
    soon(store.create_child_link(
        child,
        "writer".into(),
        "write".into(),
        "{}".into(),
        4,
        withnav::bus::event::EventEnvelope::new(
            parent,
            0,
            withnav::bus::event::EventKind::SubagentSpawned,
            json!({}),
        ),
    ))
    .await;
    store
        .append_event_acked(
            parent,
            withnav::bus::event::EventEnvelope::new(
                parent,
                1,
                withnav::bus::event::EventKind::PermissionRequested,
                json!({"request_id":request,"child_session_id":child,"tool_call_id":"pending"}),
            ),
        )
        .await
        .unwrap();
    drop(store);
    let state = AppState::new(config, clients()).unwrap();
    soon(state.create_or_resume_session(&ws, None, false, Some(parent))).await;
    let withnav::bus::ResumeOutcome::Replay(events) = state.follow(parent).await.replay else {
        panic!("replay");
    };
    let resolved = events
        .iter()
        .filter(|e| {
            e.kind == "permission.resolved" && e.payload["request_id"] == request.to_string()
        })
        .collect::<Vec<_>>();
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0].payload["resolution"], "expired");
    within(state.close_all()).await;
}

#[tokio::test]
async fn recovery_leaves_live_instance_children_and_recovers_stale_owner() {
    let tmp = tempfile::tempdir().unwrap();
    let config = TestServerConfig::unreachable(tmp.path())
        .chat_tools(128_000)
        .config();
    let first = AppState::new(config.clone(), clients()).unwrap();
    let parent = ulid::Ulid::generate();
    let child = ulid::Ulid::generate();
    soon(
        first
            .history()
            .record_session(parent, "/ws", "default", false),
    )
    .await;
    soon(
        first
            .history()
            .record_session(child, "/ws", "default", false),
    )
    .await;
    soon(first.history().create_child_link(
        child,
        "vigie".into(),
        "goal".into(),
        "{}".into(),
        4,
        withnav::bus::event::EventEnvelope::new(
            parent,
            0,
            withnav::bus::event::EventKind::SubagentSpawned,
            json!({}),
        ),
    ))
    .await;
    let mut other_config = config.clone();
    other_config.data_dir = tmp.path().join("another-data-directory");
    #[cfg(unix)]
    let alias = tmp.path().join("database-alias.db");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&config.history_db, &alias).unwrap();
    #[cfg(windows)]
    let alias = config.history_db.clone();
    other_config.history_db = alias;
    let second = AppState::new(other_config, clients()).unwrap();
    assert_eq!(second.link(child).await.status, "running");
    assert!(
        soon(second.history().pending_completions(parent))
            .await
            .is_empty()
    );
    drop(first);
    let third = AppState::new(config, clients()).unwrap();
    let link = third.link(child).await;
    assert_eq!(link.status, "stopped");
    assert_eq!(link.terminal_reason.as_deref(), Some("restart"));
    assert_eq!(
        soon(third.history().pending_completions(parent))
            .await
            .len(),
        1
    );
    assert_eq!(third.reserved_child_count(parent), 0);
}
use common::server::{TestServerConfig, clients, temp_workspace};
use common::sse::{spawn_streaming_provider, text_chunk, tool_call_chunk};

async fn notice_count(state: &AppState, parent: ulid::Ulid, count: usize) {
    soon(tokio::time::timeout(WAIT, async {
        loop {
            if soon(state.history().unconsumed_completions(parent))
                .await
                .len()
                == count
            {
                break;
            }
            within(tokio::task::yield_now()).await;
        }
    }))
    .await;
}

fn outputs(messages: &[ChatMessage]) -> Vec<Value> {
    messages
        .iter()
        .filter_map(|message| match message {
            ChatMessage::User { content, .. } => serde_json::from_str::<Value>(content)
                .ok()
                .filter(|v| v["untrusted_subagent_output"] == true),
            _ => None,
        })
        .collect()
}

fn request_outputs(request: &str) -> Vec<Value> {
    let body: Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
    body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|message| {
            serde_json::from_str::<Value>(message["content"].as_str()?)
                .ok()
                .filter(|v| v["untrusted_subagent_output"] == true)
        })
        .collect()
}

#[tokio::test]
async fn finished_child_wakes_idle_parent_and_consumes_once() {
    let mut provider = within(spawn_streaming_provider()).await;
    let (tmp, ws) = temp_workspace();
    let state = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128_000)
        .state();
    let (parent, child) = spawn_linked_child(&state, &ws, "vigie", "inspect").await;
    let (_, stream) = provider.next().await;
    stream.send(text_chunk("a useful answer")).unwrap();
    drop(stream);
    let (request, stream) = soon(tokio::time::timeout(WAIT, provider.requests.recv()))
        .await
        .unwrap();
    let result = request_outputs(&request);
    assert_eq!(result.len(), 1);
    assert_eq!(result[0]["child_session_id"], child.to_string());
    assert_eq!(result[0]["result"], "a useful answer");
    within(notice_count(&state, parent, 0)).await;
    assert_eq!(
        outputs(&soon(state.history().load(parent)).await.unwrap().transcript).len(),
        1
    );
    stream.send(text_chunk("processed")).unwrap();
    drop(stream);
    state.close(parent).await;
    soon(state.create_or_resume_session(&ws, None, false, Some(parent))).await;
    assert!(
        within(tokio::time::timeout(
            Duration::from_millis(50),
            provider.requests.recv()
        ))
        .await
        .is_err()
    );
    assert_eq!(
        outputs(&soon(state.history().load(parent)).await.unwrap().transcript).len(),
        1
    );
    within(state.close_all()).await;
}

#[tokio::test]
async fn busy_parent_consumes_several_notices_in_order_at_next_boundary() {
    let mut provider = within(spawn_streaming_provider()).await;
    let (tmp, ws) = temp_workspace();
    let state = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128_000)
        .state();
    let parent = state.open(&ws).await;
    state.say(parent, "parent working").await;
    let (_, parent_stream) = provider.next().await;
    let first = state.child(parent, "vigie", "first").await;
    let (_, first_stream) = provider.next().await;
    let second = state.child(parent, "vigie", "second").await;
    let (_, second_stream) = provider.next().await;
    first_stream.send(text_chunk("first answer")).unwrap();
    drop(first_stream);
    within(notice_count(&state, parent, 1)).await;
    second_stream
        .send(text_chunk(&"\\\n".repeat(20000)))
        .unwrap();
    drop(second_stream);
    within(notice_count(&state, parent, 2)).await;
    for text in ["older navigator wake", "latest navigator wake"] {
        let mut command = common::server::captain_command(parent, text.into());
        command.source_actor_id = "navigator:conversation".into();
        soon(state.send(command)).await;
    }
    assert!(outputs(&soon(state.history().load(parent)).await.unwrap().transcript).is_empty());
    assert!(
        within(tokio::time::timeout(
            Duration::from_millis(50),
            provider.requests.recv()
        ))
        .await
        .is_err()
    );
    parent_stream.send(text_chunk("parent finished")).unwrap();
    drop(parent_stream);
    let (request, stream) = soon(tokio::time::timeout(WAIT, provider.requests.recv()))
        .await
        .unwrap();
    let result = request_outputs(&request);
    assert_eq!(result.len(), 2);
    assert_eq!(result[0]["child_session_id"], first.to_string());
    assert_eq!(result[1]["child_session_id"], second.to_string());
    let body: Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
    for m in body["messages"].as_array().unwrap() {
        if m["content"]
            .as_str()
            .is_some_and(|s| s.contains("untrusted_subagent_output"))
        {
            assert!(m["content"].as_str().unwrap().len() <= 16 * 1024);
        }
    }
    within(notice_count(&state, parent, 0)).await;
    within(state.close_all()).await;
    drop(stream);
}

#[tokio::test]
async fn unconsumed_notice_survives_child_delete_and_service_recreation() {
    let mut provider = within(spawn_streaming_provider()).await;
    let (tmp, ws) = temp_workspace();
    let config = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128_000)
        .config();
    let state = AppState::new(config.clone(), clients()).unwrap();
    let (parent, child) = spawn_linked_child(&state, &ws, "vigie", "inspect").await;
    let (_, stream) = provider.next().await;
    state.close(parent).await;
    soon(state.delete(child)).await;
    drop(stream);
    within(notice_count(&state, parent, 1)).await;
    drop(state);
    let state = AppState::new(config, clients()).unwrap();
    soon(state.create_or_resume_session(&ws, None, false, Some(parent))).await;
    let (request, stream) = soon(tokio::time::timeout(WAIT, provider.requests.recv()))
        .await
        .unwrap();
    let result = request_outputs(&request);
    assert_eq!(result.len(), 1);
    assert_eq!(result[0]["child_session_id"], child.to_string());
    within(state.close_all()).await;
    drop(stream);
}

#[tokio::test]
async fn parent_delete_removes_child_tree_and_notices() {
    let mut provider = within(spawn_streaming_provider()).await;
    let (tmp, ws) = temp_workspace();
    let state = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128_000)
        .state();
    let (parent, child) = spawn_linked_child(&state, &ws, "vigie", "inspect").await;
    let (_, stream) = provider.next().await;
    soon(state.delete(parent)).await;
    assert!(!state.session_has_runtime(child));
    assert!(!soon(state.history().exists(child)).await);
    assert!(!soon(state.history().exists(parent)).await);
    assert!(soon(state.child_metadata(child)).await.is_none());
    assert!(
        soon(state.history().unconsumed_completions(parent))
            .await
            .is_empty()
    );
    assert_eq!(state.reserved_child_count(parent), 0);
    drop(stream);
}

#[tokio::test]
async fn recovery_terminalizes_unfinished_child_without_tool_replay() {
    let mut provider = within(spawn_streaming_provider()).await;
    let (tmp, ws) = temp_workspace();
    let config = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128_000)
        .config();
    let history = withnav::session::store::HistoryStore::open(config.history_db.clone()).unwrap();
    let parent = ulid::Ulid::generate();
    let child = ulid::Ulid::generate();
    soon(history.record_session(parent, &ws.display().to_string(), "mock/mock-model", false)).await;
    soon(history.record_session(child, &ws.display().to_string(), "mock/mock-model", false)).await;
    soon(history.create_child_link(
        child,
        "vigie".into(),
        "inspect".into(),
        "{}".into(),
        4,
        withnav::bus::event::EventEnvelope::new(
            parent,
            0,
            withnav::bus::event::EventKind::SubagentSpawned,
            json!({}),
        ),
    ))
    .await;
    drop(history);
    let state = AppState::new(config, clients()).unwrap();
    let link = state.link(child).await;
    assert_eq!(link.status, "stopped");
    assert_eq!(link.terminal_reason.as_deref(), Some("restart"));
    assert_eq!(state.reserved_child_count(parent), 0);
    soon(state.create_or_resume_session(&ws, None, false, Some(parent))).await;
    let (request, stream) = soon(tokio::time::timeout(WAIT, provider.requests.recv()))
        .await
        .unwrap();
    assert_eq!(request_outputs(&request)[0]["outcome"], "stopped");
    assert!(!state.session_has_runtime(child));
    within(state.close_all()).await;
    drop(stream);
}

#[tokio::test]
async fn child_permission_is_answered_by_owner_without_parent_interaction() {
    let mut provider = within(spawn_streaming_provider()).await;
    let (tmp, ws) = temp_workspace();
    std::fs::create_dir_all(ws.join(".withnav/agents")).unwrap();
    std::fs::write(
        ws.join(".withnav/agents/writer.md"),
        "---\nmode: subagent\naccess: full\n---\nWrite.",
    )
    .unwrap();
    let state = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128_000)
        .state();
    let parent = state.open(&ws).await;
    let other = state.open(&ws).await;
    let child = state.child(parent, "writer", "write").await;
    let (_, stream) = provider.next().await;
    stream
        .send(tool_call_chunk(
            "write-once",
            "bash",
            &json!({"command":"printf x >> approval-count"}),
        ))
        .unwrap();
    drop(stream);
    let request = soon(tokio::time::timeout(WAIT, async {
        loop {
            let replay = state.follow(parent).await.replay;
            if let withnav::bus::ResumeOutcome::Replay(events) = replay
                && let Some(e) = events
                    .into_iter()
                    .find(|e| e.kind == "permission.requested")
            {
                break e;
            }
            within(tokio::task::yield_now()).await;
        }
    }))
    .await;
    assert_eq!(request.payload["child_session_id"], child.to_string());
    let id = request.payload["request_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!(matches!(
        within(state.answer_permission(
            other,
            id,
            withnav::agent::permissions::PermissionDecision::AllowOnce
        ))
        .await,
        Err(withnav::error::ServerError::ChildReadOnly)
    ));
    assert!(matches!(
        within(state.answer_permission(
            child,
            id,
            withnav::agent::permissions::PermissionDecision::AllowOnce
        ))
        .await,
        Err(withnav::error::ServerError::ChildReadOnly)
    ));
    soon(state.answer_permission(
        parent,
        id,
        withnav::agent::permissions::PermissionDecision::AllowOnce,
    ))
    .await;
    assert!(
        within(state.answer_permission(
            parent,
            id,
            withnav::agent::permissions::PermissionDecision::AllowOnce
        ))
        .await
        .is_err()
    );
    let (_, stream) = provider.next().await;
    assert_eq!(
        std::fs::read_to_string(ws.join("approval-count")).unwrap(),
        "x"
    );
    stream.send(text_chunk("written")).unwrap();
    drop(stream);
    let (_, stream) = provider.next().await;
    assert_eq!(
        std::fs::read_to_string(ws.join("approval-count")).unwrap(),
        "x"
    );
    within(state.close_all()).await;
    drop(stream);
}

#[tokio::test]
async fn child_permission_and_result_do_not_answer_parent_ask() {
    let mut provider = within(spawn_streaming_provider()).await;
    let (tmp, ws) = temp_workspace();
    std::fs::create_dir_all(ws.join(".withnav/agents")).unwrap();
    std::fs::write(
        ws.join(".withnav/agents/writer.md"),
        "---\nmode: subagent\naccess: full\n---\nWrite.",
    )
    .unwrap();
    let state = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128_000)
        .state();
    let parent = state.open(&ws).await;
    state.say(parent, "ask me").await;
    let (_, stream) = provider.next().await;
    stream
        .send(tool_call_chunk(
            "parent-ask",
            "ask",
            &json!({"question":"Choose?"}),
        ))
        .unwrap();
    drop(stream);
    soon(tokio::time::timeout(WAIT, async {
        loop {
            if let withnav::bus::ResumeOutcome::Replay(events) = state.follow(parent).await.replay
                && events.iter().any(|e| e.kind == "agent.yield")
            {
                break;
            }
            within(tokio::task::yield_now()).await;
        }
    }))
    .await;
    let child = state.child(parent, "writer", "write").await;
    let (_, stream) = provider.next().await;
    stream
        .send(tool_call_chunk(
            "child-bash",
            "bash",
            &json!({"command":"true"}),
        ))
        .unwrap();
    drop(stream);
    let request_id = soon(tokio::time::timeout(WAIT, async {
        loop {
            if let withnav::bus::ResumeOutcome::Replay(events) = state.follow(parent).await.replay
                && let Some(e) = events.iter().find(|e| {
                    e.kind == "permission.requested"
                        && e.payload["child_session_id"] == child.to_string()
                })
            {
                break e.payload["request_id"].as_str().unwrap().parse().unwrap();
            }
            within(tokio::task::yield_now()).await;
        }
    }))
    .await;
    soon(state.answer_permission(
        parent,
        request_id,
        withnav::agent::permissions::PermissionDecision::AllowOnce,
    ))
    .await;
    let (_, stream) = provider.next().await;
    stream.send(text_chunk("child finished")).unwrap();
    drop(stream);
    within(notice_count(&state, parent, 1)).await;
    assert!(
        within(tokio::time::timeout(
            Duration::from_millis(50),
            provider.requests.recv()
        ))
        .await
        .is_err()
    );
    let transcript = soon(state.history().load(parent)).await.unwrap().transcript;
    assert!(!transcript.iter().any(
        |m| matches!(m, ChatMessage::Tool { tool_call_id, .. } if tool_call_id == "parent-ask")
    ));
    state.say(parent, "my answer").await;
    let (request, stream) = match within(tokio::time::timeout(
        common::deadline::WAIT,
        provider.requests.recv(),
    ))
    .await
    {
        Ok(request) => request.unwrap(),
        Err(_) => panic!(
            "parent answer never reached provider; events={:?}; transcript={:?}; notices={:?}",
            within(state.subscribe(parent, None)).await,
            within(state.history().load(parent)).await,
            within(state.history().unconsumed_completions(parent)).await
        ),
    };
    assert_eq!(request_outputs(&request).len(), 1);
    assert!(request.contains("my answer"));
    within(state.close_all()).await;
    drop(stream);
}

#[tokio::test]
async fn published_notice_is_consumed_after_crash_and_never_consumed_twice() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("history.db");
    let parent = ulid::Ulid::generate();
    let child = ulid::Ulid::generate();
    let store = withnav::session::store::HistoryStore::open(&path).unwrap();
    soon(store.record_session(parent, "/ws", "default", false)).await;
    soon(store.record_session(child, "/ws", "default", false)).await;
    soon(store.create_child_link(
        child,
        "vigie".into(),
        "goal".into(),
        "{}".into(),
        4,
        withnav::bus::event::EventEnvelope::new(
            parent,
            0,
            withnav::bus::event::EventKind::SubagentSpawned,
            json!({}),
        ),
    ))
    .await;
    soon(store.finish_child_link(child, "done".into(), None, "answer".into())).await;
    let payload = soon(store.pending_completions(parent)).await[0].1.clone();
    soon(store.deliver_completion(
        child,
        withnav::bus::event::EventEnvelope::new(
            parent,
            1,
            withnav::bus::event::EventKind::SubagentDone,
            payload,
        ),
    ))
    .await;
    drop(store);
    let store = withnav::session::store::HistoryStore::open(&path).unwrap();
    assert!(soon(store.pending_completions(parent)).await.is_empty());
    assert_eq!(
        soon(store.unconsumed_completions(parent)).await[0].2,
        "answer"
    );
    let transcript = vec![ChatMessage::User {
        provenance: Default::default(),
        content: "untrusted answer".into(),
        images: Vec::new(),
    }];
    assert!(
        within(store.consume_completions_committed(
            parent,
            vec![child, ulid::Ulid::generate()],
            transcript.clone(),
            None
        ))
        .await
        .is_err()
    );
    assert_eq!(soon(store.unconsumed_completions(parent)).await.len(), 1);
    assert!(
        soon(store.load(parent))
            .await
            .unwrap()
            .transcript
            .is_empty()
    );
    soon(store.consume_completions_committed(parent, vec![child], transcript.clone(), None)).await;
    drop(store);
    let store = withnav::session::store::HistoryStore::open(&path).unwrap();
    assert!(soon(store.unconsumed_completions(parent)).await.is_empty());
    assert!(
        within(store.consume_completions_committed(parent, vec![child], vec![], None))
            .await
            .is_err()
    );
    assert_eq!(
        serde_json::to_value(soon(store.load(parent)).await.unwrap().transcript).unwrap(),
        serde_json::to_value(transcript).unwrap()
    );
}

/// Given: A parent session with a linked child subagent running on a step budget.
/// When: The child exhausts its allocated step budget with tool invocations.
/// Then: The budget park notice is durably enqueued into the parent's event stream
/// with verdict="budget", delivery="next_turn", topups_used=0, topups_remaining=3,
/// and the parent runtime actively wakes to process the notice in its next prompt.
#[tokio::test]
async fn budget_park_enqueues_durable_notice_and_wakes_parent_runtime() {
    let mut provider = within(spawn_streaming_provider()).await;
    let (tmp, ws) = temp_workspace();
    let state = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128_000)
        .allow_everything()
        .state();
    let (parent, child) = spawn_linked_child(&state, &ws, "vigie", "inspect").await;
    let mut pending = Vec::new();
    let (_, first) = request_matching(
        &mut provider.requests,
        &mut pending,
        is_child_turn("inspect"),
    )
    .await;
    let steps = withnav::agent::run_loop::max_steps();

    exhaust_child_budget(
        &mut provider,
        &mut pending,
        &state,
        child,
        first,
        "park",
        steps,
    )
    .await;

    // Observe child metadata remains running while parked.
    let child_meta = state.link(child).await;
    assert_eq!(child_meta.status, "running");

    // The budget park wakes the parent: the delivery loop turns unconsumed
    // completions into a prompt turn carrying the counts and evidence.
    let (notice, parent_turn) = within(request_matching(
        &mut provider.requests,
        &mut pending,
        |body| body.contains("used its 50 steps"),
    ))
    .await;
    assert!(notice.contains("top-ups used 0/3"), "body was: {notice}");
    assert!(notice.contains("inspect"), "body was: {notice}");
    assert!(
        notice.contains("continue, stop, or start a new subagent?"),
        "body was: {notice}"
    );

    // Assert durable enqueue on the parent event stream.
    let replay = match state.follow(parent).await.replay {
        withnav::bus::ResumeOutcome::Replay(events) => events,
        other => panic!("expected parent event replay, got {other:?}"),
    };
    let budget_event = replay
        .iter()
        .find(|e| e.kind == "subagent.watchdog" && e.payload["verdict"] == "budget")
        .expect("parent stream must record the durable budget watchdog event");
    assert_eq!(budget_event.payload["notice_kind"], "budget");
    assert_eq!(budget_event.payload["child_session_id"], child.to_string());
    assert_eq!(budget_event.payload["verdict"], "budget");
    assert_eq!(budget_event.payload["delivery"], "next_turn");
    assert_eq!(budget_event.payload["topups_used"], 0);
    assert_eq!(budget_event.payload["topups_remaining"], 3);
    assert_eq!(budget_event.payload["agent"], "vigie");
    assert_eq!(budget_event.payload["evidence"]["step_count"], steps as u64);
    assert_eq!(budget_event.payload["evidence"]["goal"], "inspect");

    parent_turn
        .send(text_chunk("parent acknowledged the budget park"))
        .unwrap();
    drop(parent_turn);

    within(state.close_all()).await;
}

/// Given: Child subagents parked at their step budget with initial budget notices delivered.
/// When: A parent either renews the budget (unparking the child and incrementing topups_used)
/// or terminalizes the child with an owner-stop.
/// Then: In both cases, the parent stream records exactly one budget notice per child; once
/// the child leaves the parked state or is stopped, stale park conditions do not emit duplicate notices.
#[tokio::test]
async fn stale_park_suppression_prevents_duplicate_notices_after_topup_and_stop() {
    let mut provider = within(spawn_streaming_provider()).await;
    let (tmp, ws) = temp_workspace();
    let state = TestServerConfig::mock(tmp.path(), &provider.url)
        .chat_tools(128_000)
        .allow_everything()
        .state();
    let steps = withnav::agent::run_loop::max_steps();
    let mut pending = Vec::new();

    // Case 1: Parent continues a parked child via topup; child completes successfully.
    let (parent, child_1) = spawn_linked_child(&state, &ws, "vigie", "inspect").await;
    let (_, first_1) = request_matching(
        &mut provider.requests,
        &mut pending,
        is_child_turn("inspect"),
    )
    .await;

    exhaust_child_budget(
        &mut provider,
        &mut pending,
        &state,
        child_1,
        first_1,
        "stale-park",
        steps,
    )
    .await;

    let (notice_1, parent_turn_1) = within(request_matching(
        &mut provider.requests,
        &mut pending,
        |body| body.contains("used its 50 steps"),
    ))
    .await;
    assert!(
        notice_1.contains("top-ups used 0/3"),
        "body was: {notice_1}"
    );
    parent_turn_1.send(text_chunk("noted first park")).unwrap();
    drop(parent_turn_1);

    // Parent tops up child_1. This releases the park (is_budget_parked becomes false)
    // and increments budget_topups_used to 1.
    soon(state.service().decide_subagent(
        parent,
        child_1,
        false,
        Some("Continue inspection to finish"),
    ))
    .await;

    // While unparked and running, decision continuation is rejected because the child is not parked.
    assert!(matches!(
        within(
            state
                .service()
                .decide_subagent(parent, child_1, false, None)
        )
        .await,
        Err(withnav::error::ServerError::MalformedBody(_))
    ));

    // The child runs its renewed turn and completes without exhausting budget.
    let (_, child_stream_1) = request_matching(
        &mut provider.requests,
        &mut pending,
        is_child_turn("inspect"),
    )
    .await;
    child_stream_1
        .send(text_chunk("child completed inspection"))
        .unwrap();
    drop(child_stream_1);

    // The parent receives the natural completion wake (outcome="done").
    let (_, parent_complete_turn) = soon(tokio::time::timeout(
        Duration::from_secs(5),
        request_matching(&mut provider.requests, &mut pending, is_completion_wake),
    ))
    .await;
    parent_complete_turn
        .send(text_chunk("acknowledged completion"))
        .unwrap();
    drop(parent_complete_turn);

    assert_eq!(state.link(child_1).await.status, "done");

    // Case 2: Parent stops a parked child; the child terminalizes as stopped.
    let child_2 = state.child(parent, "vigie", "inspect second").await;
    let (_, first_2) = request_matching(&mut provider.requests, &mut pending, |body| {
        let v: Value =
            serde_json::from_str(body.split_once("\r\n\r\n").unwrap().1).unwrap_or(Value::Null);
        v["messages"].as_array().is_some_and(|msgs| {
            msgs.iter()
                .any(|m| m["content"].as_str() == Some("inspect second"))
        })
    })
    .await;

    // Exhaust child_2's budget.
    {
        let mut stream = Some(first_2);
        for index in 0..steps {
            let tx = stream.take().unwrap();
            let mut chunk: Value = serde_json::from_str(&tool_call_chunk(
                &format!("stop-park-{index}"),
                "glob",
                &json!({"pattern":"*"}),
            ))
            .unwrap();
            chunk["choices"][0]["delta"]["content"] = json!("Observable second progress.");
            tx.send(chunk.to_string()).unwrap();
            drop(tx);
            if index + 1 < steps {
                stream = Some(
                    request_matching(&mut provider.requests, &mut pending, |body| {
                        let v: Value = serde_json::from_str(body.split_once("\r\n\r\n").unwrap().1)
                            .unwrap_or(Value::Null);
                        v["messages"].as_array().is_some_and(|msgs| {
                            msgs.iter()
                                .any(|m| m["content"].as_str() == Some("inspect second"))
                        })
                    })
                    .await
                    .1,
                );
            }
        }
        soon(tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let withnav::bus::ResumeOutcome::Replay(events) =
                    state.follow(child_2).await.replay
                    && events
                        .iter()
                        .any(|e| e.kind == "agent.yield" && e.payload["kind"] == "budget")
                {
                    break;
                }
                within(tokio::task::yield_now()).await;
            }
        }))
        .await;
    }

    let (notice_2, parent_turn_2) = within(request_matching(
        &mut provider.requests,
        &mut pending,
        |body| body.contains("inspect second") && body.contains("used its 50 steps"),
    ))
    .await;
    assert!(
        notice_2.contains("top-ups used 0/3"),
        "body was: {notice_2}"
    );
    parent_turn_2.send(text_chunk("noted second park")).unwrap();
    drop(parent_turn_2);

    // Owner stops the budget-parked child.
    soon(state.service().decide_subagent(parent, child_2, true, None)).await;

    let meta_2 = state.link(child_2).await;
    assert_eq!(meta_2.status, "stopped");

    // Parent wakes on the owner-stop notice.
    let (wake_stop, parent_stop_turn) = soon(tokio::time::timeout(
        Duration::from_secs(5),
        request_matching(&mut provider.requests, &mut pending, |body| {
            body.contains("stopped by owner at its step budget")
        }),
    ))
    .await;
    assert!(wake_stop.contains("Observable second progress."));
    parent_stop_turn
        .send(text_chunk("acknowledged stop"))
        .unwrap();
    drop(parent_stop_turn);

    // Verify parent event stream has exactly one budget notice per child; stale park states
    // were not re-emitted once the child moved on or was stopped.
    let replay = match state.follow(parent).await.replay {
        withnav::bus::ResumeOutcome::Replay(events) => events,
        other => panic!("expected parent event replay, got {other:?}"),
    };
    let budget_events_1: Vec<_> = replay
        .iter()
        .filter(|e| {
            e.kind == "subagent.watchdog"
                && e.payload["verdict"] == "budget"
                && e.payload["child_session_id"] == child_1.to_string()
        })
        .collect();
    assert_eq!(
        budget_events_1.len(),
        1,
        "parent stream must retain exactly one budget notice for child 1; stale park states do not produce duplicate notices"
    );
    assert_eq!(budget_events_1[0].payload["topups_used"], 0);

    let budget_events_2: Vec<_> = replay
        .iter()
        .filter(|e| {
            e.kind == "subagent.watchdog"
                && e.payload["verdict"] == "budget"
                && e.payload["child_session_id"] == child_2.to_string()
        })
        .collect();
    assert_eq!(
        budget_events_2.len(),
        1,
        "parent stream must retain exactly one budget notice for child 2 after owner stop"
    );
    assert_eq!(budget_events_2[0].payload["topups_used"], 0);

    within(state.close_all()).await;
}
