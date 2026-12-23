#![cfg(feature = "test-support")]
//! A change of the settings of the model a conversation already runs on, saved in `models.json`
//! while it is open: it reaches the conversation at its next turn, never inside one, and a window
//! that became too small goes through the usual compaction or refusal.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use ulid::Ulid;

use withnav::bus::event::EventEnvelope;
use withnav::provider::openai::ChatMessage;
use withnav::server::AppState;

mod common;
use common::server::{TestServerConfig, collect_until, send_text};
use common::sse::{
    CapturingProvider, http_sse, spawn_capturing_provider, spawn_responding_provider, sse_body,
    text_chunk, tool_call_chunk,
};

struct Env {
    _tmp: tempfile::TempDir,
    ws: PathBuf,
    models: PathBuf,
    state: AppState,
}

/// A service on `mock/mock-model` at `provider`, with a window of `window`.
fn env(provider: &CapturingProvider, window: u64) -> Env {
    let tmp = tempfile::tempdir().expect("tempdir");
    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(&ws).expect("ws");
    std::fs::write(ws.join("note.txt"), "a note").expect("note");
    let config = TestServerConfig::mock(tmp.path(), &provider.url).chat_tools(window);
    Env {
        ws,
        models: config.models_path(),
        state: config.state(),
        _tmp: tmp,
    }
}

/// Saves `edit` applied to the only model of `models.json`.
fn save(models: &Path, edit: impl FnOnce(&mut Value)) {
    let mut file: Value = serde_json::from_slice(&std::fs::read(models).unwrap()).unwrap();
    edit(
        file["models"]
            .as_object_mut()
            .unwrap()
            .values_mut()
            .next()
            .unwrap(),
    );
    std::fs::write(models, file.to_string()).unwrap();
}

fn answer(text: &str) -> Vec<u8> {
    http_sse(&sse_body(&[&text_chunk(text)]))
}

fn body(provider: &CapturingProvider, index: usize) -> Value {
    serde_json::from_str(&provider.bodies()[index]).expect("request body")
}

async fn turn(state: &AppState, id: Ulid, text: &str) -> Vec<EventEnvelope> {
    let sub = state.subscribe(id, None).await.unwrap();
    let after = sub_seq(state, id).await;
    send_text(state, id, text).await;
    collect_until(sub, |e| e.kind == "turn.end" && e.seq > after).await
}

fn end(events: &[EventEnvelope]) -> &Value {
    &events
        .iter()
        .rfind(|e| e.kind == "turn.end")
        .unwrap()
        .payload
}

async fn sub_seq(state: &AppState, id: Ulid) -> u64 {
    state.session_summary(id).await.unwrap().current_seq
}

async fn window(state: &AppState, id: Ulid) -> u64 {
    state.context(id).await.expect("context").window
}

/// A live conversation resumed from `turns` long exchanges.
async fn seeded(env: &Env, turns: usize) -> Ulid {
    let transcript = (0..turns)
        .flat_map(|n| {
            [
                ChatMessage::User {
                    provenance: Default::default(),
                    content: format!("request {n}"),
                    images: Vec::new(),
                },
                ChatMessage::Assistant {
                    content: Some(format!("answer {n} {}", "word ".repeat(1400))),
                    reasoning_content: None,
                    tool_calls: vec![],
                    opaque: None,
                },
            ]
        })
        .collect();
    let id = env
        .state
        .create_session(&env.ws, None, false)
        .await
        .unwrap();
    env.state.close_session(id).await.unwrap();
    env.state
        .history()
        .save_transcript(id, transcript)
        .await
        .unwrap();
    env.state
        .create_or_resume_session(&env.ws, None, false, Some(id))
        .await
        .unwrap();
    id
}

