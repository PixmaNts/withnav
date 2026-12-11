//! A persona's searches under both of the harness's search engines: `rg` when it is on `PATH`,
//! the built-in walker when it is not. The engine is chosen from `PATH` at each call, so this
//! file holds one test that changes `PATH` between its passes, alone in its process.

#![cfg(unix)]

use std::path::Path;
use std::time::Duration;

use assistant::AssistantDirs;
use assistant::grants::Presence;
use assistant::persona_host::PersonaHost;
use assistant::personas::{Persona, definition_file};
use assistant_engine::Engine;
use serde_json::{Value, json};
use withnav_harness::bus::ResumeOutcome;
use withnav_harness::bus::command::{Command, ContentBlock, DeliveryMode};

#[path = "support/personas.rs"]
mod support;

const HOST_POLICY: &str = "refused by this session's host policy";

fn configure(dirs: &AssistantDirs, base: &str) {
    dirs.create().unwrap();
    let models = json!({
        "providers": {"mock": {
            "base_url": format!("{base}/v1"),
            "api_key_env": "ASSISTANT_TEST_KEY_NEVER_SET",
            "headers": {},
            "connect_timeout_ms": 2000,
            "request_timeout_ms": 20000
        }},
        "models": {"mock/mock-model": {
            "provider": "mock",
            "model": "mock-model",
            "reasoning_history": "preserve",
            "context_window": 128000,
            "supports_tools": true
        }}
    });
    let config = json!({
        "default_agent": assistant::profile::AGENT,
        "agents": {assistant::profile::AGENT: {"model": "mock/mock-model"}}
    });
    std::fs::write(dirs.models_path(), models.to_string()).unwrap();
    std::fs::write(dirs.config_dir.join("config.json"), config.to_string()).unwrap();
    withnav_harness::provider::auth::set_key(&dirs.config_dir, "mock", "test-key").unwrap();
    std::fs::create_dir_all(&dirs.personas_dir).unwrap();
    std::fs::write(
        definition_file(&dirs.personas_dir, Persona::Budget),
        "---\ndescription: Budget\ntools:\n  grep: true\n  glob: true\n---\nCount.\n",
    )
    .unwrap();
}

/// Sends `text` as the owner's in `id` and returns the tool results of the turn it started.
async fn turn(
    service: &withnav_harness::session::Service,
    id: ulid::Ulid,
    text: &str,
) -> Vec<Value> {
    let ended = |events: &[withnav_harness::bus::event::EventEnvelope]| {
        events.iter().filter(|e| e.kind == "turn.end").count()
    };
    let replay = |sub: withnav_harness::session::Subscription| match sub.replay {
        ResumeOutcome::Replay(all) => all,
        _ => Vec::new(),
    };
    let before = ended(&replay(service.subscribe(id, None).await.unwrap()));
    service
        .send(Command {
            command_id: ulid::Ulid::generate(),
            session_id: id,
            source_actor_id: "user:http".into(),
            target_actor_id: withnav_harness::bus::event::ROOT_ACTOR_ID.into(),
            mode: DeliveryMode::NextTurn,
            content: vec![ContentBlock::Text { text: text.into() }],
            created_at: std::time::SystemTime::now(),
        })
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let events = replay(service.subscribe(id, None).await.unwrap());
            if ended(&events) > before {
                return events
                    .into_iter()
                    .filter(|e| e.kind == "tool.post_call")
                    .map(|e| e.payload)
                    .collect();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the turn ended")
}

async fn pass(engine_name: &str) {
    let model = support::scripted_model().await;
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let dirs = AssistantDirs::under(&base.join("assistant")).unwrap();
    configure(&dirs, &model.uri());
    let engine = Engine::open(dirs.engine_db()).unwrap();
    let host =
        PersonaHost::start_only(&dirs, None, &[Persona::Budget], &engine, Presence::Owner).unwrap();
    let root = host.workspace(Persona::Budget).to_path_buf();
    std::fs::write(root.join("notes.md"), "rent 900").unwrap();
    std::os::unix::fs::symlink(&dirs.config_dir, root.join("cfg")).unwrap();
    let service = host.service(Persona::Budget).unwrap();
    let id = service
        .create_session_as(&root, None, false, Some(Persona::Budget.id()))
        .await
        .unwrap();
    let last = |results: Vec<Value>| results.last().cloned().expect("a tool result");
    for args in [
        json!({"pattern": "default_agent", "path": "cfg"}),
        json!({"pattern": "default_agent", "path": base}),
        json!({"pattern": "default_agent", "path": dirs.config_dir}),
    ] {
        let result = last(turn(service, id, &format!("call grep {args}")).await);
        assert!(
            result.to_string().contains(HOST_POLICY),
            "{engine_name} {args}: {result}"
        );
    }
    // The root itself is searched, its link into the configuration is not followed.
    let result = last(
        turn(
            service,
            id,
            r#"call grep {"pattern": "rent|default_agent"}"#,
        )
        .await,
    );
    assert_eq!(result["metadata"]["engine"], engine_name, "{result}");
    let shown = result.to_string();
    assert!(shown.contains("notes.md"), "{shown}");
    assert!(!shown.contains("config.json"), "{engine_name}: {shown}");
    host.close().await;
}

fn rg_on(path: &str) -> bool {
    std::env::split_paths(path).any(|dir| Path::new(&dir).join("rg").is_file())
}

// Given Budget with a link from its root into the assistant's configuration
// When it greps through the link, over a folder holding the configuration and the configuration
//   itself, then its own root, with rg on PATH and with only the built-in walker
// Then the first three are refused by the host policy under either engine, and the root's search
//   runs on that engine without following the link
#[test]
fn searches_reach_no_protected_folder_under_either_engine() {
    let original = std::env::var("PATH").unwrap_or_default();
    let empty = tempfile::tempdir().unwrap();
    let mut passes = vec![("builtin", empty.path().display().to_string())];
    if rg_on(&original) {
        passes.insert(0, ("rg", original.clone()));
    }
    for (engine_name, path) in passes {
        // SAFETY: this file holds this one test, so no other thread of this process reads or
        // writes the environment while it changes; the runtime is built after the change.
        unsafe { std::env::set_var("PATH", &path) };
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
            .block_on(pass(engine_name));
    }
    // SAFETY: as above.
    unsafe { std::env::set_var("PATH", original) };
}
