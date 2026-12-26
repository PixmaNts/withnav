//! A long conversation to compact or to move to another model: what it holds, the models it runs
//! on, and what the provider was sent.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use withnav::provider::openai::ChatMessage;
use withnav::server::AppState;

use super::server::{TestServerConfig, clients};
use super::sse::CapturingProvider;
use super::talk::Talk;

/// A window small enough that a few long turns fill it.
pub const WINDOW: u64 = 20_000;
/// The summary the scripted provider writes.
pub const SUMMARY: &str = "Goal: finish the parser.\nNext: run the tests.";

/// A private root and the workspace in it.
pub struct Env {
    _tmp: tempfile::TempDir,
    pub root: PathBuf,
    pub ws: PathBuf,
}

pub fn env() -> Env {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().to_path_buf();
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws).expect("ws");
    Env {
        _tmp: tmp,
        root,
        ws,
    }
}

/// `turns` exchanges whose answers are `words` words long: that size decides whether the
/// conversation fits the model's window.
pub fn history(turns: usize, words: usize, reasoning: bool) -> Vec<ChatMessage> {
    (0..turns)
        .flat_map(|n| {
            [
                ChatMessage::User {
                    provenance: Default::default(),
                    content: format!("request {n}"),
                    images: Vec::new(),
                },
                ChatMessage::Assistant {
                    content: Some(format!("answer {n} {}", "word ".repeat(words))),
                    reasoning_content: reasoning.then(|| format!("thinking {n}")),
                    tool_calls: vec![],
                    opaque: None,
                },
            ]
        })
        .collect()
}

/// A live session that resumed from the stored `transcript`.
pub async fn seeded(state: &AppState, ws: &Path, transcript: Vec<ChatMessage>) -> ulid::Ulid {
    let id = state.open(ws).await;
    state.close(id).await;
    state
        .history()
        .save_transcript(id, transcript)
        .await
        .unwrap();
    state
        .create_or_resume_session(ws, None, false, Some(id))
        .await
        .expect("resume");
    id
}

/// The request `provider` received at `index`.
pub fn body(provider: &CapturingProvider, index: usize) -> Value {
    serde_json::from_str(&provider.bodies()[index]).expect("request body")
}

/// The text of every message of `request`.
pub fn all_text(request: &Value) -> String {
    request["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .filter_map(|m| m["content"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Two providers (`a`, `b`), each scripted: `default` is a/model-a and `b/model-b` has a window of
/// `window_b`; with a `default_variant`, the latter also has `low` and `high` variants.
/// `discovery_a` makes provider `a` an OmniRoute one, whose aliases without variants offer one per
/// reported effort tier.
pub fn state_at(
    env: &Env,
    a_url: &str,
    b_url: &str,
    window_a: u64,
    window_b: u64,
    discovery_a: bool,
    default_variant: Option<&str>,
) -> AppState {
    let config = TestServerConfig::mock(&env.root, a_url)
        .chat_tools(window_a)
        .config();
    let entry = |provider: &str, model: &str, window: u64| {
        json!({
            "provider": provider, "model": model, "supports_tools": true,
            "context_window": window, "reasoning_history": "preserve"
        })
    };
    let mut other = entry("b", "model-b", window_b);
    if let Some(default_variant) = default_variant {
        other["variants"] = json!({
            "low": {"reasoning_effort": "low"},
            "high": {"reasoning_effort": "high"}
        });
        other["default_variant"] = json!(default_variant);
    }
    let provider = |url: &str| {
        let mut p = json!({"base_url": url, "api_key_env": "WITHNAV_TEST_KEY", "headers": {},
               "connect_timeout_ms": 2000, "request_timeout_ms": 600_000});
        if discovery_a && url == a_url {
            p["catalog_format"] = json!("omniroute");
        }
        p
    };
    std::fs::write(
        config.models_path.as_ref().expect("models path"),
        json!({
            "providers": {"a": provider(a_url), "b": provider(b_url)},
            "models": {
                "a/model-a": entry("a", "model-a", window_a),
                "b/model-b": other,
            }
        })
        .to_string(),
    )
    .expect("models.json");
    std::fs::write(
        config.config_dir.join("auth.json"),
        json!({"a": {"api_key": "key-a"}, "b": {"api_key": "key-b"}}).to_string(),
    )
    .expect("auth.json");
    std::fs::write(config.config_dir.join("config.json"),json!({"agents":{"build":{"model":"a/model-a"},"plan":{"model":"a/model-a"}},"permissions":{"scratch_dirs":[]}}).to_string()).unwrap();
    AppState::new(config, clients()).expect("state")
}