// Given a turn that is reading a file when the model's limits are saved
// When it goes on, and another message follows
// Then the rest of that turn keeps the limits it started with, and the next turn has the new ones
//   on the wire, in the gauge and in the saved row, with the identity of the model unchanged
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_waits_for_the_next_turn() {
    let models: Arc<std::sync::OnceLock<PathBuf>> = Default::default();
    let seen = models.clone();
    let provider = spawn_responding_provider(3, move |i, _| {
        if i > 0 {
            return answer("done");
        }
        save(seen.get().unwrap(), |model| {
            model["context_window"] = json!(200_000);
            model["max_input_tokens"] = json!(90_000);
            model["max_output_tokens"] = json!(2_000);
        });
        http_sse(&sse_body(&[&tool_call_chunk(
            "r",
            "read",
            &json!({"path": "note.txt"}),
        )]))
    })
    .await;
    let env = env(&provider, 128_000);
    save(&env.models, |model| {
        model["max_output_tokens"] = json!(1_000)
    });
    models.set(env.models.clone()).unwrap();
    let id = env
        .state
        .create_session(&env.ws, None, false)
        .await
        .unwrap();

    turn(&env.state, id, "read it").await;
    assert_eq!(body(&provider, 1)["max_tokens"], 1_000);
    assert_eq!(window(&env.state, id).await, 128_000);

    let events = turn(&env.state, id, "again").await;
    assert_eq!(body(&provider, 2)["max_tokens"], 2_000);
    let context = env.state.context(id).await.unwrap();
    assert_eq!((context.window, context.output_reserve), (200_000, 2_000));
    assert_eq!(context.input_budget, 90_000 - context.margin);
    let shown = events
        .iter()
        .find(|e| e.kind == "context.updated" && e.payload["window"] == 200_000);
    assert!(shown.is_some(), "an open page learns the new window");
    assert!(!events.iter().any(|e| e.kind == "model.changed"));
    let row = env.state.history().meta(id).await.unwrap().unwrap();
    let saved: Value = serde_json::from_str(&row.model_resolution.unwrap()).unwrap();
    assert_eq!(saved["bounds"]["context_window"], 200_000);
    assert_eq!(saved["bounds"]["max_input_tokens"], 90_000);
}

// Given an open conversation of several long exchanges
// When its model's window is made smaller than what it holds
// Then the next turn is compacted before anything is sent over the new budget, and finishes
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_smaller_window_compacts_the_conversation_first() {
    let provider = spawn_responding_provider(8, |_, request| {
        if request.contains("\"tools\"") {
            answer("done")
        } else {
            answer("Goal: finish the parser.")
        }
    })
    .await;
    let env = env(&provider, 128_000);
    let id = seeded(&env, 8).await;
    save(&env.models, |model| model["context_window"] = json!(20_000));

    let events = turn(&env.state, id, "go on").await;
    assert_eq!(end(&events)["outcome"], "done");
    assert!(events.iter().any(|e| e.kind == "context.compacted"));
    let context = env.state.context(id).await.unwrap();
    assert_eq!(context.window, 20_000);
    assert!(
        context.estimate_total <= context.input_budget,
        "{context:?}"
    );
    let sent = provider.bodies();
    assert!(!sent[0].contains("\"tools\""), "the summary comes first");
}

// Given an open conversation
// When its model's window is made too small to hold any request, then put back
// Then the turn in between is refused with the reason and sends nothing, and the next one answers
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_impossible_window_refuses_the_turn_and_sends_nothing() {
    let provider = spawn_capturing_provider(vec![answer("done")]).await;
    let env = env(&provider, 128_000);
    let id = env
        .state
        .create_session(&env.ws, None, false)
        .await
        .unwrap();
    save(&env.models, |model| {
        model["context_window"] = json!(4_096);
        model["max_output_tokens"] = json!(4_096);
    });
    let events = turn(&env.state, id, "hello").await;
    let refused = end(&events);
    assert_eq!(refused["outcome"], "error", "{refused}");
    let why = refused["error"]["message"].as_str().unwrap();
    assert!(why.contains("leaves no room for input"), "{why}");
    assert!(provider.bodies().is_empty());

    save(&env.models, |model| {
        model["context_window"] = json!(64_000);
        model["max_output_tokens"] = json!(1_000);
    });
    let events = turn(&env.state, id, "hello again").await;
    assert_eq!(end(&events)["outcome"], "done");
    assert_eq!(window(&env.state, id).await, 64_000);
}

// Given an open conversation that took a change of its model's window
// When its alias is made to name another model with another window, or its models.json cannot be
//   read any more, and a message is sent
// Then it goes on, on the model and the settings it had
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_model_or_an_unreadable_file_changes_nothing() {
    let provider = spawn_capturing_provider(["one", "two", "three"].map(answer).to_vec()).await;
    let env = env(&provider, 128_000);
    let id = env
        .state
        .create_session(&env.ws, None, false)
        .await
        .unwrap();
    save(&env.models, |model| model["context_window"] = json!(64_000));
    turn(&env.state, id, "hello").await;
    assert_eq!(window(&env.state, id).await, 64_000);

    let mut file: Value = serde_json::from_slice(&std::fs::read(&env.models).unwrap()).unwrap();
    file["providers"]["mock"]["base_url"] = json!("http://127.0.0.1:9/v1");
    std::fs::write(&env.models, file.to_string()).unwrap();
    save(&env.models, |model| model["context_window"] = json!(20_000));
    let events = turn(&env.state, id, "hello").await;
    assert_eq!(end(&events)["outcome"], "done");
    assert_eq!(window(&env.state, id).await, 64_000);

    std::fs::write(&env.models, "{").unwrap();
    let events = turn(&env.state, id, "hello").await;
    assert_eq!(end(&events)["outcome"], "done");
    assert_eq!(window(&env.state, id).await, 64_000);
}

// Given a turn held on a permission request when the model's limits are saved
// When the Captain allows the call, and another message follows
// Then the held turn goes on with the limits it started with, and the next one has the new ones
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_turn_keeps_its_settings_when_it_goes_on() {
    let write = tool_call_chunk(
        "w",
        "write",
        &json!({"path": "out.txt", "content": "hello"}),
    );
    let write = http_sse(&sse_body(&[&write]));
    let provider = spawn_capturing_provider(vec![write, answer("written"), answer("done")]).await;
    let env = env(&provider, 128_000);
    save(&env.models, |model| {
        model["max_output_tokens"] = json!(1_000)
    });
    let id = env
        .state
        .create_session(&env.ws, None, false)
        .await
        .unwrap();
    let sub = env.state.subscribe(id, None).await.unwrap();
    send_text(&env.state, id, "write it").await;
    let events = collect_until(sub, |e| e.kind == "permission.requested").await;
    let asked = events
        .iter()
        .find(|e| e.kind == "permission.requested")
        .unwrap();
    save(&env.models, |model| {
        model["max_output_tokens"] = json!(2_000)
    });
    let request = asked.payload["request_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let sub = env.state.subscribe(id, None).await.unwrap();
    env.state
        .answer_permission(
            id,
            request,
            withnav::agent::permissions::PermissionDecision::AllowOnce,
        )
        .await
        .unwrap();
    collect_until(sub, |e| e.kind == "task.done").await;
    assert_eq!(body(&provider, 1)["max_tokens"], 1_000);
    turn(&env.state, id, "again").await;
    assert_eq!(body(&provider, 2)["max_tokens"], 2_000);
}

/// Sets the window, the output limit and the input limit (0: none) of the only model.
fn limits(models: &Path, (window, output, input): (u64, u64, u64)) {
    save(models, |model| {
        model["context_window"] = json!(window);
        model["max_output_tokens"] = json!(output);
        model["max_input_tokens"] = json!(input);
    });
}

async fn resume(env: &Env, id: Ulid) {
    env.state
        .create_or_resume_session(&env.ws, None, false, Some(id))
        .await
        .expect("resume");
}

// Given a conversation that took the limits its model was given while it was open, then stopped
// When the limits are changed again meanwhile, larger, smaller, or with an input limit, each set
//   possible alone but not mixed with the other
// Then it resumes on today's limits, in the gauge at once and in the saved row, and answers
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resume_takes_the_limits_changed_while_it_was_stopped() {
    let (large, small) = ((128_000, 24_000, 0), (20_000, 1_000, 0));
    for (open, stopped) in [
        (small, large),
        (large, small),
        ((20_000, 1_000, 5_000), (128_000, 24_000, 100_000)),
        ((128_000, 24_000, 100_000), (20_000, 1_000, 5_000)),
    ] {
        let provider = spawn_capturing_provider(vec![answer("one"), answer("two")]).await;
        let env = env(&provider, 128_000);
        let id = env
            .state
            .create_session(&env.ws, None, false)
            .await
            .unwrap();
        limits(&env.models, open);
        turn(&env.state, id, "hello").await;
        env.state.close_session(id).await.unwrap();
        limits(&env.models, stopped);

        resume(&env, id).await;
        let context = env.state.context(id).await.unwrap();
        assert_eq!(
            (context.window, context.output_reserve),
            (stopped.0, stopped.1)
        );
        if stopped.2 > 0 {
            assert_eq!(context.input_budget, stopped.2 - context.margin);
        }
        let row = env.state.history().meta(id).await.unwrap().unwrap();
        let saved: Value = serde_json::from_str(&row.model_resolution.unwrap()).unwrap();
        assert_eq!(saved["bounds"]["context_window"], stopped.0);
        let events = turn(&env.state, id, "hello again").await;
        assert_eq!(end(&events)["outcome"], "done", "{open:?} {stopped:?}");
        assert_eq!(body(&provider, 1)["max_tokens"], stopped.1);
    }
}

// Given a stopped conversation whose model is given limits that leave no room for input
// When it is resumed and a message is sent, then the limits are corrected
// Then it still opens, so another model can be chosen; the turn is refused with the reason and
//   the next one answers
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn impossible_limits_never_keep_a_conversation_closed() {
    let provider = spawn_capturing_provider(vec![answer("done")]).await;
    let env = env(&provider, 128_000);
    let id = env
        .state
        .create_session(&env.ws, None, false)
        .await
        .unwrap();
    env.state.close_session(id).await.unwrap();
    limits(&env.models, (20_000, 24_000, 0));

    resume(&env, id).await;
    let events = turn(&env.state, id, "hello").await;
    let why = end(&events)["error"]["message"].as_str().unwrap();
    assert!(why.contains("leaves no room for input"), "{why}");
    limits(&env.models, (64_000, 1_000, 0));
    let events = turn(&env.state, id, "hello again").await;
    assert_eq!(end(&events)["outcome"], "done");
}

// Given a conversation that took a small window while it was open, then stopped
// When its model is given limits that leave no room, whose output does not fit the window it had
//   either
// Then it still opens; the turn is refused with the reason and, the limits corrected, the next answers
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn impossible_limits_do_not_close_a_conversation_on_a_small_window() {
    let provider = spawn_capturing_provider(vec![answer("one"), answer("two")]).await;
    let env = env(&provider, 128_000);
    let id = env
        .state
        .create_session(&env.ws, None, false)
        .await
        .unwrap();
    limits(&env.models, (20_000, 1_000, 0));
    turn(&env.state, id, "hello").await;
    env.state.close_session(id).await.unwrap();
    limits(&env.models, (128_000, 24_000, 5_000));

    resume(&env, id).await;
    let events = turn(&env.state, id, "hello again").await;
    let why = end(&events)["error"]["message"].as_str().unwrap();
    assert!(why.contains("leaves no room for input"), "{why}");
    limits(&env.models, (64_000, 2_000, 0));
    let events = turn(&env.state, id, "and now").await;
    assert_eq!(end(&events)["outcome"], "done");
    assert_eq!(body(&provider, 1)["max_tokens"], 2_000);
}

// Given the same conversation, resumed on limits that leave no room
// When models.json cannot be read any more before its first turn
// Then the request still carries an output limit that fits the window it had
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conversation_opened_on_impossible_limits_never_sends_without_a_limit() {
    let provider = spawn_capturing_provider(vec![answer("one"), answer("two")]).await;
    let env = env(&provider, 128_000);
    let id = env
        .state
        .create_session(&env.ws, None, false)
        .await
        .unwrap();
    limits(&env.models, (20_000, 1_000, 0));
    turn(&env.state, id, "hello").await;
    env.state.close_session(id).await.unwrap();
    limits(&env.models, (128_000, 24_000, 5_000));

    resume(&env, id).await;
    std::fs::write(&env.models, "{").unwrap();
    let events = turn(&env.state, id, "hello again").await;
    assert_eq!(end(&events)["outcome"], "done");
    let sent = body(&provider, 1)["max_tokens"].as_u64().unwrap();
    assert!((1..20_000).contains(&sent), "{sent}");
}

// Given an open conversation on a model whose provider lists nothing
// When the model's window is removed from models.json and its output limit changed
// Then the next turn keeps the window it had and takes the new limit
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_removed_window_does_not_hold_back_the_other_settings() {
    let provider = spawn_capturing_provider(vec![answer("done")]).await;
    let env = env(&provider, 64_000);
    let id = env
        .state
        .create_session(&env.ws, None, false)
        .await
        .unwrap();
    save(&env.models, |model| {
        model.as_object_mut().unwrap().remove("context_window");
        model["max_output_tokens"] = json!(2_000);
    });
    turn(&env.state, id, "hello").await;
    assert_eq!(body(&provider, 0)["max_tokens"], 2_000);
    assert_eq!(window(&env.state, id).await, 64_000);
}
